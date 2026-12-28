//! What this device's Pilot knows, for its app to show and change, in the app's own types (ADR 0013): the call log, the connections, their
//! tools and who used them, and signing in. The same API the Hub reaches through Tower; its JSON is read here, so no app reads it.

use std::time::{Duration, SystemTime};

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;

use pilot::api::send;

use crate::{Pilot, RequestError};

/// How a call went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum CallOutcome {
    Ran,
    Failed,
    Denied,
}

/// One call in the log, with the words the person reads.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CallRecord {
    pub id: i64,
    pub at: SystemTime,
    pub connection: String,
    pub tool: String,
    /// Which agent, by the id Tower verified; none is the person themselves.
    pub agent: Option<String>,
    /// Who, in words: an agent's name, or "You".
    pub by: String,
    pub outcome: CallOutcome,
    /// Why it did not run, if it did not.
    pub why: String,
    /// What it was about, if the capability says.
    pub detail: Option<String>,
    /// The call in a sentence.
    pub sentence: String,
}

#[derive(Deserialize)]
struct CallJson {
    id: i64,
    at_secs: f64,
    connection: String,
    tool: String,
    agent: Option<String>,
    by: String,
    outcome: CallOutcome,
    why: String,
    detail: Option<String>,
    sentence: String,
}

/// A connection of this device: a capability of the app's, or a server it reaches.
#[derive(Debug, Clone, PartialEq, Deserialize, uniffi::Record)]
pub struct ConnectionRecord {
    pub name: String,
    pub display_name: String,
    pub description: String,
    /// `available`, `connecting`, `unavailable`.
    pub status: String,
    pub last_error: Option<String>,
    pub enabled: bool,
}

/// A tool of a connection, and whether the person allows it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ToolRecord {
    pub connection: String,
    pub tool: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub enabled: bool,
    /// Whether it only reads, as it says; none if it does not say.
    pub read_only: Option<bool>,
}

#[derive(Deserialize)]
struct ToolJson {
    connection: String,
    tool: String,
    title: Option<String>,
    description: Option<String>,
    enabled: bool,
    annotations: Option<Annotations>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Annotations {
    read_only_hint: Option<bool>,
}

/// Who used a connection: the agents that called it, by the ids Tower verified.
#[derive(Debug, Clone, PartialEq, Deserialize, uniffi::Record)]
pub struct UsageRecord {
    pub connection: String,
    pub agents: Vec<String>,
}

#[derive(Deserialize)]
struct Items<T> {
    items: Vec<T>,
}

/// This device's id to Tower, from the name the person gave it; none if nothing of it can be used.
#[uniffi::export]
pub fn device_id(name: String) -> Option<String> {
    pilot::link::device_id(&name)
}

/// An agent's name for the person, from the id Tower verified.
#[uniffi::export]
pub fn agent_name(id: String) -> String {
    pilot::person::agent_name(&id)
}

#[uniffi::export]
impl Pilot {
    /// The log, newest first: a page of at most `limit`, before the call with id `before` if given.
    pub async fn calls(&self, limit: u32, before: Option<i64>) -> Result<Vec<CallRecord>, RequestError> {
        let path = match before {
            Some(before) => format!("/api/calls?limit={limit}&before={before}"),
            None => format!("/api/calls?limit={limit}"),
        };
        let calls: Vec<CallJson> = self.items(path).await?;
        Ok(calls
            .into_iter()
            .map(|c| CallRecord {
                id: c.id,
                at: SystemTime::UNIX_EPOCH + Duration::from_secs_f64(c.at_secs.max(0.0)),
                connection: c.connection,
                tool: c.tool,
                agent: c.agent,
                by: c.by,
                outcome: c.outcome,
                why: c.why,
                detail: c.detail,
                sentence: c.sentence,
            })
            .collect())
    }

    pub async fn connections(&self) -> Result<Vec<ConnectionRecord>, RequestError> {
        self.items("/api/connections".to_owned()).await
    }

    pub async fn tools(&self) -> Result<Vec<ToolRecord>, RequestError> {
        let tools: Vec<ToolJson> = self.items("/api/tools".to_owned()).await?;
        Ok(tools
            .into_iter()
            .map(|t| ToolRecord {
                connection: t.connection,
                tool: t.tool,
                title: t.title,
                description: t.description,
                enabled: t.enabled,
                read_only: t.annotations.and_then(|a| a.read_only_hint),
            })
            .collect())
    }

    pub async fn usage(&self) -> Result<Vec<UsageRecord>, RequestError> {
        self.items("/api/usage".to_owned()).await
    }

    /// Allows one tool of a connection, or not.
    pub async fn set_tool(&self, connection: String, tool: String, on: bool) -> Result<(), RequestError> {
        let body = json!({ "connection": connection, "tools": { tool: on } });
        self.ask("POST", "/api/tool-switches".to_owned(), body.to_string()).await.map(drop)
    }

    /// Switches a whole connection on or off.
    pub async fn set_connection(&self, name: String, on: bool) -> Result<(), RequestError> {
        self.ask("PATCH", format!("/api/connections/{name}"), json!({ "enabled": on }).to_string()).await.map(drop)
    }

    /// The address to open for the person to sign in (ADR 0009). It returns them to the app's own scheme.
    pub async fn sign_in(&self) -> Result<String, RequestError> {
        #[derive(Deserialize)]
        struct Begun {
            url: String,
        }
        Ok(self.read::<Begun>("POST", "/api/sign-in".to_owned(), String::new()).await?.url)
    }

    /// Takes the whole address the browser returned with; Pilot then links.
    pub async fn finish_sign_in(&self, returned: String) -> Result<(), RequestError> {
        self.ask("POST", "/api/sign-in/finish".to_owned(), json!({ "returned": returned }).to_string()).await.map(drop)
    }

    /// Forgets the sign-in. Drop this Pilot after it: a link that is open stays until then.
    pub async fn sign_out(&self) -> Result<(), RequestError> {
        self.ask("DELETE", "/api/sign-in".to_owned(), String::new()).await.map(drop)
    }

    /// Takes the next Tower that answers as this device's own (`LinkState::NotTheTower`).
    pub async fn trust_tower(&self) -> Result<(), RequestError> {
        self.ask("DELETE", "/api/tower".to_owned(), String::new()).await.map(drop)
    }

    /// Who is signed in, as their provider names them.
    pub async fn account(&self) -> Result<Option<String>, RequestError> {
        #[derive(Deserialize)]
        struct Stands {
            account: Option<String>,
        }
        Ok(self.read::<Stands>("GET", "/api/sign-in".to_owned(), String::new()).await?.account)
    }
}

impl Pilot {
    async fn ask(&self, method: &'static str, path: String, body: String) -> Result<String, RequestError> {
        let app = self.app.clone();
        self.run(async move { send(&app, method, &path, body).await }).await
    }

    async fn read<T: DeserializeOwned>(&self, method: &'static str, path: String, body: String) -> Result<T, RequestError> {
        let said = self.ask(method, path.clone(), body).await?;
        serde_json::from_str(&said).map_err(|e| RequestError::Failed { reason: format!("{method} {path}: {e}") })
    }

    async fn items<T: DeserializeOwned>(&self, path: String) -> Result<Vec<T>, RequestError> {
        Ok(self.read::<Items<T>>("GET", path, String::new()).await?.items)
    }
}
