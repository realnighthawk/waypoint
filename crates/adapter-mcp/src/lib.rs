//! The MCP upstream adapter (`mcp`): a connection is an MCP server, reached with the connection's credentials. A server that asked to be
//! told who is calling gets a session per caller, closed after a while unused. A server that raises notices offers `events_pending` and
//! `events_ack`; they are this adapter's to use, and agents never see them.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::ensure;
use async_trait::async_trait;
use common::{
    contract::{EVENTS_ACK_TOOL, EVENTS_PENDING_TOOL, EngineEvent},
    upstream::{HeaderName, HeaderValue, Upstream, UpstreamError},
};
use pilot::{
    adapter::{Adapter, AdapterError, Session},
    connections::Target,
    oauth::{NotSignedIn, SignIn},
    services::Auth,
};
use rmcp::model::{CallToolResult, JsonObject, Tool};
use serde_json::json;
use tokio::{sync::Notify, task::JoinHandle};

pub struct McpAdapter {
    sign_in: Arc<SignIn>,
    /// How long a caller's session may sit unused before it is closed.
    caller_idle: Duration,
}

impl McpAdapter {
    pub fn new(sign_in: Arc<SignIn>, caller_idle: Duration) -> Self {
        Self { sign_in, caller_idle }
    }

    pub async fn session(&self, connection: &str, target: &Target) -> Result<Arc<McpSession>, AdapterError> {
        let server = Server { connection: connection.to_owned(), target: target.clone(), sign_in: self.sign_in.clone() };
        let main = server.open(None).await?;
        let session = Arc::new(McpSession {
            server,
            main,
            callers: Mutex::default(),
            changed: Arc::default(),
            raises_events: AtomicBool::new(false),
        });
        tokio::spawn(close_idle_callers(Arc::downgrade(&session), self.caller_idle));
        Ok(session)
    }
}

#[async_trait]
impl Adapter for McpAdapter {
    async fn open(&self, connection: &str, target: &Target) -> Result<Arc<dyn Session>, AdapterError> {
        Ok(self.session(connection, target).await?)
    }
}

/// How to reach a connection's server.
struct Server {
    connection: String,
    target: Target,
    sign_in: Arc<SignIn>,
}

fn failed(e: UpstreamError) -> AdapterError {
    AdapterError::Failed(e.into())
}

impl Server {
    /// Opens a session, signed in when the server uses OAuth.
    async fn open(&self, caller: Option<&str>) -> Result<Upstream, AdapterError> {
        let headers = self.headers(caller).map_err(failed)?;
        if !matches!(self.target.auth, Auth::Oauth { .. }) {
            return Upstream::connect(&self.target.url, headers).await.map_err(failed);
        }
        let auth = self.sign_in.authorized(&self.connection).await.map_err(|e| match e {
            NotSignedIn::NeedsSignIn => AdapterError::NeedsSignIn,
            NotSignedIn::Failed(e) => AdapterError::Failed(e),
        })?;
        Upstream::connect_authorized(&self.target.url, headers, auth).await.map_err(failed)
    }

    fn headers(&self, caller: Option<&str>) -> Result<HashMap<HeaderName, HeaderValue>, UpstreamError> {
        let bad = |e: String| UpstreamError::Connect { url: self.target.url.clone(), message: e };
        let mut headers: BTreeMap<String, String> = self.target.headers.clone();
        if let (Some(header), Some(caller)) = (&self.target.caller_header, caller) {
            headers.insert(header.clone(), caller.to_owned());
        }
        headers
            .into_iter()
            .map(|(k, v)| {
                Ok((HeaderName::try_from(k).map_err(|e| bad(e.to_string()))?, HeaderValue::try_from(v).map_err(|e| bad(e.to_string()))?))
            })
            .collect()
    }
}

pub struct McpSession {
    server: Server,
    main: Upstream,
    /// One session per caller, for a server told who is calling.
    callers: Mutex<HashMap<String, CallerSession>>,
    /// A tool-list change heard on a caller's session: many servers announce it only on the session whose call caused it.
    changed: Arc<Notify>,
    raises_events: AtomicBool,
}

struct CallerSession {
    session: Arc<Upstream>,
    last_used: Instant,
    /// Passes the session's tool-list changes on.
    relay: JoinHandle<()>,
}

impl Drop for CallerSession {
    fn drop(&mut self) {
        self.relay.abort();
    }
}

impl McpSession {
    /// How many callers have a session open.
    pub fn caller_sessions(&self) -> usize {
        self.callers.lock().unwrap().len()
    }

    async fn for_caller(&self, caller: &str) -> Result<Arc<Upstream>, AdapterError> {
        let cached = self.callers.lock().unwrap().get_mut(caller).map(|c| {
            c.last_used = Instant::now();
            c.session.clone()
        });
        if let Some(session) = cached {
            return Ok(session);
        }
        let session = Arc::new(self.server.open(Some(caller)).await?);
        let (watched, changed) = (session.clone(), self.changed.clone());
        let relay = tokio::spawn(async move {
            loop {
                watched.tools_changed().await;
                changed.notify_one();
            }
        });
        let opened = CallerSession { session: session.clone(), last_used: Instant::now(), relay };
        self.callers.lock().unwrap().insert(caller.to_owned(), opened);
        Ok(session)
    }
}

/// Closes callers' sessions that have sat unused for `idle`, checking a few times per window, for as long as the session is open.
async fn close_idle_callers(session: Weak<McpSession>, idle: Duration) {
    let mut every = tokio::time::interval((idle / 4).max(Duration::from_millis(50)));
    loop {
        every.tick().await;
        let Some(session) = session.upgrade() else { return };
        session.callers.lock().unwrap().retain(|_, c| c.last_used.elapsed() < idle);
    }
}

#[async_trait]
impl Session for McpSession {
    async fn tools(&self) -> Result<Vec<Tool>, AdapterError> {
        let mut tools = self.main.tools().await.map_err(failed)?;
        self.raises_events.store(tools.iter().any(|t| t.name == EVENTS_PENDING_TOOL), Ordering::Relaxed);
        tools.retain(|t| t.name != EVENTS_PENDING_TOOL && t.name != EVENTS_ACK_TOOL);
        Ok(tools)
    }

    async fn call(
        &self,
        tool: &str,
        arguments: Option<JsonObject>,
        caller: Option<&str>,
        _: Option<&str>,
    ) -> Result<CallToolResult, AdapterError> {
        let Some(caller) = caller.filter(|_| self.server.target.caller_header.is_some()) else {
            return self.main.call(tool, arguments).await.map_err(failed);
        };
        let result = self.for_caller(caller).await?.call(tool, arguments).await;
        if result.is_err() {
            // The session may be what failed; the next call opens a new one.
            self.callers.lock().unwrap().remove(caller);
        }
        result.map_err(failed)
    }

    async fn changed(&self) {
        tokio::select! {
            () = self.main.tools_changed() => {}
            () = self.changed.notified() => {}
        }
    }

    fn raises_events(&self) -> bool {
        self.raises_events.load(Ordering::Relaxed)
    }

    async fn events(&self) -> Result<Vec<EngineEvent>, AdapterError> {
        let read = async {
            let result = self.main.call(EVENTS_PENDING_TOOL, None).await?;
            ensure!(result.is_error != Some(true), "{EVENTS_PENDING_TOOL} failed");
            let items = result.structured_content.and_then(|body| body.get("items").cloned());
            anyhow::Ok(items.map(serde_json::from_value).transpose()?.unwrap_or_default())
        };
        Ok(read.await?)
    }

    async fn acknowledge(&self, event_ids: &[&str]) -> Result<(), AdapterError> {
        self.main.call(EVENTS_ACK_TOOL, json!({ "event_ids": event_ids }).as_object().cloned()).await.map_err(failed)?;
        Ok(())
    }
}
