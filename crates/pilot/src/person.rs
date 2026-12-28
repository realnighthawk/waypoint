//! The person's side of a device (ADR 0013): what it shows the person, told as it changes. The core decides what there is and how it is
//! said; each flavour's adapter only shows it its own way: an iPhone as a Live Activity per session, a Mac as rows and its menu bar icon, a
//! server with no screen not at all. The person answers by id, through the core.

use std::sync::Arc;

use tokio::sync::broadcast::error::RecvError;

use crate::{activity, api::AppState, link::Linked, sessions::Signs};

/// Implemented by each flavour. Told from a task of Pilot's, each time as soon as it starts and then on every change; quick, as the next
/// change waits for it.
pub trait Person: Send + Sync + 'static {
    /// How the link to Tower stands.
    fn link(&self, now: &Linked);
    /// The calls running now.
    fn in_use(&self, calls: &[activity::Running]);
    /// The asks waiting for the person and the sessions running, each with what its sign says.
    fn sessions(&self, now: &Signs);
}

/// Tells `person` of each change from now on, starting with how everything stands.
pub fn tell(state: &AppState, person: Arc<dyn Person>) {
    let (told, mut activity) = (person.clone(), state.activity.subscribe());
    tokio::spawn(async move {
        loop {
            let calls = activity.borrow_and_update().calls.clone();
            told.in_use(&calls);
            if activity.changed().await.is_err() {
                return;
            }
        }
    });
    let (told, mut linked) = (person.clone(), state.signals.linked.subscribe());
    tokio::spawn(async move {
        loop {
            let now = linked.borrow_and_update().clone();
            told.link(&now);
            if linked.changed().await.is_err() {
                return;
            }
        }
    });
    let (sessions, mut changed) = (state.sessions.clone(), state.sessions.subscribe());
    tokio::spawn(async move {
        let mut last: Option<Signs> = None;
        loop {
            let mut now = sessions.signs().await;
            // Said only when it changed; numbered, so an adapter that hears them out of order keeps the latest.
            let seq = last.as_ref().map_or(1, |last| last.seq + 1);
            now.seq = seq;
            if last.as_ref().is_none_or(|last| Signs { seq, ..last.clone() } != now) {
                person.sessions(&now);
                last = Some(now);
            }
            match changed.recv().await {
                // Missed some: the next reading has them all.
                Ok(()) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    });
}

/// A device with no screen (a server): nothing to show, so its asks are only written to its log, to be answered through its API.
pub struct Unseen;

impl Person for Unseen {
    fn link(&self, _: &Linked) {}
    fn in_use(&self, _: &[activity::Running]) {}
    fn sessions(&self, now: &Signs) {
        for ask in &now.asks {
            tracing::info!(id = ask.id, said = ask.headline, "waiting for the person: POST /api/sessions/accept or /stop with its id");
        }
    }
}

/// An agent's name for the person, from the id Tower verified: a client's metadata document says it in its address, and a workspace's
/// service account is the person's own workspace.
pub fn agent_name(id: &str) -> String {
    if id.starts_with("system:serviceaccount:") {
        return "Your workspace".to_owned();
    }
    let last = id.rsplit(['/', ':']).find(|part| !part.is_empty()).unwrap_or(id);
    if let Some(name) = last.strip_suffix("-client.json").filter(|_| last != "public-client.json") {
        return name.to_owned();
    }
    if let Some(rest) = id.strip_prefix("https://") {
        return rest.split(['/', ':', '?', '#']).next().filter(|host| !host.is_empty()).unwrap_or(last).to_owned();
    }
    last.to_owned()
}

/// Who asked, for a sentence: an agent's name, or "An agent" when it is not known.
pub fn by(agent: Option<&str>) -> String {
    agent.map_or_else(|| "An agent".to_owned(), agent_name)
}

/// What a tool is, in words: what its capability said it is about, else its connection and name.
pub fn tool_words(tool: &str, detail: Option<&str>) -> String {
    detail.map_or_else(|| tool.replacen("__", ": ", 1), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_named_as_the_person_knows_them() {
        assert_eq!(agent_name("system:serviceaccount:agents:harness"), "Your workspace");
        assert_eq!(agent_name("https://claude.ai/oauth/claude-client.json"), "claude");
        assert_eq!(agent_name("https://example.com/oauth/public-client.json"), "example.com");
        assert_eq!(agent_name("https://example.com:8443/agent"), "example.com");
        assert_eq!(agent_name("some-client"), "some-client");
        assert_eq!(by(None), "An agent");
    }

    #[test]
    fn a_tool_is_said_in_words() {
        assert_eq!(tool_words("location__where", None), "location: where");
        assert_eq!(tool_words("chrome__read_page", Some("the page open in Chrome")), "the page open in Chrome");
    }
}
