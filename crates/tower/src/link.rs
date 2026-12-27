//! Tower's end of the link (`common::link`): accepts a device's upgrade, admits it on the control stream, keeps its declarations while
//! the link is open, confirms each batch of notices once committed, and lets Tower send the device requests over the link.

use std::{
    net::SocketAddr,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use anyhow::{Context, bail};
use axum::{
    extract::{ConnectInfo, FromRequest, Request, State, WebSocketUpgrade, ws::Message},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use common::{
    contract::check_connection_name,
    link::{self, Down, Frames, HELLO_TIMEOUT, Io, OLD_PROTOCOL, PROTOCOL, Up, over_socket},
};
use futures_util::StreamExt;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_yamux::Session;

use crate::{
    Tower,
    devices::wakes,
    events,
    records::{self, Install},
};

/// How long a refused device may take to hear why.
const LAST_WORDS: Duration = Duration::from_secs(5);

/// What a link's device is known by.
#[derive(Clone, Copy)]
enum Via {
    /// Its person's sign-in, for this Tower, checked. Which of their installs it is, it says itself.
    SignIn,
    /// The node it comes from, if Tower can tell nodes apart.
    Node(Option<SocketAddr>),
}

/// A token is checked, whatever network it comes by. Without one, a device must be on a network Tower knows, or, where devices sign in, do that.
async fn via(tower: &Tower, headers: &HeaderMap, from: Option<SocketAddr>) -> anyhow::Result<Via> {
    match &tower.logins {
        Some(logins) if headers.contains_key(header::AUTHORIZATION) => logins.identify(headers).await.map(|_| Via::SignIn),
        Some(_) if tower.peers.is_none() => bail!("no sign-in"),
        _ => Ok(Via::Node(from)),
    }
}

pub async fn accept(State(tower): State<Tower>, request: Request) -> Response {
    let from = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let headers = request.headers().clone();
    let via = match via(&tower, &headers, from).await {
        Ok(via) => via,
        Err(why) => {
            tracing::warn!(why = %format!("{why:#}"), "a device's sign-in was not accepted");
            return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")], "sign in first").into_response();
        }
    };
    let asked = headers.get(header::UPGRADE).map(|v| v.as_bytes().to_ascii_lowercase()).unwrap_or_default();
    if asked == b"websocket" {
        let socket = match WebSocketUpgrade::from_request(request, &()).await {
            Ok(socket) => socket.protocols([PROTOCOL]),
            Err(refused) => return refused.into_response(),
        };
        return socket.on_upgrade(async move |socket| {
            let io = over_socket(socket, Message::Binary, |m| if let Message::Binary(bytes) = m { Some(bytes) } else { None });
            ended(serve_secured(&tower, via, io).await);
        });
    }
    let Some(protocol) = [PROTOCOL, OLD_PROTOCOL].into_iter().find(|p| p.as_bytes() == asked) else {
        return (StatusCode::BAD_REQUEST, "a device link is a WebSocket").into_response();
    };
    let upgrade = hyper::upgrade::on(request);
    tokio::spawn(async move {
        ended(match upgrade.await {
            Ok(io) if protocol == OLD_PROTOCOL => serve(&tower, via, link::accepted(TokioIo::new(io))).await,
            Ok(io) => serve_secured(&tower, via, Box::new(TokioIo::new(io))).await,
            Err(e) => Err(e.into()),
        });
    });
    ([(header::CONNECTION, "upgrade"), (header::UPGRADE, protocol)], StatusCode::SWITCHING_PROTOCOLS).into_response()
}

fn ended(link: anyhow::Result<()>) {
    tracing::warn!(error = %format!("{:#}", link.unwrap_err()), "device link ended");
}

/// A link inside TLS, with Tower's key.
async fn serve_secured(tower: &Tower, via: Via, io: Box<dyn Io>) -> anyhow::Result<()> {
    let secured = tokio::time::timeout(HELLO_TIMEOUT, tower.key.acceptor()?.accept(io)).await;
    let stream = secured.map_err(anyhow::Error::from).and_then(|s| Ok(s?)).context("proving to a device that this is Tower")?;
    serve(tower, via, link::accepted(stream)).await
}

/// One device's link, until it ends. Returns only with why.
async fn serve<T: AsyncRead + AsyncWrite + Unpin>(tower: &Tower, via: Via, mut session: Session<T>) -> anyhow::Result<()> {
    static LINKS: AtomicU64 = AtomicU64::new(0);
    let link = LINKS.fetch_add(1, Ordering::Relaxed);
    let control = session.control();
    let first = tokio::time::timeout(HELLO_TIMEOUT, session.next()).await.context("no control stream")?.context("closed at once")??;
    let mut frames = Frames::new(first);

    // Driving the session carries every stream: this control stream and Tower's requests. A device opens no other stream.
    let drive = async {
        while let Some(stream) = session.next().await {
            drop(stream?);
            tracing::warn!("a device opened a second stream; ignored");
        }
        bail!("the link closed")
    };
    let talk = async {
        let (device, kind, key, wake) = match tokio::time::timeout(HELLO_TIMEOUT, frames.next()).await.context("no hello")?? {
            Up::Hello { device, kind, key, wake } => {
                (device, kind.filter(|k| check_connection_name(k).is_ok()), key, wake.filter(|url| wakes(url)))
            }
            other => bail!("the first frame was {other:?}, not hello"),
        };
        let admitted = match check_connection_name(&device) {
            Ok(()) => match via {
                Via::Node(from) => bind(tower, &device, from).await,
                Via::SignIn => bind_install(tower, &device, key.as_deref()).await,
            },
            Err(e) => Err(e.to_string().into()),
        };
        let admitted =
            admitted.and_then(|()| Ok(tower.devices.attach(&device, link, control, matches!(via, Via::SignIn), wake.clone())?));
        if let Err(Refusal { reason, removed }) = admitted {
            frames.send(&Down::Refused { reason: reason.clone(), removed }).await?;
            // The device hangs up once it has heard; hanging up first could cut the reason off.
            let _ = tokio::time::timeout(LAST_WORDS, frames.next::<Up>()).await;
            bail!("refused {device:?}: {reason}");
        }
        tracing::info!(device, "device linked");
        let _attached = Attached { tower, device: &device, link };
        records::seen(&tower.db, &device, kind.as_deref()).await.context("recording the device")?;
        records::wakes(&tower.db, &device, wake.as_deref()).await.context("recording how to wake the device")?;
        follow(tower, &device, &mut frames).await
    };
    tokio::select! {
        ended = drive => ended,
        ended = talk => ended,
    }
}

/// Why a device is not admitted, told to it. What went wrong here is only logged.
struct Refusal {
    reason: String,
    removed: bool,
}

impl<T: Into<String>> From<T> for Refusal {
    fn from(reason: T) -> Self {
        Self { reason: reason.into(), removed: false }
    }
}

/// Holds the device id to the install that first linked as it.
async fn bind_install(tower: &Tower, device: &str, key: Option<&str>) -> Result<(), Refusal> {
    let key = key.filter(|k| k.len() >= 32 && k.len() <= 128).ok_or("a device that signs in needs a key of its own")?;
    match records::bind_install(&tower.db, device, key).await {
        Ok(Install::Bound { was }) => {
            if let Some(was) = was {
                tower.devices.remove(&was).await;
            }
            Ok(())
        }
        Ok(Install::Taken) => {
            Err(format!("you have another device named {device:?}; give this one another name, or remove that one in the Hub").into())
        }
        Ok(Install::Removed) => Err(Refusal { reason: "this device was removed".into(), removed: true }),
        Err(e) => {
            tracing::error!(device, error = %e, "binding an install");
            Err("Tower could not look this device up".into())
        }
    }
}

/// Holds the device id to its node, if Tower can tell nodes apart.
async fn bind(tower: &Tower, device: &str, from: Option<SocketAddr>) -> Result<(), Refusal> {
    let Some(peers) = &tower.peers else { return Ok(()) };
    let bound = async {
        let from = from.context("the link's address is unknown")?;
        let peer = tokio::time::timeout(HELLO_TIMEOUT, peers.identify(from)).await.context("identifying the peer took too long")??;
        anyhow::Ok((records::bind(&tower.db, device, &peer).await?, peer))
    };
    match bound.await {
        Ok((true, _)) => Ok(()),
        Ok((false, peer)) => {
            tracing::warn!(device, peer, "a link was refused: the id is another node's, or the node is another device");
            Err(format!(
                "device {device:?} belongs to another machine, or this machine to another device; remove it in the Hub to link anew"
            )
            .into())
        }
        Err(e) => {
            tracing::error!(device, error = %format!("{e:#}"), "a link's peer was not identified");
            Err("Tower could not tell which machine this is".into())
        }
    }
}

/// Detaches the device however its link ends.
struct Attached<'a> {
    tower: &'a Tower,
    device: &'a str,
    link: u64,
}

impl Drop for Attached<'_> {
    fn drop(&mut self) {
        self.tower.devices.detach(self.device, self.link);
        tracing::info!(device = self.device, "device unlinked");
        let (db, id) = (self.tower.db.clone(), self.device.to_owned());
        tokio::spawn(async move {
            if let Err(e) = records::left(&db, &id).await {
                tracing::error!(device = id, error = %e, "recording the device unlinked");
            }
        });
    }
}

/// The control stream after the welcome: what the device says, and what Tower asks of it (ADR 0006).
async fn follow(tower: &Tower, id: &str, frames: &mut Frames) -> anyhow::Result<()> {
    frames.send(&Down::Welcome).await?;
    // This link is offered the ask again if it stands: it may not be the link the ask was first sent to, and one that
    // does not last — a phone's waking extension — must not have consumed it from the app that will show it. Then the
    // asks and steps made while this link was being taken, in order.
    tower.devices.reoffer(id);
    while let Some(frame) = tower.devices.take(id) {
        frames.send(&frame).await?;
    }
    loop {
        tokio::select! {
            up = frames.next::<Up>() => match up? {
                Up::Declare(declared) => {
                    let declared = tower.devices.declare(id, declared);
                    records::keep(&tower.db, id, Some(&declared), None).await?;
                }
                Up::Offered(offers) => {
                    records::keep(&tower.db, id, None, Some(&offers)).await?;
                    tower.devices.offered(id, offers);
                }
                Up::Changed => tower.devices.notify(),
                Up::Events { batch, events } => {
                    events::commit(&tower.db, id, &events).await?;
                    tower.committed.send_replace(());
                    frames.send(&Down::Committed { batch }).await?;
                }
                Up::Follow { id: session, state, seq, text } => {
                    // The device's own word of it, kept (ADR 0007 decision 6): that the person accepted it, or how it ended.
                    // A session's first word is that it began, for a follow and for progress alike; its changes are not kept.
                    let kept = match state {
                        common::link::FollowState::Started => crate::kept::accepted(&tower.db, &session).await,
                        common::link::FollowState::Ended => crate::kept::ended(&tower.db, &session, text.as_deref().unwrap_or("")).await,
                        common::link::FollowState::Changed => Ok(()),
                    };
                    if let Err(e) = kept {
                        tracing::error!(session, error = %e, "keeping what a device said of a session");
                    }
                    tower.devices.say(&session, state, seq, text);
                    // Said to whoever waits on it: an agent's `follow` call, and the Hub's own view of the device.
                    tower.committed.send_replace(());
                }
                Up::Carry { id: session, address, key } => {
                    // Kept with the session, so a Tower that restarts still delivers (ADR 0007 decision 6); only for a session of this device's.
                    let carry = crate::kept::Carry { address, key };
                    if let Err(e) = crate::kept::carried(&tower.db, id, &session, &carry).await {
                        tracing::error!(session, error = %e, "keeping how to carry a session's steps");
                    }
                    tower.devices.carry(id, &session, &carry);
                }
                Up::Hello { .. } => bail!("{id} said hello twice"),
            },
            // An ask or step made after this link began goes out on this same stream: it is the only one the device reads frames from.
            () = tower.devices.asked(id) => {
                let Some(frame) = tower.devices.take(id) else { continue };
                frames.send(&frame).await?;
            }
        }
    }
}
