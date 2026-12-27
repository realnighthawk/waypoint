//! Sealing: AES-256-GCM under a 32-byte key, with a fresh nonce per seal and the owner's name as associated data, so a sealed value
//! moved to another owner does not open. Pilot seals a connection's secrets at rest with it, under the connection's name; Tower seals a
//! session's steps for its device with the key the device gave, under the session's id (ADR 0007 decision 5). The sealed form, the nonce
//! then the ciphertext and its tag, is the one CryptoKit's `AES.GCM.SealedBox(combined:)` opens.

use aes_gcm::{
    Aes256Gcm, Key, Nonce,
    aead::{Aead, Generate, KeyInit, Payload},
};
use base64::{Engine, engine::general_purpose::STANDARD};

const NONCE_LEN: usize = 12;

#[derive(Debug, thiserror::Error)]
pub enum SealError {
    #[error("the secret key must be 32 bytes, base64-encoded")]
    BadKey,
    #[error("sealed secrets for {0:?} do not open with this key")]
    Open(String),
}

#[derive(Clone)]
pub struct Sealer(Aes256Gcm);

impl Sealer {
    pub fn from_base64(key: &str) -> Result<Self, SealError> {
        let bytes = STANDARD.decode(key.trim()).map_err(|_| SealError::BadKey)?;
        let key = Key::<Aes256Gcm>::try_from(bytes.as_slice()).map_err(|_| SealError::BadKey)?;
        Ok(Self(Aes256Gcm::new(&key)))
    }

    /// The nonce, then the ciphertext.
    pub fn seal(&self, owner: &str, plain: &[u8]) -> Vec<u8> {
        let nonce = Nonce::generate();
        let sealed = self.0.encrypt(&nonce, Payload { msg: plain, aad: owner.as_bytes() }).expect("AES-GCM sealing does not fail");
        [nonce.as_slice(), &sealed].concat()
    }

    pub fn open(&self, owner: &str, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        let fail = || SealError::Open(owner.to_owned());
        let (nonce, body) = sealed.split_at_checked(NONCE_LEN).ok_or_else(fail)?;
        let nonce = Nonce::try_from(nonce).map_err(|_| fail())?;
        self.0.decrypt(&nonce, Payload { msg: body, aad: owner.as_bytes() }).map_err(|_| fail())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

    #[test]
    fn sealed_secrets_open_only_for_their_owner() {
        let sealer = Sealer::from_base64(KEY).unwrap();
        let sealed = sealer.seal("notion", b"token");
        assert_eq!(sealer.open("notion", &sealed).unwrap(), b"token");
        assert!(sealer.open("github", &sealed).is_err(), "moved to another connection, it must not open");
        assert_ne!(sealer.seal("notion", b"token"), sealed, "each seal has its own nonce");
    }

    #[test]
    fn a_short_key_is_refused() {
        assert!(Sealer::from_base64("AAEC").is_err());
    }
}
