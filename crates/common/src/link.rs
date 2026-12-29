//! The link: the one connection a device holds to its Tower. The device dials it, so nothing ever connects in to a device, and
//! everything between them travels over it.
//!
//! It is a WebSocket on Tower's port, which passes any proxy on the way. Its messages carry TLS with Tower's own key (`tls`), split into streams by
//! yamux (`tokio-yamux`), whose keepalive also finds a dead link. The device opens the first stream and talks the control frames below on it, one JSON object per line. Tower opens a stream for every
//! request it sends the device, and speaks plain HTTP/1.1 on it, so Pilot serves those with its ordinary router.
//!
//! From Zenoh, and only this: the open link is the device's liveliness, and what it declares (names only) lives as long as the link.

use std::{collections::BTreeMap, time::Duration};

use anyhow::Context;
use axum::body::Body;
use bytes::Bytes;
use futures_util::{Sink, SinkExt, Stream, StreamExt, future};
use http::{Request, Response, header};
use hyper_util::rt::TokioIo;
use rmcp::model::Tool;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::client::generate_key, protocol::Role},
};
use tokio_util::{
    codec::{Framed, LinesCodec},
    io::{CopyToBytes, SinkWriter, StreamReader},
};
use tokio_yamux::{Config, Control, Session, StreamHandle};

use crate::{
    contract::DeviceEvent,
    tls::{self, DialedStream, Fingerprint},
};

/// Where a device opens its link on Tower.
pub const LINK_PATH: &str = "/device/link";
/// Beside it, for a Tower that devices sign in to: the app as an OAuth client (a client ID metadata document), which whoever fronts Tower serves.
pub const CLIENT_PATH: &str = "/device/client.json";
/// And where the person's browser returns after signing a device in from the Hub (ADR 0009), which gives the device what it returned with.
pub const SIGNED_IN_PATH: &str = "/device/signed-in";
/// Where a device that is not signed in waits to be claimed (ADR 0009): its upgrade's answer gives its code (`CODE_HEADER`), and TLS begins
/// only once the person claims that code in the Hub. Waiting, it serves only its sign-in API, and Tower lists nothing of it.
pub const WAIT_PATH: &str = "/device/wait";
/// The code a waiting device is claimed by, in the answer to its upgrade.
pub const CODE_HEADER: &str = "waypoint-code";
/// On a wait whoever fronts Tower hands on once its person claimed it: the code, with that person's sign-in, so Tower takes it as claimed.
pub const CLAIMED_HEADER: &str = "waypoint-claimed";
/// How long a waiting device's code is good for; then it waits anew, with another.
pub const CODE_FOR: Duration = Duration::from_secs(10 * 60);

/// A code for a waiting device, as a person reads and types it: `KTRM-4821`, of letters and digits that can't be taken for others.
pub fn new_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 8];
    rustls::crypto::aws_lc_rs::default_provider().secure_random.fill(&mut bytes).expect("the system's randomness");
    let code: String = bytes.iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect();
    format!("{}-{}", &code[..4], &code[4..])
}

/// A code as a person typed it: upper case, with its hyphen, whatever spaces or case they gave.
pub fn read_code(typed: &str) -> String {
    let code: String = typed.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect();
    if code.len() == 8 { format!("{}-{}", &code[..4], &code[4..]) } else { code }
}
/// Beside them, where a signed-in phone gives how to notify it, and gets the address that wakes it (`Up::Hello`).
pub const WAKE_PATH: &str = "/device/wake";
/// And where it gives a Live Activity's push token, and gets the address that updates it with a session's sealed steps (`Up::Carry`).
pub const ACTIVITY_PATH: &str = "/device/activity";
/// The WebSocket's subprotocol: the link inside TLS (`tls`), in binary messages.
pub const PROTOCOL: &str = "waypoint-link-tls";
/// The link without TLS, straight on an `Upgrade` of this name, as `PROTOCOL` once was too. Tower still takes both from a device on an older
/// version; no device asks for them any more, whatever answers.
pub const OLD_PROTOCOL: &str = "waypoint-link";
/// How long a sleeping device may take to link once it is called.
pub const WAKE_TIMEOUT: Duration = Duration::from_secs(20);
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
    /// The person pressed Stop on the device: it stays linked, and refuses every call until they resume. A device from before says
    /// nothing, which is not stopped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
}

/// The tools a device offers, by whom to, for Tower to list while it sleeps. The device's own rules have been applied.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Offers {
    /// To the person themselves.
    pub person: Vec<Tool>,
    /// To an agent no rule names.
    pub anyone: Vec<Tool>,
    /// To each agent a rule names.
    pub agents: BTreeMap<String, Vec<Tool>>,
    /// Which tool each listed here is, `<connection>__<tool>`, by the name the device gave it (ADR 0008), for the person's view of the
    /// device. A device from before names its tools `<connection>__<tool>` already and says none (`tool_of`).
    #[serde(default)]
    pub tools: BTreeMap<String, String>,
}

impl Offers {
    /// Which tool a name listed here is.
    pub fn tool_of(&self, name: &str) -> Option<crate::contract::ToolName> {
        crate::contract::ToolName::parse(self.tools.get(name).map_or(name, String::as_str)).ok()
    }
}

/// A session a device follows for someone (ADR 0006): the device streams what changes until it ends, and only one may run at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowRequest {
    /// Which of its connections to follow: `<connection>__<tool>`, as agents name tools.
    pub tool: String,
    /// What the person asked for, in the tool's own arguments.
    #[serde(default)]
    pub arguments: Option<serde_json::Value>,
    /// How long it may run at most; the device also ends it sooner if it cannot go on, and the person may stop it.
    pub seconds: u32,
    /// Which agent asked, so the person sees who asks before accepting (ADR 0006). None when it is unknown.
    #[serde(default)]
    pub agent: Option<String>,
}

/// What a device follows now, for Tower to tell the person: one of any number it runs at once (ADR 0011).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Following {
    pub id: String,
    /// `<connection>__<tool>`, as agents name tools.
    pub tool: String,
    /// How long it may run at most.
    pub seconds: u32,
}

/// Device to Tower.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Up {
    /// The first frame: the device's id, `[a-z0-9-]`, unique within the tenant.
    Hello {
        device: String,
        /// What it is (`mac`), for a flavour that knows. One that does not leaves Tower with what it had.
        #[serde(default)]
        kind: Option<String>,
        /// Which of the person's installs it is, if Tower knows it by their sign-in: a secret of its own.
        #[serde(default)]
        key: Option<String>,
        /// For a device that sleeps between links: an address that wakes it when posted to, as a browser's push subscription has one. Tower
        /// keeps its tools listed and calls it there. None: it is offline once its link ends.
        #[serde(default)]
        wake: Option<String>,
    },
    Declare(Declaration),
    /// After a declaration and whenever it changes, from a device that can be woken.
    Offered(Offers),
    /// Something agents see (tools, a connection's status) may have changed; Tower asks the device again when it needs to.
    Changed,
    /// Notices from the outbox. The device keeps them until Tower confirms this batch.
    Events {
        batch: u64,
        events: Vec<DeviceEvent>,
    },
    /// A change of a session's: it began, an update of it, or it ended. `id` is the session's, and `state` says which. The device sends one
    /// whenever something changed since last, and again while the session runs, so Tower need not ask twice for the same thing.
    Follow {
        id: String,
        state: FollowState,
        /// `0` when it begins; each change and its end take the next number.
        seq: u64,
        /// The change, in words for the agent to read; when it has ended, why it ended.
        text: Option<String>,
        /// How many images or recordings the change has besides, kept on the device until the agent reads it: Tower fetches them then
        /// (ADR 0012 decision 7), so the control stream carries only what is small.
        #[serde(default, skip_serializing_if = "is_zero")]
        media: u32,
    },
    /// The person is signing this device out (ADR 0009): said before it forgets its sign-in, so Tower stops listing and waking it. It is
    /// signed out at Tower until it next links.
    SignedOut,
    /// How to reach the person with a session's steps while this device sleeps (ADR 0007 decision 2): an address from whoever fronts
    /// Tower, and a key of the device's own. Tower seals each step with the key (`seal`, under the session's id) and posts it to the
    /// address, and posts that it ended once it does. Said once its Live Activity, or what else shows it, has an address, and again if
    /// that changes; a device that does not sleep says nothing of the kind.
    Carry {
        id: String,
        address: String,
        /// 32 bytes, base64.
        key: String,
    },
}

/// How a session stands, as the device says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowState {
    /// It is running, and this is its first word.
    Started,
    /// A change of it.
    Changed,
    /// It ended: `text` says why, in words for the agent.
    Ended,
}

/// Tower to device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Down {
    /// The link is accepted.
    Welcome,
    /// The link is refused, and why. Tower closes it.
    Refused {
        reason: String,
        /// The person removed this device. It signs itself out, and does not try again.
        #[serde(default)]
        removed: bool,
    },
    /// Tower has committed the batch; the device may forget it.
    Committed { batch: u64 },
    /// Tower has taken the device's `Up::SignedOut`: it may forget its sign-in and let go of the link.
    SignedOut,
    /// Follow something for a bounded time (ADR 0006), beside any other session the device runs (ADR 0011). The device holds the ask until the
    /// person accepts it there, then answers with `Up::Follow`, `started` first; a declined or unanswered ask ends instead.
    Follow { id: String, request: FollowRequest },
    /// Report progress on something an agent is doing, for a bounded time (ADR 0006). Like `Follow`, the device holds the ask until the person
    /// accepts it there; then the agent's steps arrive as `Words` and the device shows them. A declined or unanswered ask ends instead.
    Progress { id: String, seconds: u32, agent: Option<String> },
    /// A step of a progress session's, for the person to read on the device. `text` null says the agent is done with it: the device ends the
    /// display. Steps that arrive before the person has accepted are shown once they do.
    Words { id: String, text: Option<String> },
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

/// What the bytes of a link travel in.
pub trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// The bytes a WebSocket's binary messages carry, whichever library's it is: `wrap` and `open` make and read its messages.
pub fn over_socket<S, M, E>(socket: S, wrap: fn(Bytes) -> M, open: fn(M) -> Option<Bytes>) -> Box<dyn Io>
where
    S: Stream<Item = Result<M, E>> + Sink<M, Error = E> + Send + 'static,
    M: Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
{
    let (send, receive) = socket.split();
    let receive = receive.filter_map(move |m| future::ready(m.map(open).map_err(std::io::Error::other).transpose()));
    let send = send.sink_map_err(std::io::Error::other).with(move |bytes| future::ok::<_, std::io::Error>(wrap(bytes)));
    Box::new(tokio::io::join(StreamReader::new(receive), SinkWriter::new(CopyToBytes::new(send))))
}

/// Why Tower, or what is in front of it, did not take a link.
#[derive(Debug, thiserror::Error)]
#[error("{url} answered {status}")]
pub struct NotTaken {
    pub url: String,
    pub status: http::StatusCode,
}

/// The device's side: dials Tower, with `token` if the person signed in there, and refuses a Tower other than the `known` one. Gives the Tower it
/// found. `client` must speak HTTP/1.1, the only one with upgrades.
pub async fn dial(
    client: &reqwest::Client,
    tower: &str,
    token: Option<&str>,
    known: Option<Fingerprint>,
) -> anyhow::Result<(Session<DialedStream<Box<dyn Io>>>, Fingerprint)> {
    let (_, io) = upgrade(client, &format!("{}{LINK_PATH}", tower.trim_end_matches('/')), token).await?;
    secure(io, known).await
}

/// The link inside TLS on what a device upgraded, with Tower's key: the `known` one, if the device knows one.
pub async fn secure(io: Box<dyn Io>, known: Option<Fingerprint>) -> anyhow::Result<(Session<DialedStream<Box<dyn Io>>>, Fingerprint)> {
    let (stream, found) = tls::connect(io, known).await?;
    Ok((Session::new_client(stream, config()), found))
}

/// Upgrades `url` to the link's WebSocket, with `token` if any, and gives the answer's headers and what it carries.
pub async fn upgrade(client: &reqwest::Client, url: &str, token: Option<&str>) -> anyhow::Result<(http::HeaderMap, Box<dyn Io>)> {
    let url = url.to_owned();
    let mut request = client
        .get(&url)
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::SEC_WEBSOCKET_KEY, generate_key())
        .header(header::SEC_WEBSOCKET_PROTOCOL, PROTOCOL);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let answer = request.send().await?;
    if answer.status() != http::StatusCode::SWITCHING_PROTOCOLS {
        return Err(NotTaken { url, status: answer.status() }.into());
    }
    let headers = answer.headers().clone();
    let upgraded = answer.upgrade().await.context("opening the WebSocket")?;
    let socket = WebSocketStream::from_raw_socket(upgraded, Role::Client, None).await;
    Ok((headers, over_socket(socket, Message::Binary, |m| if let Message::Binary(bytes) = m { Some(bytes) } else { None })))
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

fn is_zero(n: &u32) -> bool {
    *n == 0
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
        let progress: Down = serde_json::from_str(r#"{"type":"progress","id":"s","seconds":300,"agent":"claude"}"#).unwrap();
        assert_eq!(progress, Down::Progress { id: "s".into(), seconds: 300, agent: Some("claude".into()) });
        let words: Down = serde_json::from_str(r#"{"type":"words","id":"s","text":null}"#).unwrap();
        assert_eq!(words, Down::Words { id: "s".into(), text: None });
    }
}
