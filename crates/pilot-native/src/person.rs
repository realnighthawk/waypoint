//! The person's side, as the app sees it (ADR 0013): the core's `Person`, told to the app's `Observer` in its own types. Nothing is decided
//! here; the app only shows what it is told.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use pilot::{activity, link::Linked, person::Person, sessions};

use crate::CapabilityError;

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum LinkState {
    Connecting,
    Linked,
    /// Not linked, and why. Tried again by itself.
    Down {
        reason: String,
    },
    /// Another Tower answered than the one this device knows; `DELETE /api/tower` takes it from then on.
    NotTheTower,
    /// Tower takes this device only once the person has signed in, through `POST /api/sign-in` and then `POST /api/sign-in/finish`.
    SignedOut,
    /// Not signed in, and waiting to be added in the Hub with this code (ADR 0009); it may still be signed in here.
    Waiting {
        code: String,
    },
}

/// A call running now.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct InUse {
    pub connection: String,
    pub tool: String,
    /// None is the person themselves.
    pub agent: Option<String>,
    /// What it is about, if the capability says.
    pub detail: Option<String>,
    /// The call in words: "claude: the time in Goa".
    pub sentence: String,
}

/// What an agent asked to do: follow something as it changes, or report progress (ADR 0006).
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum SessionMode {
    Follow,
    Progress,
}

/// One session, or an ask for one, with everything its sign says, the same on every device (ADR 0013).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SessionSign {
    pub id: String,
    pub mode: SessionMode,
    /// For a follow, what it follows: its connection (`location`) and tool. Empty for progress.
    pub connection: String,
    pub tool: String,
    /// Which agent asked, by the id Tower verified, and its name for the person.
    pub agent: Option<String>,
    pub agent_name: String,
    /// What it is, in a sentence, to show as it is.
    pub headline: String,
    /// How long it may run at most.
    pub seconds: u32,
    /// When it ends by itself; none while it waits for the person.
    pub ends_at: Option<SystemTime>,
    /// For progress, the agent's latest step.
    pub step: Option<String>,
}

/// Every ask waiting for the person and every session running, in the order they came. `seq` counts up with each: keep the latest.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SessionSigns {
    pub seq: u64,
    pub asks: Vec<SessionSign>,
    pub running: Vec<SessionSign>,
}

/// Told of the link, of what is in use and of the sessions as they change, from a thread of Pilot's.
#[uniffi::export(foreign)]
pub trait Observer: Send + Sync {
    fn link_changed(&self, state: LinkState) -> Result<(), CapabilityError>;
    fn in_use(&self, calls: Vec<InUse>) -> Result<(), CapabilityError>;
    fn sessions_changed(&self, now: SessionSigns) -> Result<(), CapabilityError>;
}

/// The app's observer, as the core's person.
pub struct Told(pub Arc<dyn Observer>);

impl Person for Told {
    fn link(&self, now: &Linked) {
        let now = match now {
            Linked::Connecting => LinkState::Connecting,
            Linked::Yes => LinkState::Linked,
            Linked::NotTheTower => LinkState::NotTheTower,
            Linked::SignedOut => LinkState::SignedOut,
            Linked::No(reason) => LinkState::Down { reason: reason.clone() },
            Linked::Waiting(code) => LinkState::Waiting { code: code.clone() },
        };
        if let Err(e) = self.0.link_changed(now) {
            tracing::warn!(error = %e, "the app did not take the link's state");
        }
    }

    fn in_use(&self, calls: &[activity::Running]) {
        let calls = calls
            .iter()
            .map(|c| InUse {
                connection: c.connection.clone(),
                tool: c.tool.clone(),
                agent: c.agent.clone(),
                detail: c.detail.clone(),
                sentence: pilot::person::in_use_words(&c.connection, &c.tool, c.agent.as_deref(), c.detail.as_deref()),
            })
            .collect();
        if let Err(e) = self.0.in_use(calls) {
            tracing::warn!(error = %e, "the app did not take what is in use");
        }
    }

    fn sessions(&self, now: &sessions::Signs) {
        let now = SessionSigns { seq: now.seq, asks: now.asks.iter().map(sign).collect(), running: now.running.iter().map(sign).collect() };
        if let Err(e) = self.0.sessions_changed(now) {
            tracing::warn!(error = %e, "the app did not take the sessions");
        }
    }
}

/// A sign in the app's own type.
pub(crate) fn sign(s: &sessions::Sign) -> SessionSign {
    SessionSign {
        id: s.id.clone(),
        mode: match s.mode {
            sessions::AskMode::Follow => SessionMode::Follow,
            sessions::AskMode::Progress => SessionMode::Progress,
        },
        connection: s.connection.clone(),
        tool: s.tool.clone(),
        agent: s.agent.clone(),
        agent_name: s.agent_name.clone(),
        headline: s.headline.clone(),
        seconds: s.seconds,
        ends_at: s.ends_at.map(|at| SystemTime::UNIX_EPOCH + Duration::from_secs(at)),
        step: s.step.clone(),
    }
}
