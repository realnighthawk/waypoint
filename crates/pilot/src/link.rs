//! Pilot's end of the link to Tower (`common::link`). Pilot dials Tower, serves every request Tower sends over the link with its own
//! router, and on the control stream says who it is and what it serves, says when something agents see changed, and hands over the
//! outbox a batch at a time, forgetting a batch only once Tower has committed it. Reconnects with backoff.

use std::{sync::Arc, time::Duration};

use anyhow::{Context, bail};
use axum::{Router, http::StatusCode};
use common::link::{self, Declaration, Down, Frames, HELLO_TIMEOUT, NotTaken, Up};
use common::tls::NotTheTower;
use futures_util::StreamExt;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use tokio::task::JoinHandle;
use tokio_yamux::StreamHandle;

use crate::{api::AppState, events, login::Login, oauth::NotSignedIn, sessions, tools};

const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(60);
/// How long to look for Tower's reason once the link has closed.
const LAST_WORDS: Duration = Duration::from_millis(200);
/// How many notices go in one batch.
const BATCH: i64 = 100;
/// How often the outbox is looked at when nothing says it has grown.
const OUTBOX_POLL: Duration = Duration::from_secs(30);

/// What tells the link there is something to say.
#[derive(Default)]
pub struct Signals {
    /// What the device serves, or what agents see, may have changed.
    pub catalog: tokio::sync::Notify,
    /// The outbox has grown.
    pub outbox: tokio::sync::Notify,
    /// Dial Tower now rather than at the next retry: the network is back, say.
    pub dial: tokio::sync::Notify,
    /// How the link to Tower stands, for an app to show.
    pub linked: tokio::sync::watch::Sender<Linked>,
    /// The person is signing this device out: the link says so to Tower (`Up::SignedOut`), then `left`. A count, so that a link that
    /// begins after it never says it: a sign-out while unlinked must not be said after the person signs in again.
    pub leaving: tokio::sync::watch::Sender<u64>,
    /// Tower has taken it (`Down::SignedOut`).
    pub left: tokio::sync::Notify,
}

/// Forgets which Tower this device knows, on the person's word: it takes the next that answers. For a Tower that was made anew.
pub async fn trust_anew(state: &AppState) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM towers").execute(&state.db).await?;
    state.signals.dial.notify_waiters();
    Ok(())
}

/// A device's id to Tower, from the name a person gave it (ADR 0008): "Ana’s MacBook Air" is `anas-macbook-air`, "José's NAS" is
/// `joses-nas`. The same on every device; none if nothing of the name can be used.
pub fn device_id(name: &str) -> Option<String> {
    use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
    // Without accents, as a person would spell it in plain letters; an apostrophe joins its word.
    let plain: String = name.nfkd().filter(|c| !is_combining_mark(*c) && *c != '\'' && *c != '\u{2019}').collect::<String>().to_lowercase();
    let words: Vec<&str> = plain.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let joined: String = words.join("-").chars().take(40).collect();
    let joined = joined.trim_matches('-').to_owned();
    common::contract::check_connection_name(&joined).is_ok().then_some(joined)
}

/// Who this is to Tower.
pub struct Device {
    pub id: String,
    pub kind: Option<String>,
    /// How its person signs in to Tower, for a device that can show them a browser. One without is known by its network.
    pub login: Option<Arc<Login>>,
    /// What wakes it when posted to, for a device that sleeps between links.
    pub wake: Option<String>,
}

/// Tower knows its devices by their person's sign-in, and this one has none.
#[derive(Debug, thiserror::Error)]
#[error("sign in to link this device")]
pub struct SignedOut;

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Linked {
    #[default]
    Connecting,
    Yes,
    /// Why not. It is tried again by itself.
    No(String),
    /// Another Tower answered than the one this device knows. The person may say to trust it (`trust`).
    NotTheTower,
    /// The person must sign in first (`login`).
    SignedOut,
    /// Not signed in, and waiting to be claimed in the Hub by this code, then signed in from there (ADR 0009). It may still sign in here.
    Waiting(String),
}

/// Holds the link to Tower at `tower` (its base URL), dialed with `client`, as `device`, serving Tower's requests with `router`, until aborted.
pub fn spawn(state: AppState, router: Router, client: reqwest::Client, device: Device, tower: String) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut retry = RETRY_MIN;
        // What sessions say, for as long as this device runs: a session outlives its link (ADR 0007 decision 3), so what it says while
        // the link is down, its end included, waits and goes out on the next.
        let (say, saying) = (state.sessions.say(), state.sessions.saying());
        let mut unsent = None;
        loop {
            let ended =
                session(&state, &router, &client, &device, &tower, &mut retry, Said { say: &say, saying: &saying, unsent: &mut unsent })
                    .await;
            let ended = ended.unwrap_err();
            // Not signed in: it waits to be claimed in the Hub, and links once signed in, from there or here (ADR 0009).
            if ended.is::<SignedOut>()
                && let Some(login) = &device.login
            {
                match wait(&state, &client, &device, &tower, login).await {
                    Ok(()) => {
                        retry = RETRY_MIN;
                        continue;
                    }
                    Err(e) => tracing::info!(error = %format!("{e:#}"), "waiting to be claimed ended"),
                }
            }
            let why = format!("{ended:#}");
            tracing::warn!(error = why, retry_in = ?retry, "link to Tower down");
            state.signals.linked.send_replace(if ended.is::<NotTheTower>() {
                Linked::NotTheTower
            } else if ended.is::<SignedOut>() {
                Linked::SignedOut
            } else {
                Linked::No(why)
            });
            tokio::select! {
                () = tokio::time::sleep(retry) => {}
                () = state.signals.dial.notified() => retry = RETRY_MIN,
            }
            retry = (retry * 2).min(RETRY_MAX);
        }
    })
}

/// What this device's sessions say, kept across links: where they say it, what waits to go out, and one a link dropped while sending it.
struct Said<'a> {
    say: &'a crate::sessions::Say,
    saying: &'a std::sync::Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Up>>>,
    unsent: &'a mut Option<Up>,
}

/// One link, from dialing until it fails. Returns only with why it ended.
async fn session(
    state: &AppState,
    router: &Router,
    client: &reqwest::Client,
    device: &Device,
    tower: &str,
    retry: &mut Duration,
    said: Said<'_>,
) -> anyhow::Result<()> {
    let known: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT fingerprint FROM towers WHERE url = $1").bind(tower).fetch_optional(&state.db).await?;
    let known = known.map(|k| k.try_into().map_err(|_| anyhow::anyhow!("the known Tower's fingerprint is damaged"))).transpose()?;
    let (token, key) = match &device.login {
        Some(login) => match login.token().await {
            Ok(token) => (token, login.key().await?),
            Err(NotSignedIn::NeedsSignIn) => return Err(SignedOut.into()),
            Err(NotSignedIn::Failed(e)) => return Err(e.context("renewing your sign-in")),
        },
        None => (None, None),
    };
    let dialed =
        tokio::time::timeout(HELLO_TIMEOUT, link::dial(client, tower, token.as_deref(), known)).await.context("Tower did not answer")?;
    let (mut link, found) = dialed.map_err(|e| match (e.downcast_ref::<NotTaken>().map(|n| n.status), &token) {
        (Some(StatusCode::UNAUTHORIZED), None) => SignedOut.into(),
        (Some(StatusCode::UNAUTHORIZED), Some(_)) => e.context("Tower did not accept your sign-in"),
        (Some(StatusCode::NOT_FOUND), Some(_)) => e.context("there is no Tower for your account yet; a new account's takes a few minutes"),
        _ => e,
    })?;
    let mut control = link.control();
    // Driving the link carries every stream; the streams Tower opens are its requests.
    let serve = async {
        while let Some(stream) = link.next().await {
            tokio::spawn(serve_request(stream?, router.clone()));
        }
        bail!("Tower closed the link")
    };
    let talk = async {
        let mut frames = Frames::new(control.open_stream().await?);
        frames.send(&Up::Hello { device: device.id.clone(), kind: device.kind.clone(), key, wake: device.wake.clone() }).await?;
        match tokio::time::timeout(HELLO_TIMEOUT, frames.next()).await.context("Tower did not answer hello")?? {
            Down::Welcome => {}
            Down::Refused { removed: true, .. } => {
                if let Some(login) = &device.login {
                    login.removed().await?;
                }
                return Err(SignedOut.into());
            }
            Down::Refused { reason, .. } => bail!("Tower refused the link: {reason}"),
            other => bail!("Tower answered {other:?} to hello"),
        }
        *retry = RETRY_MIN;
        // The first Tower to welcome this device at the address is the one it takes from then on.
        sqlx::query("INSERT INTO towers (url, fingerprint) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(tower)
            .bind(found.as_slice())
            .execute(&state.db)
            .await?;
        tracing::info!(device = device.id, "linked to Tower");
        state.signals.linked.send_replace(Linked::Yes);
        talk(state, &mut frames, device.wake.is_some(), said).await
    };
    tokio::pin!(talk);
    let ended = tokio::select! {
        ended = &mut talk => ended,
        // Tower says why it refuses, then closes; the reason may still be waiting to be read.
        ended = serve => match tokio::time::timeout(LAST_WORDS, talk).await {
            Ok(said) => said,
            Err(_) => ended,
        },
    };
    // Its sessions go on: they end when they are done, stopped or out of time, not with a link (ADR 0007 decision 3).
    ended
}

/// Waits to be claimed in the Hub and signed in from there (ADR 0009): dials `WAIT_PATH`, shows the code it is given, and once claimed, serves
/// only its sign-in API over that link. Returns when it has been signed in, here or from the Hub, so that it links; an error when it can't
/// wait, as at a Tower with no waiting room. A code not claimed in time is let go of, and it waits anew with another.
async fn wait(
    state: &AppState,
    client: &reqwest::Client,
    device: &Device,
    tower: &str,
    login: &Arc<crate::login::Login>,
) -> anyhow::Result<()> {
    let signing_in = crate::login::routes(login.clone(), state.signals.clone());
    loop {
        let known: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT fingerprint FROM towers WHERE url = $1").bind(tower).fetch_optional(&state.db).await?;
        let known = known.map(|k| k.try_into().map_err(|_| anyhow::anyhow!("the known Tower's fingerprint is damaged"))).transpose()?;
        let url = format!("{}{}", tower.trim_end_matches('/'), common::link::WAIT_PATH);
        let (headers, io) =
            tokio::time::timeout(HELLO_TIMEOUT, link::upgrade(client, &url, None)).await.context("Tower did not answer")??;
        let code =
            headers.get(common::link::CODE_HEADER).and_then(|v| v.to_str().ok()).context("Tower gave no code to wait by")?.to_owned();
        tracing::info!(code, "waiting to be added in the Hub with this code");
        state.signals.linked.send_replace(Linked::Waiting(code));
        // Claimed, Tower answers its TLS; signed in here meanwhile, it stops waiting.
        let secured = tokio::select! {
            secured = link::secure(io, known) => secured,
            () = state.signals.dial.notified() => return Ok(()),
        };
        let (mut link, _) = match secured {
            Ok(secured) => secured,
            // Another Tower answers than the one it knows: not to be waited at.
            Err(e) if e.is::<NotTheTower>() => return Err(e),
            // Not claimed in time: another code.
            Err(_) => {
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        let mut control = link.control();
        let serve = async {
            while let Some(stream) = link.next().await {
                tokio::spawn(serve_request(stream?, signing_in.clone()));
            }
            anyhow::Ok(())
        };
        let hello = async {
            let mut frames = Frames::new(control.open_stream().await?);
            frames.send(&Up::Hello { device: device.id.clone(), kind: device.kind.clone(), key: None, wake: None }).await?;
            match tokio::time::timeout(HELLO_TIMEOUT, frames.next()).await.context("Tower did not answer hello")?? {
                Down::Welcome => {}
                other => bail!("Tower answered {other:?} to a waiting device's hello"),
            }
            tracing::info!(device = device.id, "claimed in the Hub; waiting to be signed in");
            // Held while it waits to be signed in: the Hub's calls come as streams, and the frames say no more.
            std::future::pending::<anyhow::Result<()>>().await
        };
        tokio::pin!(serve);
        tokio::select! {
            ended = &mut serve => { ended?; }
            ended = hello => { ended?; }
            // Signed in, by the Hub through this link or here: it links as any device does, once the answer to that sign-in is out.
            () = state.signals.dial.notified() => {
                let _ = tokio::time::timeout(Duration::from_secs(1), serve).await;
                return Ok(());
            }
        }
    }
}

async fn serve_request(stream: StreamHandle, router: Router) {
    let served = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), TowerToHyperService::new(router)).await;
    if let Err(e) = served {
        tracing::debug!(error = %e, "a request from Tower ended early");
    }
}

async fn declaration(state: &AppState) -> sqlx::Result<Declaration> {
    let db = &state.db;
    Ok(Declaration {
        stopped: state.activity.stopped(),
        connections: sqlx::query_scalar("SELECT name FROM connections ORDER BY name").fetch_all(db).await?,
        services: sqlx::query_scalar("SELECT name FROM services ORDER BY name").fetch_all(db).await?,
        apps: sqlx::query_scalar("SELECT name FROM services WHERE app_url IS NOT NULL ORDER BY name").fetch_all(db).await?,
    })
}

/// The control stream after the welcome: declarations, changes, the outbox, and what is followed (ADR 0006).
async fn talk(state: &AppState, frames: &mut Frames, sleeps: bool, Said { say, saying, unsent }: Said<'_>) -> anyhow::Result<()> {
    // Sessions say their words through `say`, so they go out on the same stream the link reads frames from. One that a link dropped while
    // it was being sent goes first, so nothing a session said is lost or out of order.
    if let Some(up) = unsent.take()
        && let Err(e) = frames.send(&up).await
    {
        *unsent = Some(up);
        return Err(e);
    }
    // And how each session that ended lately ended, and how to carry each that runs, again: a link that dropped may have lost either after
    // it was sent (ADR 0007 decisions 2 and 3).
    for again in state.sessions.again() {
        frames.send(&again).await?;
    }
    let mut declared = declaration(state).await?;
    frames.send(&Up::Declare(declared.clone())).await?;
    if sleeps {
        frames.send(&Up::Offered(tools::offers(state).await?)).await?;
    }
    // One batch at a time; a batch unconfirmed when the link drops goes again on the next, and Tower ignores repeats.
    let mut in_flight: Option<(u64, Vec<String>)> = None;
    let mut batches = 0;
    // Only a sign-out asked for while this link runs is said on it.
    let mut leaving = state.signals.leaving.subscribe();
    // The person's Stop, and their resume, are declared as they happen: the Hub shows the device as stopped.
    let mut activity = state.activity.subscribe();
    loop {
        if in_flight.is_none() {
            let events = events::oldest(&state.db, BATCH).await?;
            if !events.is_empty() {
                batches += 1;
                in_flight = Some((batches, events.iter().map(|e| e.event.event_id.clone()).collect()));
                frames.send(&Up::Events { batch: batches, events }).await?;
            }
        }
        tokio::select! {
            Ok(()) = leaving.changed() => frames.send(&Up::SignedOut).await?,
            Ok(()) = activity.changed() => {
                // Calls starting and ending change it too; only the stop is declared.
                if activity.borrow_and_update().stopped != declared.stopped {
                    let now = declaration(state).await?;
                    frames.send(&Up::Declare(now.clone())).await?;
                    declared = now;
                }
            }
            () = state.signals.catalog.notified() => {
                let now = declaration(state).await?;
                if now != declared {
                    frames.send(&Up::Declare(now.clone())).await?;
                    declared = now;
                }
                if sleeps {
                    frames.send(&Up::Offered(tools::offers(state).await?)).await?;
                }
                frames.send(&Up::Changed).await?;
            }
            () = state.signals.outbox.notified(), if in_flight.is_none() => {}
            () = tokio::time::sleep(OUTBOX_POLL), if in_flight.is_none() => {}
            // Locked only while taking one: cancel-safe, so another branch firing first loses nothing.
            Some(up) = async { saying.lock().await.recv().await } => {
                if let Err(e) = frames.send(&up).await {
                    *unsent = Some(up);
                    return Err(e);
                }
            }
            down = frames.next::<Down>() => match down? {
                Down::Committed { batch } if in_flight.as_ref().is_some_and(|(b, _)| *b == batch) => {
                    let (_, ids) = in_flight.take().expect("checked");
                    events::delivered(&state.db, &ids).await?;
                }
                Down::Follow { id, request } => {
                    // One at a time: it waits beside the link for the person to accept, then says what it follows as it changes.
                    let (state, say) = (state.clone(), say.clone());
                    tokio::spawn(async move { sessions::ask(state, id, request, say).await });
                }
                Down::Progress { id, seconds, agent } => {
                    // One at a time: it waits beside the link for the person to accept, then shows the agent's steps as they arrive.
                    let (state, say) = (state.clone(), say.clone());
                    tokio::spawn(async move { sessions::progress(state, id, seconds, agent, say).await });
                }
                // Tower took it: only now may the sign-in be forgotten and the link let go of, or what was said may never arrive.
                Down::SignedOut => state.signals.left.notify_waiters(),
                Down::Words { id, text } => {
                    // A step of a progress session: shown if that session is showing now, dropped otherwise.
                    sessions::word(state, &id, text).await;
                }
                Down::Refused { reason, .. } => bail!("Tower dropped the link: {reason}"),
                other => bail!("Tower sent {other:?} out of turn"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::device_id;

    #[test]
    fn a_name_makes_one_id_on_every_device() {
        let cases = [
            ("Ana’s MacBook Air", Some("anas-macbook-air")),
            ("José's  Mac (2)", Some("joses-mac-2")),
            ("Café NAS", Some("cafe-nas")),
            ("raspberrypi\n", Some("raspberrypi")),
            ("Ana\u{2019}s Box.local", Some("anas-box-local")),
            ("ＭＡＣ", Some("mac")),
            ("工作", None),
            ("", None),
            ("--", None),
        ];
        for (name, id) in cases {
            assert_eq!(device_id(name).as_deref(), id, "{name:?}");
        }
        assert_eq!(device_id(&"a-".repeat(40)), Some(format!("{}a", "a-".repeat(19))), "at most 40");
    }
}
