//! One live link per connection (scope row 3). A link opens the connection through its adapter, reads its tools, and reads them again
//! whenever the adapter says they changed, with a slow poll as well, which is also how a dead session is found. When the service cannot be
//! reached the connection says so and the link retries with backoff. Calls go through the link's session.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

use rmcp::model::{CallToolResult, JsonObject};
use tokio::task::JoinHandle;

use crate::{
    adapter::{Adapter, AdapterError, Session},
    connections::{self, Status, Target},
    events,
    link::Signals,
    secrets::Sealer,
    store::Db,
    tools,
};

/// How often a link re-reads its tools when its service announces nothing.
const POLL: Duration = Duration::from_secs(300);
const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(300);

#[derive(Debug, thiserror::Error)]
pub enum CallError {
    #[error("{0:?} is not connected")]
    NotConnected(String),
    /// Its link is not open: why, as far as the connection says (still opening, or what its service or capability last said).
    #[error("{0:?} is not reachable now{1}")]
    Unavailable(String, String),
    #[error("{0}")]
    Adapter(#[from] AdapterError),
}

pub struct Links {
    db: Db,
    sealer: Sealer,
    signals: Arc<Signals>,
    adapter: Arc<dyn Adapter>,
    /// How often a connection that raises notices is asked for them.
    events_poll: Duration,
    links: Mutex<HashMap<String, Link>>,
}

struct Link {
    task: JoinHandle<()>,
    shared: Arc<Shared>,
}

/// What a link's task and its callers share.
struct Shared {
    name: String,
    target: Target,
    adapter: Arc<dyn Adapter>,
    signals: Arc<Signals>,
    events_poll: Duration,
    session: RwLock<Option<Arc<dyn Session>>>,
}

impl Links {
    pub fn new(db: Db, sealer: Sealer, signals: Arc<Signals>, adapter: Arc<dyn Adapter>, events_poll: Duration) -> Self {
        Self { db, sealer, signals, adapter, events_poll, links: Mutex::new(HashMap::new()) }
    }

    /// Opens a link for every connection, at start.
    pub async fn start_all(&self) -> anyhow::Result<()> {
        for name in connections::names(&self.db).await? {
            self.start(&name).await?;
        }
        Ok(())
    }

    /// Opens, or reopens with what is stored now, the link for one connection.
    pub async fn start(&self, name: &str) -> anyhow::Result<()> {
        self.stop(name);
        let Some(target) = connections::target(&self.db, &self.sealer, name).await? else {
            return Ok(());
        };
        connections::set_status(&self.db, name, Status::Connecting, None).await?;
        self.signals.catalog.notify_one();
        let shared = Arc::new(Shared {
            name: name.to_owned(),
            target,
            adapter: self.adapter.clone(),
            signals: self.signals.clone(),
            events_poll: self.events_poll,
            session: RwLock::new(None),
        });
        let task = tokio::spawn(run(self.db.clone(), shared.clone()));
        self.links.lock().unwrap().insert(name.to_owned(), Link { task, shared });
        Ok(())
    }

    pub fn stop(&self, name: &str) {
        if let Some(link) = self.links.lock().unwrap().remove(name) {
            link.task.abort();
            *link.shared.session.write().unwrap() = None;
        }
    }

    /// A tool's answers as they change, if its connection can say them (`Session::watch`).
    pub fn watch(&self, name: &str, tool: &str, arguments: Option<&JsonObject>) -> Option<crate::adapter::Watch> {
        let shared = self.links.lock().unwrap().get(name).map(|l| l.shared.clone())?;
        let session = shared.session.read().unwrap().clone()?;
        session.watch(tool, arguments)
    }

    /// What a call is about, if its connection says.
    pub fn about(&self, name: &str, tool: &str, arguments: Option<&JsonObject>) -> Option<String> {
        let shared = self.links.lock().unwrap().get(name).map(|l| l.shared.clone())?;
        let session = shared.session.read().unwrap().clone()?;
        session.about(tool, arguments)
    }

    /// Calls a tool by its service's own name, for `caller`.
    pub async fn call(
        &self,
        name: &str,
        tool: &str,
        arguments: Option<JsonObject>,
        caller: Option<&str>,
        agent: Option<&str>,
    ) -> Result<CallToolResult, CallError> {
        let shared =
            self.links.lock().unwrap().get(name).map(|l| l.shared.clone()).ok_or_else(|| CallError::NotConnected(name.to_owned()))?;
        let Some(session) = shared.session.read().unwrap().clone() else {
            // How it stands, so the one who called can tell opening from refused.
            let stands: Option<(String, Option<String>)> = sqlx::query_as("SELECT status, last_error FROM connections WHERE name = $1")
                .bind(name)
                .fetch_optional(&self.db)
                .await
                .ok()
                .flatten();
            let why = match stands {
                Some((status, Some(error))) => format!(" ({status}: {error})"),
                Some((status, None)) => format!(" ({status})"),
                None => String::new(),
            };
            return Err(CallError::Unavailable(name.to_owned(), why));
        };
        Ok(session.call(tool, arguments, caller, agent).await?)
    }
}

async fn run(db: Db, shared: Arc<Shared>) {
    let mut retry = RETRY_MIN;
    loop {
        let ended = open_and_follow(&db, &shared, &mut retry).await;
        *shared.session.write().unwrap() = None;
        let failure = match ended {
            AdapterError::NeedsSignIn => {
                // Nothing to retry until the person signs in; finishing sign-in opens the link again.
                if let Err(e) = connections::set_status(&db, &shared.name, Status::NeedsSignIn, None).await {
                    tracing::error!(connection = %shared.name, error = %e, "recording that a sign-in is needed");
                }
                shared.signals.catalog.notify_one();
                return;
            }
            AdapterError::Failed(e) => format!("{e:#}"),
        };
        tracing::warn!(connection = %shared.name, error = %failure, retry_in = ?retry, "link down");
        if let Err(e) = connections::set_status(&db, &shared.name, Status::Unavailable, Some(&failure)).await {
            tracing::error!(connection = %shared.name, error = %e, "recording a link failure");
        }
        shared.signals.catalog.notify_one();
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(RETRY_MAX);
    }
}

/// Opens the connection and follows it until it fails. Returns only with why.
async fn open_and_follow(db: &Db, shared: &Shared, retry: &mut Duration) -> AdapterError {
    match shared.adapter.open(&shared.name, &shared.target).await {
        Ok(session) => match follow(db, shared, session, retry).await {
            Ok(never) => match never {},
            Err(e) => e,
        },
        Err(e) => e,
    }
}

/// Reads the tools on every announced change and every poll, and drains the notices if it raises any.
async fn follow(
    db: &Db,
    shared: &Shared,
    session: Arc<dyn Session>,
    retry: &mut Duration,
) -> Result<std::convert::Infallible, AdapterError> {
    *shared.session.write().unwrap() = Some(session.clone());
    let mut read_at: Option<Instant> = None;
    loop {
        if read_at.is_none_or(|at| at.elapsed() >= POLL) {
            if tools::replace(db, &shared.name, session.tools().await?).await? {
                shared.signals.catalog.notify_one();
            }
            read_at = Some(Instant::now());
            *retry = RETRY_MIN;
        }
        let raises = session.raises_events();
        if raises && events::drain(db, &shared.name, session.as_ref()).await? > 0 {
            shared.signals.outbox.notify_one();
        }
        let until_poll = POLL.saturating_sub(read_at.map_or(POLL, |at| at.elapsed()));
        let wait = if raises { shared.events_poll.min(until_poll) } else { until_poll };
        tokio::select! {
            () = session.changed() => read_at = None,
            () = tokio::time::sleep(wait) => {}
        }
    }
}
