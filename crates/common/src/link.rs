//! The link: the one connection a device holds to its Tower. The device dials it, so nothing ever connects in to a device, and
//! everything between them travels over it.
//!
//! It is an HTTP upgrade on Tower's port, inside TLS with Tower's own key (`tls`), split into streams by yamux (`tokio-yamux`), whose keepalive also finds a dead link. The
//! device opens the first stream and talks the control frames below on it, one JSON object per line. Tower opens a stream for every
//! request it sends the device, and speaks plain HTTP/1.1 on it, so Pilot serves those with its ordinary router.
//!
//! From Zenoh, and only this: the open link is the device's liveliness, and what it declares (names only) lives as long as the link.

use std::time::Duration;

use axum::body::Body;
use futures_util::{SinkExt, StreamExt};
use http::{Request, Response, header};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::{Framed, LinesCodec};
use tokio_yamux::{Config, Control, Session, StreamHandle};

use crate::{
    contract::DeviceEvent,
    tls::{self, DialedStream, Fingerprint},
};

/// Where a device opens its link on Tower.
pub const LINK_PATH: &str = "/device/link";
/// The protocol named in the `Upgrade` header: the link inside TLS (`tls`).
pub const PROTOCOL: &str = "waypoint-link-tls";
/// The link without TLS. Tower still takes it from a device on an older version; no device asks for it any more, whatever answers.
pub const OLD_PROTOCOL: &str = "waypoint-link";
/// How long the first exchange may take.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest control frame: a batch of notices.
const MAX_FRAME: usize = 16 * 1024 * 1024;

/// yamux pings every 10 s and drops a link whose ping goes unanswered for 30 s.
pub fn config() -> Config {
    Config { keepalive_interval: Duration::from_secs(10), ..Config::default() }
}

/// What a device serves, by name. Sent after `Hello` and whenever it changes; each replaces the last.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Declaration {
    /// Connections made on the device: Tower routes `<connection>__<tool>` by these.
    pub connections: Vec<String>,
    /// Services that can be connected on the device.
    pub services: Vec<String>,
    /// Services whose app API the device serves at `/apps/<name>/`.
    pub apps: Vec<String>,
}

/// Device to Tower.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Up {
    /// The first frame: the device's id, `[a-z0-9-]`, unique within the tenant.
    Hello {
        device: String,
        /// What it is (`mac`), for a flavour that knows. One that does not leaves Tower with what it had.
        #[serde(default)]
        kind: Option<String>,
    },
    Declare(Declaration),
    /// Something agents see (tools, a connection's status) may have changed; Tower asks the device again when it needs to.
    Changed,
    /// Notices from the outbox. The device keeps them until Tower confirms this batch.
    Events {
        batch: u64,
        events: Vec<DeviceEvent>,
    },
}

/// Tower to device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Down {
    /// The link is accepted.
    Welcome,
    /// The link is refused, and why. Tower closes it.
    Refused { reason: String },
    /// Tower has committed the batch; the device may forget it.
    Committed { batch: u64 },
}

/// The control stream, as frames.
pub struct Frames(Framed<StreamHandle, LinesCodec>);

impl Frames {
    pub fn new(stream: StreamHandle) -> Self {
        Self(Framed::new(stream, LinesCodec::new_with_max_length(MAX_FRAME)))
    }

    pub async fn send(&mut self, frame: &impl Serialize) -> anyhow::Result<()> {
        Ok(self.0.send(serde_json::to_string(frame)?).await?)
    }

    /// The next frame; an error when the stream ends.
    pub async fn next<T: DeserializeOwned>(&mut self) -> anyhow::Result<T> {
        let line = self.0.next().await.ok_or_else(|| anyhow::anyhow!("the link closed"))??;
        Ok(serde_json::from_str(&line)?)
    }
}

/// The device's side: dials Tower, upgrades the request into the link, and refuses a Tower other than the `known` one. Gives the Tower it found.
pub async fn dial(
    client: &reqwest::Client,
    tower: &str,
    known: Option<Fingerprint>,
) -> anyhow::Result<(Session<DialedStream<reqwest::Upgraded>>, Fingerprint)> {
    let url = format!("{}{LINK_PATH}", tower.trim_end_matches('/'));
    let answer = client.get(&url).header(header::CONNECTION, "upgrade").header(header::UPGRADE, PROTOCOL).send().await?;
    anyhow::ensure!(answer.status() == http::StatusCode::SWITCHING_PROTOCOLS, "{url} answered {} instead of switching", answer.status());
    let (stream, found) = tls::connect(answer.upgrade().await?, known).await?;
    Ok((Session::new_client(stream, config()), found))
}

/// Tower's side: the link over a connection a device upgraded.
pub fn accepted<T: AsyncRead + AsyncWrite + Unpin>(io: T) -> Session<T> {
    Session::new_server(io, config())
}

/// Sends one HTTP request to the device on a stream of its own, and returns the answer as it streams in.
pub async fn request(control: &mut Control, request: Request<Body>) -> anyhow::Result<Response<Body>> {
    let stream = control.open_stream().await?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::debug!(error = %e, "a request over the link ended early");
        }
    });
    Ok(sender.send_request(request).await?.map(Body::new))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_say_what_they_are() {
        let up = serde_json::to_value(Up::Declare(Declaration { connections: vec!["broker".into()], ..Default::default() })).unwrap();
        assert_eq!(up, serde_json::json!({ "type": "declare", "connections": ["broker"], "services": [], "apps": [] }));
        let down: Down = serde_json::from_str(r#"{"type":"committed","batch":3}"#).unwrap();
        assert_eq!(down, Down::Committed { batch: 3 });
    }
}
