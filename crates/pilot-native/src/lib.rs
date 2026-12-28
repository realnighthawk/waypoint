//! Pilot inside a native app (ADR 0004). The app says where Tower is and offers its own capabilities (a calendar, say), implemented in
//! its own language; this runs the core with them and holds the link. It listens on no port: only Tower, over the link, reaches it, so
//! no other program on the device gets at a capability the person allowed this app alone.

mod capability;
mod interface;
mod person;
mod records;
mod wake;

use std::{path::PathBuf, sync::Arc, time::Duration};

use adapter_mcp::McpAdapter;
use anyhow::Context;
use axum::{Router, body::Body, http::Request};
use common::contract::check_connection_name;
use pilot::{
    api::{AppState, Options, router},
    calls, link,
    login::Login,
    oauth::SignIn,
    secrets::Sealer,
    services, store,
};
use serde_json::json;
use tokio::runtime::Runtime;
use tower::ServiceExt;

pub use capability::{Caller, Capability, CapabilityError, Changes, ContentBlock};
use capability::{Capabilities, SCHEME};
pub use interface::{
    AppControls, Endpoint, EndpointKind, Hardware, Heard, InterfaceAdapter, InterfaceApp, RecordingFormat, Saying, Showing,
};
use person::Told;
pub use person::{InUse, LinkState, Observer, SessionMode, SessionSign, SessionSigns};
pub use records::{CallOutcome, CallRecord, ConnectionRecord, ToolRecord, UsageRecord, agent_name, device_id};
pub use wake::Woken;

uniffi::setup_scaffolding!();

const CALLER_SESSION_IDLE: Duration = Duration::from_secs(15 * 60);
const EVENTS_POLL: Duration = Duration::from_secs(5);
const CALL_LOG_DAYS: u32 = 30;
/// How often, and how far apart, a sign's address is asked for again.
const CARRY_TRIES: u32 = 2;
const CARRY_AGAIN: Duration = Duration::from_secs(2);
/// How long starting waits for the capabilities to open.
const OPENING: Duration = Duration::from_secs(2);

#[derive(uniffi::Record)]
pub struct Settings {
    /// A folder of the app's own, for Pilot's database and icons.
    pub data_dir: String,
    /// 32 bytes, base64, that seal stored credentials: the app keeps it in the system's keychain.
    pub secret_key: String,
    /// This device's name to Tower: `[a-z0-9-]`, unique among the person's devices.
    pub device_id: String,
    /// What it is, for the Hub to show: `mac`.
    pub kind: String,
    /// Tower's address, `http://<host>:<port>`, or that of what is in front of it.
    pub tower_url: String,
    /// Where the browser returns the person to after signing in to Tower: an address in a scheme of the app's own.
    pub sign_in_redirect: String,
    /// For a phone, which sleeps between links: the address that wakes it when posted to, from whoever sends its notifications. Tower keeps
    /// its tools listed and calls it there.
    pub wake_url: Option<String>,
    /// Whether the person had stopped it when the app last ran.
    pub stopped: bool,
}

/// A capability the app offers, as a connection of this device.
#[derive(uniffi::Record)]
pub struct Offer {
    /// The connection's name, the prefix of its tools: `calendar`.
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub capability: Arc<dyn Capability>,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum StartError {
    #[error("{reason}")]
    Failed { reason: String },
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum RequestError {
    #[error("{reason}")]
    Failed { reason: String },
}

/// A running Pilot. It stops when dropped.
#[derive(uniffi::Object)]
pub struct Pilot {
    state: AppState,
    login: Arc<Login>,
    /// Every request goes in here: Tower's over the link, and this app's own.
    pub app: Router,
    // Last, so it outlives what runs on it; dropped in the background, since the app may drop Pilot from an async context.
    runtime: Option<Runtime>,
}

#[uniffi::export]
impl Pilot {
    #[uniffi::constructor]
    /// Starts this device's Pilot with the app's capabilities, its hardware as the interface if it has any (ADR 0015), and the app's observer.
    pub fn start(
        settings: Settings,
        offers: Vec<Offer>,
        interface: Option<Arc<dyn InterfaceAdapter>>,
        observer: Arc<dyn Observer>,
    ) -> Result<Arc<Self>, StartError> {
        let started = || {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
            let (state, login, app) = runtime.block_on(start(settings, offers, interface, observer))?;
            anyhow::Ok(Arc::new(Self { state, login, app, runtime: Some(runtime) }))
        };
        started().map_err(|e| StartError::Failed { reason: format!("{e:#}") })
    }

    /// Dials Tower now if it is not linked, without waiting for the next retry: the network changed, or the device woke.
    pub fn dial(&self) {
        self.state.signals.dial.notify_waiters();
    }

    /// Ends every call that is running and refuses new ones, until told otherwise.
    pub fn set_stopped(&self, stopped: bool) {
        self.state.activity.set_stopped(stopped);
    }

    /// Opens a capability again: its permission was just granted or taken away, say.
    pub fn reopen(&self, name: String) {
        let links = self.state.links.clone();
        self.runtime.as_ref().expect("until dropped").spawn(async move {
            if let Err(e) = links.start(&name).await {
                tracing::error!(connection = name, error = %format!("{e:#}"), "opening a capability again");
            }
        });
    }
}

#[uniffi::export]
impl Pilot {
    /// The address that wakes this phone, for `Settings::wake_url`. `phone` is how to notify it, as JSON that whoever sends the app's
    /// notifications reads: its push token, say.
    pub async fn wake_address(&self, phone: String) -> Result<String, RequestError> {
        let (login, http) = (self.login.clone(), self.state.http.clone());
        self.run(async move { login.wake_address(&http, phone).await }).await
    }

    /// The address that updates a Live Activity of this phone's, by its push token (JSON, as for `wake_address`): given to Pilot with the
    /// activity's key (`POST /api/sessions/carry`), so Tower posts the session's sealed steps there while the phone sleeps.
    pub async fn activity_address(&self, activity: String) -> Result<String, RequestError> {
        let (login, http) = (self.login.clone(), self.state.http.clone());
        self.run(async move { login.activity_address(&http, activity).await }).await
    }
}

#[uniffi::export]
impl Pilot {
    /// The person accepts the ask with this id, so its session runs.
    pub async fn accept(&self, id: String) {
        let sessions = self.state.sessions.clone();
        let _ = self
            .run(async move {
                sessions.accept(Some(&id)).await;
                anyhow::Ok(())
            })
            .await;
    }

    /// The person ends the session with this id, or declines the ask: that one alone. Whether or not this process runs it, Tower is told.
    pub async fn stop(&self, id: String) {
        let sessions = self.state.sessions.clone();
        let _ = self
            .run(async move {
                sessions.stop_one(&id).await;
                anyhow::Ok(())
            })
            .await;
    }

    /// Says where a session's sign is, so Tower posts its sealed steps there while this device sleeps (ADR 0007): `activity` is the sign's
    /// push token as for `activity_address`, `key` the one it opens them with. The front may be a moment away, as after a change of network:
    /// tried a few times.
    pub async fn carry(&self, session: String, activity: String, key: String) -> Result<(), RequestError> {
        let (login, http, sessions) = (self.login.clone(), self.state.http.clone(), self.state.sessions.clone());
        self.run(async move {
            Sealer::from_base64(&key).context("the key must be 32 bytes, base64")?;
            let mut tried = 0;
            let address = loop {
                match login.activity_address(&http, activity.clone()).await {
                    Ok(address) => break address,
                    Err(e) if tried >= CARRY_TRIES => return Err(e),
                    Err(_) => {}
                }
                tried += 1;
                tokio::time::sleep(CARRY_AGAIN).await;
            };
            sessions.carry(session, address, key);
            Ok(())
        })
        .await
    }
}

impl Pilot {
    /// Asks this Pilot's own API, as the Hub does through Tower. Not for the app, which is told in its own types (ADR 0013): for tests.
    pub async fn request(&self, method: String, path: String, body: Option<String>) -> Result<String, RequestError> {
        let app = self.app.clone();
        self.run(async move { send(&app, &method, &path, body.unwrap_or_default()).await }).await
    }

    /// On Pilot's runtime: the app awaits from its own.
    async fn run<T: Send + 'static>(&self, work: impl Future<Output = anyhow::Result<T>> + Send + 'static) -> Result<T, RequestError> {
        let done = self.runtime.as_ref().expect("until dropped").spawn(work).await;
        done.map_err(anyhow::Error::from).and_then(|answer| answer).map_err(|e| RequestError::Failed { reason: format!("{e:#}") })
    }
}

impl Drop for Pilot {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

async fn start(
    settings: Settings,
    offers: Vec<Offer>,
    interface: Option<Arc<dyn InterfaceAdapter>>,
    observer: Arc<dyn Observer>,
) -> anyhow::Result<(AppState, Arc<Login>, Router)> {
    check_connection_name(&settings.device_id).context("the device's name")?;
    let dir = PathBuf::from(settings.data_dir);
    let icons = dir.join("icons");
    std::fs::create_dir_all(&icons).with_context(|| format!("creating {}", icons.display()))?;
    let sealer = Sealer::from_base64(&settings.secret_key)?;
    let db = store::open(&dir.join("pilot.db")).await.context("opening Pilot's database")?;
    // shortcut: no base URL, so a service that signs in with OAuth cannot be connected on this device yet.
    let sign_in = Arc::new(SignIn::new(db.clone(), sealer.clone(), None));
    let adapter = Capabilities {
        offered: offers.iter().map(|o| (o.name.clone(), o.capability.clone())).collect(),
        interface: interface.clone().map(|i| Arc::new(interface::Driven(i)) as Arc<dyn pilot::interface::Interface>),
        servers: McpAdapter::new(sign_in.clone(), CALLER_SESSION_IDLE),
    };
    let icons = Arc::new(object_store::local::LocalFileSystem::new_with_prefix(icons)?);
    let options = Options { adapter: Arc::new(adapter), events_poll: EVENTS_POLL, icons };
    let login = Arc::new(Login::new(db.clone(), sealer.clone(), sign_in.clone(), &settings.tower_url, settings.sign_in_redirect));
    let state = AppState::new(db, sealer, sign_in, options);
    state.activity.set_stopped(settings.stopped);
    let app = router(state.clone()).merge(pilot::login::routes(login.clone(), state.signals.clone()));

    // The app's capabilities, and the interface, whose words are the core's.
    let mut connections: Vec<(String, String, String)> =
        offers.iter().map(|o| (o.name.clone(), o.display_name.clone(), o.description.clone())).collect();
    if interface.is_some() {
        let interface = pilot::interface::CONNECTION.to_owned();
        connections.push((interface, pilot::interface::TITLE.to_owned(), pilot::interface::description(&settings.device_id)));
    }
    for (name, display_name, description) in &connections {
        // Connected when first offered. After that the person may have disconnected it in the Hub, and it stays so.
        let new = services::get(&state.db, name).await?.is_none();
        let service = json!({ "display_name": display_name, "description": description, "url": format!("{SCHEME}{name}"),
                              "auth": { "kind": "none" }, "tags": ["device"] });
        send(&app, "PUT", &format!("/api/services/{name}"), service.to_string()).await?;
        if new {
            send(&app, "POST", "/api/connections", json!({ "name": name }).to_string()).await?;
        }
    }
    state.links.start_all().await?;
    // A call may be why this runs, and come the moment Tower hears of the device: be ready for it, or give up waiting on what is slow.
    let opening = async {
        while sqlx::query_scalar::<_, i64>("SELECT count(*) FROM connections WHERE enabled AND status = 'connecting'")
            .fetch_one(&state.db)
            .await?
            > 0
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        anyhow::Ok(())
    };
    if let Ok(read) = tokio::time::timeout(OPENING, opening).await {
        read?;
    }

    // The person's side: the core tells the app of each change, and the app only shows it (ADR 0013).
    pilot::person::tell(&state, Arc::new(Told(observer)));
    let device = link::Device { id: settings.device_id, kind: Some(settings.kind), login: Some(login.clone()), wake: settings.wake_url };
    link::spawn(state.clone(), app.clone(), reqwest::Client::builder().http1_only().build()?, device, settings.tower_url);
    calls::prune_daily(state.db.clone(), CALL_LOG_DAYS);
    Ok((state, login, app))
}

async fn send(app: &Router, method: &str, path: &str, body: String) -> anyhow::Result<String> {
    let request = Request::builder().method(method).uri(path).header("content-type", "application/json");
    let answer = app.clone().oneshot(request.body(Body::from(body))?).await?;
    let status = answer.status();
    let body = axum::body::to_bytes(answer.into_body(), 16 * 1024 * 1024).await?;
    let body = String::from_utf8(body.to_vec())?;
    if !status.is_success() {
        let said = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|b| b["error"].as_str().map(str::to_owned));
        anyhow::bail!(said.unwrap_or_else(|| format!("{method} {path}: {status}")));
    }
    Ok(body)
}
