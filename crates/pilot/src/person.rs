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

/// Who a call is for, for a sentence: an agent's name, or "You", the person themselves.
pub fn caller_name(agent: Option<&str>) -> String {
    agent.map_or_else(|| "You".to_owned(), agent_name)
}

/// Who asked, for a sentence: an agent's name, or "An agent" when it is not known.
pub fn by(agent: Option<&str>) -> String {
    agent.map_or_else(|| "An agent".to_owned(), agent_name)
}

/// What a tool is, in words: what its capability said it is about, else its connection and name.
pub fn tool_words(tool: &str, detail: Option<&str>) -> String {
    detail.map_or_else(|| tool.replacen("__", ": ", 1), str::to_owned)
}

/// How a call went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ran,
    Failed,
    Denied,
}

/// A call, in the words the person reads.
#[derive(Debug, Clone, PartialEq)]
pub struct CallWords {
    /// Who called: an agent's name, or "You" for the person themselves.
    pub by: String,
    pub outcome: Outcome,
    /// Why it did not run, if it did not.
    pub why: String,
    /// The call in a sentence: "claude checked location, where."
    pub sentence: String,
}

/// A call, in words: who, what it did and how it went.
pub fn call_words(
    connection: &str,
    tool: &str,
    agent: Option<&str>,
    ok: bool,
    denied: bool,
    error: Option<&str>,
    detail: Option<&str>,
) -> CallWords {
    let by = caller_name(agent);
    let outcome = if denied {
        Outcome::Denied
    } else if ok {
        Outcome::Ran
    } else {
        Outcome::Failed
    };
    let why =
        error.map(str::to_owned).unwrap_or_else(|| if denied { "A rule in the Hub denies this agent".to_owned() } else { String::new() });
    let what = detail.map_or_else(|| format!("{connection}, {tool}"), str::to_owned);
    // What a tool does, by the first word of its name; a capability that prepares things for the person to start says so.
    let (ran, tried) = match tool.split('_').next().unwrap_or_default() {
        _ if connection == "actions" => ("prepared", "prepare"),
        "create" => ("added", "add"),
        "update" => ("changed", "change"),
        "delete" => ("deleted", "delete"),
        "set" => ("set", "set"),
        "cancel" => ("cancelled", "cancel"),
        _ => ("checked", "check"),
    };
    let sentence = match outcome {
        Outcome::Ran => format!("{by} {ran} {what}."),
        Outcome::Failed => format!("{by} tried to {tried} {what}, and it failed."),
        Outcome::Denied => format!("{by} {} refused {connection}.", if agent.is_none() { "were" } else { "was" }),
    };
    CallWords { by, outcome, why, sentence }
}

/// A call running now, in words: "claude: the time in Goa".
pub fn in_use_words(connection: &str, tool: &str, agent: Option<&str>, detail: Option<&str>) -> String {
    let by = caller_name(agent);
    format!("{by}: {}", detail.map_or_else(|| format!("{connection}, {tool}"), str::to_owned))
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
        assert_eq!(agent_name("https://hub.example/oauth/some-app-client.json"), "some-app");
        assert_eq!(agent_name("https://agent.example/oauth/client-metadata"), "agent.example");
        assert_eq!(agent_name("client_123"), "client_123");
        assert_eq!(by(None), "An agent");
    }

    #[test]
    fn a_call_is_said_in_a_sentence() {
        let agent = Some("https://claude.ai/oauth/claude-client.json");
        let said = call_words("calendar", "create_event", agent, true, false, None, Some("“Lunch”"));
        assert_eq!((said.sentence.as_str(), said.outcome, said.why.as_str()), ("claude added “Lunch”.", Outcome::Ran, ""));
        assert_eq!(
            call_words("location", "where", None, false, false, Some("no fix"), None).sentence,
            "You tried to check location, where, and it failed."
        );
        let refused = call_words("health", "steps", agent, false, true, None, None);
        assert_eq!(
            (refused.sentence.as_str(), refused.why.as_str()),
            ("claude was refused health.", "A rule in the Hub denies this agent")
        );
        assert_eq!(
            call_words("actions", "open_maps", agent, true, false, None, Some("directions")).sentence,
            "claude prepared directions."
        );
        assert_eq!(in_use_words("clock", "now", None, None), "You: clock, now");
        let located = call_words(
            "location",
            "current_location",
            Some("https://claude.ai/oauth/claude-code-client-metadata"),
            true,
            false,
            None,
            Some("where this phone is"),
        );
        assert_eq!(located.sentence, "claude.ai checked where this phone is.");
    }

    #[test]
    fn a_tool_is_said_in_words() {
        assert_eq!(tool_words("location__where", None), "location: where");
        assert_eq!(tool_words("chrome__read_page", Some("the page open in Chrome")), "the page open in Chrome");
    }
}
