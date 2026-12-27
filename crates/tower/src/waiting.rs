//! The waiting room (ADR 0009): where a device that is not signed in waits until its person claims it in the Hub, by the code it shows,
//! and is then signed in through its own sign-in API. Waiting, a device is in no list of Tower's and offers nothing; Tower reaches only its
//! sign-in API. Signed in, it links as any device does, and its waiting link ends.
//!
//! A device dials `WAIT_PATH`. Unclaimed, Tower gives it a code in its upgrade's answer and holds it, with nothing said, until the code is
//! claimed (`claim`) or `CODE_FOR` has passed. Whoever fronts Tower may hold it instead, as it cannot tell whose it is until it is claimed:
//! then it hands it on claimed (`CLAIMED_HEADER`), with the person's sign-in, and Tower takes it at once.

use std::{collections::HashMap, sync::Mutex, time::Duration};

use anyhow::{Context, bail};
use axum::{
    body::Body,
    extract::{FromRequest, Request, State, WebSocketUpgrade, ws::Message},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use common::{
    contract::check_connection_name,
    link::{self, CLAIMED_HEADER, CODE_FOR, CODE_HEADER, Down, Frames, HELLO_TIMEOUT, Io, PROTOCOL, Up, over_socket},
};
use futures_util::StreamExt;
use tokio::sync::{broadcast, oneshot};
use tokio_yamux::Control;

use crate::Tower;

/// The paths of a waiting device's that Tower carries the Hub's calls to: its sign-in, and nothing else.
pub const SIGN_IN_PATHS: [&str; 2] = ["/api/sign-in", "/api/sign-in/finish"];

#[derive(Default)]
pub struct Waiting {
    /// The devices waiting to be claimed, by code: each waits for its claim.
    room: Mutex<HashMap<String, oneshot::Sender<()>>>,
    /// Those claimed, by code, once they said who they are.
    joined: Mutex<HashMap<String, Joined>>,
    /// Those handed on claimed by whoever fronts Tower, until they have said who they are.
    handed: Mutex<std::collections::HashSet<String>>,
    /// Fires when one has joined or left.
    changed: WaitingChanged,
}

struct WaitingChanged(broadcast::Sender<()>);

impl Default for WaitingChanged {
    fn default() -> Self {
        Self(broadcast::channel(16).0)
    }
}

struct Joined {
    /// The id it gave, as it will link by once signed in.
    device: String,
    /// Opens streams on its waiting link, one per request.
    control: Control,
    /// Which waiting link it is, so a late end of an old one does not take a newer one's place.
    link: u64,
}

/// A claimed device, as the Hub lists it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Claimed {
    pub code: String,
    pub device: String,
}

impl Waiting {
    /// Claims a waiting device by its code, and gives it once it has said who it is, within `limit`. None: no device waits with that code,
    /// or it did not answer.
    pub async fn claim(&self, code: &str, limit: Duration) -> Option<Claimed> {
        let mut changed = self.changed.0.subscribe(); // before claiming, so its joining is not missed
        // Held here, it is claimed now; handed on claimed, or joined already, it needs no claim, only its hello.
        let held = self.room.lock().unwrap().remove(code);
        match held {
            Some(claim) => claim.send(()).ok()?,
            None if self.joined(code).is_some() || self.handed.lock().unwrap().contains(code) => {}
            None => return None,
        }
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            if let Some(claimed) = self.joined(code) {
                return Some(claimed);
            }
            tokio::time::timeout_at(deadline, changed.recv()).await.ok()?.ok()?;
        }
    }

    fn joined(&self, code: &str) -> Option<Claimed> {
        self.joined.lock().unwrap().get(code).map(|j| Claimed { code: code.to_owned(), device: j.device.clone() })
    }

    /// The devices claimed and waiting to be signed in.
    pub fn claimed(&self) -> Vec<Claimed> {
        let mut all: Vec<_> =
            self.joined.lock().unwrap().iter().map(|(code, j)| Claimed { code: code.clone(), device: j.device.clone() }).collect();
        all.sort_by(|a, b| a.code.cmp(&b.code));
        all
    }

    /// Carries one of the Hub's calls to a claimed device's sign-in API. None: no device is claimed with that code.
    pub async fn request(&self, code: &str, request: Request<Body>) -> Option<anyhow::Result<Response<Body>>> {
        let mut control = self.joined.lock().unwrap().get(code)?.control.clone();
        Some(link::request(&mut control, request).await)
    }
}

/// `WAIT_PATH`: a device that is not signed in waits here, unclaimed, or handed on claimed by whoever fronts Tower.
pub async fn accept(State(tower): State<Tower>, request: Request) -> Response {
    let claimed = request.headers().get(CLAIMED_HEADER).and_then(|v| v.to_str().ok()).map(link::read_code);
    if claimed.is_some() && !handed_on_by_its_person(&tower, request.headers().clone()).await {
        return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")], "a claimed device comes with its person's sign-in")
            .into_response();
    }
    let socket = match WebSocketUpgrade::from_request(request, &()).await {
        Ok(socket) => socket.protocols([PROTOCOL]),
        Err(refused) => return refused.into_response(),
    };
    let code = claimed.clone().unwrap_or_else(link::new_code);
    if claimed.is_some() {
        tower.waiting.handed.lock().unwrap().insert(code.clone());
    }
    let held = claimed.is_none().then(|| {
        let (claim, claimed) = oneshot::channel();
        tower.waiting.room.lock().unwrap().insert(code.clone(), claim);
        claimed
    });
    let (waiting, at) = (tower.clone(), code.clone());
    let mut answer = socket
        .on_upgrade(async move |socket| {
            let io = over_socket(socket, Message::Binary, |m| if let Message::Binary(bytes) = m { Some(bytes) } else { None });
            if let Some(claimed) = held {
                // Nothing is said until it is claimed: the device's TLS waits, and so does it.
                let claimed = tokio::time::timeout(CODE_FOR, claimed).await;
                waiting.waiting.room.lock().unwrap().remove(&at);
                if !matches!(claimed, Ok(Ok(()))) {
                    return;
                }
            }
            if let Err(e) = serve(&waiting, &at, io).await {
                tracing::info!(code = at, error = %format!("{e:#}"), "a waiting device's link ended");
            }
            waiting.waiting.handed.lock().unwrap().remove(&at);
        })
        .into_response();
    answer.headers_mut().insert(CODE_HEADER, HeaderValue::from_str(&code).expect("a code is ASCII"));
    answer
}

/// A claimed wait is the person's own: their sign-in, as the auth layer checks it for the Hub, and not an agent's. A Tower with no auth
/// layer takes none handed on: its own room is the only one.
async fn handed_on_by_its_person(tower: &Tower, headers: axum::http::HeaderMap) -> bool {
    let Some(auth) = &tower.auth else { return false };
    crate::auth::identify(auth, &headers).await.is_ok_and(|who| who.agent.is_none())
}

/// A claimed device's waiting link: it says who it is, and is held, carrying only the Hub's calls to its sign-in API, until it ends.
async fn serve(tower: &Tower, code: &str, io: Box<dyn Io>) -> anyhow::Result<()> {
    static LINKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let link = LINKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let secured = tokio::time::timeout(HELLO_TIMEOUT, tower.key.acceptor()?.accept(io)).await;
    let stream = secured.map_err(anyhow::Error::from).and_then(|s| Ok(s?)).context("proving to a waiting device that this is Tower")?;
    let mut session = link::accepted(stream);
    let control = session.control();
    let first = tokio::time::timeout(HELLO_TIMEOUT, session.next()).await.context("no control stream")?.context("closed at once")??;
    let mut frames = Frames::new(first);
    // Driving the session carries every stream: the control stream, and the Hub's calls. A waiting device opens no other.
    let drive = async {
        while let Some(stream) = session.next().await {
            drop(stream?);
        }
        anyhow::Ok(())
    };
    let talk = async {
        let device = match tokio::time::timeout(HELLO_TIMEOUT, frames.next()).await.context("no hello")?? {
            Up::Hello { device, .. } => device,
            other => bail!("the first frame was {other:?}, not hello"),
        };
        check_connection_name(&device)?;
        frames.send(&Down::Welcome).await?;
        tracing::info!(code, device, "a claimed device waits to be signed in");
        tower.waiting.joined.lock().unwrap().insert(code.to_owned(), Joined { device, control, link });
        tower.waiting.handed.lock().unwrap().remove(code);
        let _ = tower.waiting.changed.0.send(());
        // It says nothing more; held until its link ends.
        std::future::pending::<anyhow::Result<()>>().await
    };
    let ended = tokio::select! {
        ended = drive => ended,
        ended = talk => ended,
    };
    let mut joined = tower.waiting.joined.lock().unwrap();
    if joined.get(code).is_some_and(|j| j.link == link) {
        joined.remove(code);
    }
    drop(joined);
    let _ = tower.waiting.changed.0.send(());
    ended
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_reads_as_typed() {
        let code = link::new_code();
        assert_eq!(code.len(), 9);
        assert_eq!(link::read_code(&code.to_lowercase().replace('-', " ")), code);
        assert_ne!(link::new_code(), code, "each is its own");
    }

    #[tokio::test]
    async fn a_code_no_device_waits_with_claims_nothing() {
        let waiting = Waiting::default();
        assert_eq!(waiting.claim("KTRM-4821", Duration::from_millis(10)).await, None);
        assert!(waiting.claimed().is_empty());
    }
}
