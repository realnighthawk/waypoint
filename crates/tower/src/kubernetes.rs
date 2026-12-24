//! Kubernetes as a caller-identity adapter: workloads beside Tower that Tower is told to accept, by the service-account token the cluster
//! mints for them. Such a token is for one audience, so only a pod given one for Tower has one.

use std::{path::Path, time::Duration};

use anyhow::{Context, ensure};
use axum::http::HeaderMap;
use serde::Deserialize;

use crate::{
    auth::{CallerIdentity, Principal},
    jwt::{Audience, Issuer, claimed_issuer},
};

const AUDIENCE: &str = "waypoint-tower";
/// Tower's own token and the cluster's CA, to fetch the cluster's keys with: they are not public.
const MOUNT: &str = "/var/run/secrets/kubernetes.io/serviceaccount";

pub struct Kubernetes {
    issuer: Issuer,
    accepts: Vec<String>,
    person: String,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    aud: Audience,
}

impl Kubernetes {
    /// `accepts` are service accounts (`system:serviceaccount:<namespace>:<name>`), acting for `person`.
    pub fn in_cluster(accepts: Vec<String>, person: String) -> anyhow::Result<Self> {
        let token = Path::new(MOUNT).join("token");
        let own = std::fs::read_to_string(&token).with_context(|| format!("reading {}", token.display()))?;
        let ca = reqwest::Certificate::from_pem(&std::fs::read(Path::new(MOUNT).join("ca.crt")).context("reading the cluster's CA")?)?;
        let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).tls_certs_only([ca]).build()?;
        let keys = "https://kubernetes.default.svc/openid/v1/jwks".to_owned();
        Ok(Self { issuer: Issuer::new(&claimed_issuer(own.trim())?, keys, Some(token), http), accepts, person })
    }
}

#[async_trait::async_trait]
impl CallerIdentity for Kubernetes {
    async fn identify(&self, headers: &HeaderMap) -> anyhow::Result<Principal> {
        let claims: Claims = self.issuer.claims(headers).await?;
        ensure!(claims.aud.is(AUDIENCE), "{}'s token is for another service", claims.sub);
        ensure!(self.accepts.contains(&claims.sub), "{} is not a workload this Tower serves", claims.sub);
        Ok(Principal { person: self.person.clone(), agent: Some(claims.sub), workload: true })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::jwt::testing::Signer;

    #[tokio::test]
    async fn takes_the_named_workloads_with_a_token_for_tower() {
        let signer = Signer::start().await;
        let keys = format!("{}/.well-known/jwks.json", signer.url);
        let workload = "system:serviceaccount:t1:tenant";
        let cluster = Kubernetes {
            issuer: Issuer::new(&signer.url, keys, None, reqwest::Client::new()),
            accepts: vec![workload.into()],
            person: "user_a".into(),
        };
        let who = cluster.identify(&signer.headers("k1", json!({ "sub": workload, "aud": [AUDIENCE] }))).await.unwrap();
        assert_eq!(who, Principal { person: "user_a".into(), agent: Some(workload.into()), workload: true });
        for (what, claims) in [
            ("a token for the cluster's API", json!({ "sub": workload, "aud": ["https://kubernetes.default.svc"] })),
            ("another tenant's workload", json!({ "sub": "system:serviceaccount:t2:tenant", "aud": [AUDIENCE] })),
            ("another workload", json!({ "sub": "system:serviceaccount:t1:default", "aud": [AUDIENCE] })),
        ] {
            assert!(cluster.identify(&signer.headers("k1", claims)).await.is_err(), "{what} was accepted");
        }
    }
}
