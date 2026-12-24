//! What keeps a link between a device and its own Tower: TLS inside the upgrade, with a key Tower made for itself. No authority vouches for the
//! key; a device remembers the one it met on its first link and accepts no other (as SSH does with a host's). So it holds on any network, and
//! does not depend on what carries the link.

use std::sync::Arc;

use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName, ServerConfig, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, aws_lc_rs, verify_tls13_signature},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    version::TLS13,
};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::{TlsAcceptor, TlsConnector, client, server};

/// Every Tower's name in TLS: the key tells them apart, not this.
const NAME: &str = "waypoint-tower";

/// What a device remembers its Tower by: the SHA-256 of its certificate.
pub type Fingerprint = [u8; 32];

/// The Tower that answered is not the one this device knows.
#[derive(Debug, thiserror::Error)]
#[error("another Tower answered than the one this device first linked to")]
pub struct NotTheTower;

/// Tower's own key and the certificate that carries it, both DER, as Tower stores them.
#[derive(Clone)]
pub struct TowerKey {
    pub certificate: Vec<u8>,
    pub key: Vec<u8>,
}

impl TowerKey {
    pub fn generate() -> anyhow::Result<Self> {
        let CertifiedKey { cert, signing_key } = generate_simple_self_signed([NAME.to_owned()])?;
        Ok(Self { certificate: cert.der().to_vec(), key: signing_key.serialize_der() })
    }

    pub fn acceptor(&self) -> anyhow::Result<TlsAcceptor> {
        let key = PrivatePkcs8KeyDer::from(self.key.clone()).into();
        let config = ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(self.certificate.clone())], key)?;
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
}

pub type AcceptedStream<T> = server::TlsStream<T>;
pub type DialedStream<T> = client::TlsStream<T>;

/// The device's side: proves the other end holds the key it shows, and that it is the `known` one if a Tower is known. Nothing of the device's
/// is sent before that. Gives the fingerprint it found, to remember.
pub async fn connect<T: AsyncRead + AsyncWrite + Unpin>(
    io: T,
    known: Option<Fingerprint>,
) -> anyhow::Result<(DialedStream<T>, Fingerprint)> {
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&TLS13])?
        .dangerous() // what is checked instead of an authority's word is the fingerprint, below
        .with_custom_certificate_verifier(Arc::new(AnyKey))
        .with_no_client_auth();
    let stream = TlsConnector::from(Arc::new(config)).connect(ServerName::try_from(NAME)?, io).await?;
    let shown = stream.get_ref().1.peer_certificates().and_then(|c| c.first()).ok_or_else(|| anyhow::anyhow!("Tower showed no key"))?;
    let found: Fingerprint = Sha256::digest(shown).into();
    if known.is_some_and(|known| known != found) {
        return Err(NotTheTower.into());
    }
    Ok((stream, found))
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(aws_lc_rs::default_provider())
}

/// Takes any certificate, but only from whoever holds its key: `connect` then says whether it is the right one.
#[derive(Debug)]
struct AnyKey;

impl ServerCertVerifier for AnyKey {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("only TLS 1.3 is spoken here".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &provider().signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider().signature_verification_algorithms.supported_schemes()
    }

    fn root_hint_subjects(&self) -> Option<&[DistinguishedName]> {
        None
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    use super::*;

    /// Dials a Tower that shows `certificate` and holds `key`, and passes a few bytes.
    async fn meets(tower: TowerKey, known: Option<Fingerprint>) -> anyhow::Result<Fingerprint> {
        let (device, other) = duplex(64 * 1024);
        let acceptor = tower.acceptor()?;
        tokio::spawn(async move {
            let mut stream = acceptor.accept(other).await?;
            stream.write_all(b"welcome").await?;
            stream.flush().await?;
            stream.read_u8().await
        });
        let (mut stream, found) = connect(device, known).await?;
        let mut said = [0; 7];
        stream.read_exact(&mut said).await?;
        assert_eq!(&said, b"welcome");
        Ok(found)
    }

    #[tokio::test]
    async fn a_device_takes_the_tower_it_knows_and_no_other() {
        let (ours, another) = (TowerKey::generate().unwrap(), TowerKey::generate().unwrap());
        let known = meets(ours.clone(), None).await.unwrap();
        assert_eq!(meets(ours.clone(), Some(known)).await.unwrap(), known, "after a restart it is the same Tower");
        assert!(meets(another.clone(), Some(known)).await.unwrap_err().is::<NotTheTower>());
        // The right certificate is public; without its key it proves nothing.
        let pretender = TowerKey { certificate: ours.certificate, key: another.key };
        assert!(meets(pretender, Some(known)).await.is_err());
    }
}
