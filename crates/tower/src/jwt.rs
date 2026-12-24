//! Checking a caller's JWT against its issuer's published keys, for the identity adapters whose tokens are JWTs.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, ensure};
use axum::http::{HeaderMap, header};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, dangerous::insecure_decode, decode, jwk::JwkSet};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::sync::Mutex;

/// How long fetched keys are used, and the least time between fetches, so tokens naming unknown keys cannot make Tower hammer the issuer.
const KEYS_FRESH: Duration = Duration::from_secs(15 * 60);
const REFETCH: Duration = Duration::from_secs(30);

pub struct Issuer {
    name: String,
    keys_url: String,
    /// A file with the token to fetch the keys with, read each time since it is renewed in place. None if they are public.
    fetch_with: Option<PathBuf>,
    http: reqwest::Client,
    keys: Mutex<Option<(Instant, JwkSet)>>,
}

#[derive(Deserialize)]
struct Issued {
    iss: String,
}

/// Who a token says issued it. Not verified.
pub fn claimed_issuer(token: &str) -> anyhow::Result<String> {
    Ok(insecure_decode::<Issued>(token).context("not a JWT that names its issuer")?.claims.iss)
}

impl Issuer {
    pub fn new(name: &str, keys_url: String, fetch_with: Option<PathBuf>, http: reqwest::Client) -> Self {
        Self { name: name.to_owned(), keys_url, fetch_with, http, keys: Mutex::default() }
    }

    /// The claims of the bearer token in `headers`, once its signature, issuer and dates hold. Whom it is for is the adapter's to check.
    pub async fn claims<C: DeserializeOwned>(&self, headers: &HeaderMap) -> anyhow::Result<C> {
        let value = headers.get(header::AUTHORIZATION).context("no token")?;
        let token = value.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")).context("not a bearer token")?;
        // Before any key is looked up, so only tokens that claim this issuer ever make Tower ask it for keys.
        let issuer = claimed_issuer(token)?;
        ensure!(issuer == self.name, "a token from {issuer:?}");
        let kid = jsonwebtoken::decode_header(token)?.kid.context("the token names no key")?;
        let mut rules = Validation::new(Algorithm::RS256);
        rules.set_issuer(&[&self.name]);
        rules.set_required_spec_claims(&["exp", "iss", "sub"]);
        rules.validate_nbf = true;
        rules.validate_aud = false; // the adapter's
        Ok(decode::<C>(token, &self.key(&kid).await?, &rules).context("the token is not valid")?.claims)
    }

    async fn key(&self, kid: &str) -> anyhow::Result<DecodingKey> {
        let mut keys = self.keys.lock().await;
        let due = match &*keys {
            None => true,
            Some((at, set)) => at.elapsed() > KEYS_FRESH || (set.find(kid).is_none() && at.elapsed() > REFETCH),
        };
        if due {
            let set = self.fetch().await.with_context(|| format!("fetching the keys of {}", self.name))?;
            *keys = Some((Instant::now(), set));
        }
        let jwk = keys.as_ref().and_then(|(_, set)| set.find(kid)).context("the token is signed with a key its issuer does not publish")?;
        Ok(DecodingKey::from_jwk(jwk)?)
    }

    async fn fetch(&self) -> anyhow::Result<JwkSet> {
        let mut request = self.http.get(&self.keys_url);
        if let Some(file) = &self.fetch_with {
            request = request.bearer_auth(tokio::fs::read_to_string(file).await?.trim());
        }
        Ok(serde_json::from_slice(&request.send().await?.error_for_status()?.bytes().await?)?)
    }
}

/// A token's `aud`: one, or several.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    pub fn is(&self, ours: &str) -> bool {
        match self {
            Self::One(aud) => aud == ours,
            Self::Many(auds) => auds.iter().any(|aud| aud == ours),
        }
    }
}

/// An issuer whose keys are served for a test, and the tokens it signs.
#[cfg(test)]
pub mod testing {
    use axum::{Json, Router, routing::get};
    use jsonwebtoken::{EncodingKey, Header, encode, jwk::Jwk};
    use serde_json::{Value, json};

    use super::*;

    /// Made for these tests; signs nothing else.
    const KEY: &[u8] = include_bytes!("testdata/jwt-test-key.pem");

    pub struct Signer {
        pub url: String,
        key: EncodingKey,
    }

    impl Signer {
        /// Serves the key `k1` at `/.well-known/jwks.json`.
        pub async fn start() -> Self {
            let key = EncodingKey::from_rsa_pem(KEY).unwrap();
            let mut jwk = Jwk::from_encoding_key(&key, Algorithm::RS256).unwrap();
            jwk.common.key_id = Some("k1".into());
            let keys = json!({ "keys": [jwk] });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let app = Router::new().route("/.well-known/jwks.json", get(async move || Json(keys)));
            tokio::spawn(axum::serve(listener, app).into_future());
            Self { url, key }
        }

        /// Headers with a token of these claims, over a valid issuer and expiry.
        pub fn headers(&self, kid: &str, change: Value) -> HeaderMap {
            let mut claims = json!({ "iss": self.url, "exp": jsonwebtoken::get_current_timestamp() + 600 });
            claims.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
            let header = Header { kid: Some(kid.into()), ..Header::new(Algorithm::RS256) };
            HeaderMap::from_iter([(
                header::AUTHORIZATION,
                format!("Bearer {}", encode(&header, &claims, &self.key).unwrap()).parse().unwrap(),
            )])
        }
    }
}
