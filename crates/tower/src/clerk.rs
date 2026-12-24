//! Clerk as a caller-identity adapter: session tokens (the person, in an app of ours) and OAuth access tokens (an agent acting for them).

use std::time::Duration;

use anyhow::{Context, bail, ensure};
use axum::http::HeaderMap;
use serde::Deserialize;

use crate::{
    auth::{CallerIdentity, Principal},
    jwt::{Audience, Issuer},
};

pub struct Clerk {
    issuer: Issuer,
    accepts: String,
    audience: Option<String>,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    /// A session's id: only session tokens carry one.
    sid: Option<String>,
    /// The OAuth client: only access tokens carry one.
    client_id: Option<String>,
    aud: Option<Audience>,
    /// The active organization, as session tokens v2 and v1 name it.
    o: Option<Organization>,
    org_id: Option<String>,
}

#[derive(Deserialize)]
struct Organization {
    id: String,
}

impl Clerk {
    /// `accepts` is the person (`user_…`) or organization (`org_…`) this Tower belongs to: a valid token proves an account, not that. An
    /// agent's token must be for `audience`; without one, agents are refused.
    pub fn new(issuer: &str, accepts: String, audience: Option<String>) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build()?;
        let issuer = issuer.trim_end_matches('/');
        Ok(Self { issuer: Issuer::new(issuer, format!("{issuer}/.well-known/jwks.json"), None, http), accepts, audience })
    }
}

#[async_trait::async_trait]
impl CallerIdentity for Clerk {
    async fn identify(&self, headers: &HeaderMap) -> anyhow::Result<Principal> {
        let claims: Claims = self.issuer.claims(headers).await?;
        let organization = claims.o.map(|o| o.id).or(claims.org_id);
        ensure!(claims.sub == self.accepts || organization.as_ref() == Some(&self.accepts), "{} is not whom this Tower is for", claims.sub);
        match (&claims.client_id, &claims.sid) {
            (Some(client), _) => {
                let ours = self.audience.as_ref().context("agents need TOWER_CLERK_AUDIENCE")?;
                ensure!(claims.aud.is_some_and(|aud| aud.is(ours)), "{client}'s token is for another service");
            }
            (None, Some(_)) => {}
            (None, None) => bail!("neither a session token nor an agent's access token"),
        }
        Ok(Principal { person: claims.sub, agent: claims.client_id, workload: false })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::jwt::testing::Signer;

    #[tokio::test]
    async fn takes_the_owners_session_and_agents_and_no_other_token() {
        let signer = Signer::start().await;
        let clerk = Clerk::new(&signer.url, "user_a".into(), Some("https://hub/mcp".into())).unwrap();
        for (agent, claims) in [
            (None, json!({ "sub": "user_a", "sid": "s" })),
            (Some("c1"), json!({ "sub": "user_a", "client_id": "c1", "aud": "https://hub/mcp" })),
            (Some("c1"), json!({ "sub": "user_a", "client_id": "c1", "aud": ["x", "https://hub/mcp"] })),
        ] {
            let who = clerk.identify(&signer.headers("k1", claims)).await.unwrap();
            assert_eq!(who, Principal { person: "user_a".into(), agent: agent.map(Into::into), workload: false });
        }
        for (what, kid, claims) in [
            ("another person", "k1", json!({ "sub": "user_b", "sid": "s" })),
            ("expired", "k1", json!({ "sub": "user_a", "sid": "s", "exp": 1000 })),
            ("another issuer", "k1", json!({ "sub": "user_a", "sid": "s", "iss": "https://elsewhere" })),
            ("an unknown key", "k2", json!({ "sub": "user_a", "sid": "s" })),
            ("an agent's token for another service", "k1", json!({ "sub": "user_a", "client_id": "c1", "aud": "https://hub/mcp/memory" })),
            ("an agent's token for no service", "k1", json!({ "sub": "user_a", "client_id": "c1" })),
            ("neither kind", "k1", json!({ "sub": "user_a" })),
        ] {
            assert!(clerk.identify(&signer.headers(kid, claims)).await.is_err(), "{what} was accepted");
        }
        assert!(clerk.identify(&HeaderMap::new()).await.is_err(), "no token was accepted");

        // A Tower that is an organization's takes whoever is active in it.
        let org = Clerk::new(&signer.url, "org_1".into(), None).unwrap();
        let member = signer.headers("k1", json!({ "sub": "user_b", "sid": "s", "o": { "id": "org_1" } }));
        assert_eq!(org.identify(&member).await.unwrap().person, "user_b");
        assert!(org.identify(&signer.headers("k1", json!({ "sub": "user_b", "sid": "s", "o": { "id": "org_2" } }))).await.is_err());
    }
}
