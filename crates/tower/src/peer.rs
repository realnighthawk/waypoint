//! Who is at the other end of a connection (ADR 0003, 2a). Tailscale is one adapter.

use std::{net::SocketAddr, path::PathBuf};

use anyhow::{Context, ensure};
use axum::body::{Body, to_bytes};
use http::{Request, header};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use tokio::net::UnixStream;

#[async_trait::async_trait]
pub trait PeerIdentity: Send + Sync {
    /// The stable id of the node a connection from `addr` comes from. An error if it is no node the adapter knows.
    async fn identify(&self, addr: SocketAddr) -> anyhow::Result<String>;
}

/// Asks the tailnet sidecar's local API (WhoIs). In userspace mode it proxies tailnet connections from localhost, and knows which is whose.
pub struct Tailscale {
    pub socket: PathBuf,
}

#[async_trait::async_trait]
impl PeerIdentity for Tailscale {
    async fn identify(&self, addr: SocketAddr) -> anyhow::Result<String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct WhoIs {
            node: Node,
        }
        #[derive(Deserialize)]
        struct Node {
            #[serde(rename = "StableID")]
            stable_id: String,
        }
        let io = UnixStream::connect(&self.socket).await.with_context(|| format!("connecting to {}", self.socket.display()))?;
        let (mut send, connection) = hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
        tokio::spawn(connection);
        let request =
            Request::get(format!("/localapi/v0/whois?addr={addr}")).header(header::HOST, "local-tailscaled.sock").body(Body::empty())?;
        let answer = send.send_request(request).await?;
        ensure!(answer.status().is_success(), "the tailnet does not know {addr} ({})", answer.status());
        let body = to_bytes(Body::new(answer.into_body()), 1 << 20).await?;
        let who: WhoIs = serde_json::from_slice(&body).context("reading WhoIs")?;
        ensure!(!who.node.stable_id.is_empty(), "WhoIs named no node for {addr}");
        Ok(who.node.stable_id)
    }
}

#[cfg(test)]
mod tests {
    use axum::{Router, extract::RawQuery, http::StatusCode, routing::get};

    use super::*;

    #[tokio::test]
    async fn whois_names_a_tailnet_node_and_refuses_anyone_else() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("ts.sock");
        let api = Router::new().route(
            "/localapi/v0/whois",
            get(async |RawQuery(q): RawQuery| match q.as_deref() {
                Some("addr=127.0.0.1:4000") => Ok(r#"{"Node":{"ID":1,"StableID":"n1CNTRL","Name":"pi-1.ts.net."},"UserProfile":{}}"#),
                _ => Err(StatusCode::NOT_FOUND),
            }),
        );
        tokio::spawn(axum::serve(tokio::net::UnixListener::bind(&socket).unwrap(), api).into_future());
        let tailscale = Tailscale { socket };
        assert_eq!(tailscale.identify("127.0.0.1:4000".parse().unwrap()).await.unwrap(), "n1CNTRL");
        assert!(tailscale.identify("127.0.0.1:4001".parse().unwrap()).await.is_err());
    }
}
