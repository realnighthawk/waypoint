//! The device contract: the names and shapes a device and Tower both use (ADR 0001).

use std::fmt;

use serde::{Deserialize, Serialize};

/// Who a call is for, as Tower verified it. Tower sets it on every request to a device; Pilot passes it to a service that asks to be told
/// (that service's `caller_header`), and never takes it from anyone but Tower.
pub const CALLER_HEADER: &str = "x-waypoint-caller";

/// The agent acting for that person, by the id Tower verified (an OAuth client, a workload). Absent, it is the person themselves.
pub const AGENT_HEADER: &str = "x-waypoint-agent";

/// Joins a connection's name and one of its tools into the name agents see.
pub const TOOL_SEPARATOR: &str = "__";

/// A name as agents see it in a tool's name: each `-` an `_`, which every agent's client takes. A device's own name and a connection's
/// keep their hyphens everywhere else; neither has an underscore of its own, so each published name is one device's or connection's.
pub fn published(name: &str) -> String {
    name.replace('-', "_")
}

/// A tool as agents see it, `<connection>__<tool>`. The connection is the device's name for a service it is connected to; the tool is
/// that service's own name for the operation. A connection's name never holds the separator, so a tool's name may.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ToolName {
    pub connection: String,
    pub tool: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ToolNameError {
    #[error("{0:?} is not <connection>{TOOL_SEPARATOR}<tool>")]
    Malformed(String),
    #[error("connection name {0:?} must be lowercase letters, digits and single hyphens, starting with a letter or digit")]
    BadConnection(String),
}

/// A connection's name: `[a-z0-9]` then `[a-z0-9-]`, with no `--`. It appears in tool names and in paths (`/oauth/<connection>/...`),
/// so it holds nothing that needs escaping and never the separator.
pub fn check_connection_name(name: &str) -> Result<(), ToolNameError> {
    let mut chars = name.chars();
    let starts_well = chars.next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if starts_well && rest_ok && !name.contains("--") { Ok(()) } else { Err(ToolNameError::BadConnection(name.to_owned())) }
}

impl ToolName {
    pub fn new(connection: impl Into<String>, tool: impl Into<String>) -> Result<Self, ToolNameError> {
        let (connection, tool) = (connection.into(), tool.into());
        check_connection_name(&connection)?;
        if tool.is_empty() {
            return Err(ToolNameError::Malformed(format!("{connection}{TOOL_SEPARATOR}")));
        }
        Ok(Self { connection, tool })
    }

    pub fn parse(name: &str) -> Result<Self, ToolNameError> {
        match name.split_once(TOOL_SEPARATOR) {
            Some((connection, tool)) if !connection.is_empty() && !tool.is_empty() => Self::new(connection, tool),
            _ => Err(ToolNameError::Malformed(name.to_owned())),
        }
    }
}

impl fmt::Display for ToolName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{TOOL_SEPARATOR}{}", self.connection, self.tool)
    }
}

/// A notice an engine raised, as its `events_pending` tool returns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineEvent {
    /// Unique per event, and the key everything downstream deduplicates on.
    pub event_id: String,
    /// The class of event, `<engine>:<kind>` (for example `life:capture`).
    pub event_key: String,
    /// What happened, in the engine's words. It can carry personal data, so it is never logged.
    #[serde(default)]
    pub detail: String,
    /// What to show the person, in the engine's own structure (title, body, ...), for a notice meant for them. Carried as given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<serde_json::Value>,
}

/// Where a device lists the tools agents may use, named `<connection>__<tool>` ([`OfferedTools`]).
pub const OFFERED_TOOLS_PATH: &str = "/api/tools/offered";
/// Where a device runs one tool ([`ToolCall`]) and answers with its `CallToolResult`, outside any MCP session.
pub const CALL_TOOL_PATH: &str = "/api/tools/call";

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct OfferedTools {
    pub tools: Vec<rmcp::model::Tool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// `<connection>__<tool>`.
    pub name: String,
    #[serde(default)]
    pub arguments: Option<rmcp::model::JsonObject>,
}

/// The tools an engine offers when it raises notices: Pilot drains them, and agents never see them.
pub const EVENTS_PENDING_TOOL: &str = "events_pending";
pub const EVENTS_ACK_TOOL: &str = "events_ack";

/// A notice as a device hands it to Tower: the engine's, and which connection it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceEvent {
    pub source: String,
    #[serde(flatten)]
    pub event: EngineEvent,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_name_round_trips() {
        let name = ToolName::parse("google-calendar__list_events").unwrap();
        assert_eq!((name.connection.as_str(), name.tool.as_str()), ("google-calendar", "list_events"));
        assert_eq!(name.to_string(), "google-calendar__list_events");
    }

    #[test]
    fn the_first_separator_ends_the_connection() {
        let name = ToolName::parse("life__goal__create").unwrap();
        assert_eq!((name.connection.as_str(), name.tool.as_str()), ("life", "goal__create"));
    }

    #[test]
    fn malformed_names_are_refused() {
        for bad in ["life", "__create", "life__", ""] {
            assert!(ToolName::parse(bad).is_err(), "{bad:?} should be refused");
        }
        assert_eq!(ToolName::new("a__b", "c"), Err(ToolNameError::BadConnection("a__b".into())));
        for bad in ["Life", "-life", "li fe", "li--fe", "life/x"] {
            assert!(check_connection_name(bad).is_err(), "{bad:?} should be refused");
        }
        assert!(check_connection_name("fpl-intelligence").is_ok());
    }

    #[test]
    fn an_event_without_detail_reads() {
        let event: EngineEvent = serde_json::from_str(r#"{"event_id":"e1","event_key":"life:capture"}"#).unwrap();
        assert_eq!(event.detail, "");
    }
}
