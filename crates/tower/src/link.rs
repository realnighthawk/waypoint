//! Tower's end of the link (`common::link`): accepts a device's upgrade, admits it on the control stream, keeps its declarations while
//! the link is open, confirms each batch of notices once committed, and lets Tower send the device requests over the link.

use std::{
    net::SocketAddr,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, bail};
use axum::{
    extract::{ConnectInfo, Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use common::{
    contract::check_connection_name,
    link::{self, Down, Frames, HELLO_TIMEOUT, OLD_PROTOCOL, PROTOCOL, Up},
    tls::AcceptedStream,
};
use futures_util::StreamExt;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_yamux::Session;

use crate::{Tower, events, records};

pub async fn accept(State(tower): State<Tower>, request: Request) -> Response {
    let asked = request.headers().get(header::UPGRADE).map(|v| v.as_bytes().to_ascii_lowercase()).unwrap_or_default();
    let Some(protocol) = [PROTOCOL, OLD_PROTOCOL].into_iter().find(|p| p.as_bytes() == asked) else {
        return (StatusCode::BAD_REQUEST, format!("a device link needs `Upgrade: {PROTOCOL}`")).into_response();
    };
    let from = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let upgrade = hyper::upgrade::on(request);
    tokio::spawn(async move {
        let ended = match upgrade.await {
            Ok(io) if protocol == OLD_PROTOCOL => serve(&tower, from, link::accepted(TokioIo::new(io))).await,
            Ok(io) => match secured(&tower, TokioIo::new(io)).await {
                Ok(stream) => serve(&tower, from, link::accepted(stream)).await,
                Err(e) => Err(e.context("proving to a device that this is Tower")),
            },
            Err(e) => Err(e.into()),
        };
        tracing::warn!(error = %format!("{:#}", ended.unwrap_err()), "device link ended");
    });
    ([(header::CONNECTION, "upgrade"), (header::UPGRADE, protocol)], StatusCode::SWITCHING_PROTOCOLS).into_response()
}

/// The connection inside TLS, with Tower's key.
async fn secured<T: AsyncRead + AsyncWrite + Unpin>(tower: &Tower, io: T) -> anyhow::Result<AcceptedStream<T>> {
    Ok(tokio::time::timeout(HELLO_TIMEOUT, tower.key.acceptor()?.accept(io)).await??)
}

/// One device's link, until it ends. Returns only with why.
async fn serve<T: AsyncRead + AsyncWrite + Unpin>(tower: &Tower, from: Option<SocketAddr>, mut session: Session<T>) -> anyhow::Result<()> {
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
        let (device, kind) = match tokio::time::timeout(HELLO_TIMEOUT, frames.next()).await.context("no hello")?? {
            Up::Hello { device, kind } => (device, kind.filter(|k| check_connection_name(k).is_ok())),
            other => bail!("the first frame was {other:?}, not hello"),
        };
        let admitted = match check_connection_name(&device) {
            Ok(()) => bind(tower, &device, from).await.and_then(|()| tower.devices.attach(&device, link, control)),
            Err(e) => Err(e.to_string()),
        };
        if let Err(reason) = admitted {
            frames.send(&Down::Refused { reason: reason.clone() }).await?;
            bail!("refused {device:?}: {reason}");
        }
        tracing::info!(device, "device linked");
        let _attached = Attached { tower, device: &device, link };
        records::seen(&tower.db, &device, kind.as_deref()).await.context("recording the device")?;
        follow(tower, &device, &mut frames).await
    };
    tokio::select! {
        ended = drive => ended,
        ended = talk => ended,
    }
}

/// Holds the device id to its node, if Tower can tell nodes apart. The reason is told to the peer; what went wrong here is only logged.
async fn bind(tower: &Tower, device: &str, from: Option<SocketAddr>) -> Result<(), String> {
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
            ))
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
            if let Err(e) = records::seen(&db, &id, None).await {
                tracing::error!(device = id, error = %e, "recording the device unlinked");
            }
        });
    }
}

async fn follow(tower: &Tower, id: &str, frames: &mut Frames) -> anyhow::Result<()> {
    frames.send(&Down::Welcome).await?;
    loop {
        match frames.next::<Up>().await? {
            Up::Declare(declared) => tower.devices.declare(id, declared),
            Up::Changed => tower.devices.notify(),
            Up::Events { batch, events } => {
                events::commit(&tower.db, id, &events).await?;
                tower.committed.send_replace(());
                frames.send(&Down::Committed { batch }).await?;
            }
            Up::Hello { .. } => bail!("{id} said hello twice"),
        }
    }
}
