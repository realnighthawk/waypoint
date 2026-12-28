//! A capability the app implements, as Pilot's adapter interface sees it. JSON crosses between the languages: tools are MCP's own
//! definitions and arguments what MCP carries. An answer is content: words, an image or a recording (ADR 0012).

use std::{collections::HashMap, sync::Arc};

use adapter_mcp::McpAdapter;
use anyhow::{Context, anyhow};
use async_trait::async_trait;
use pilot::{
    adapter::{Adapter, AdapterError, Session, Watch},
    connections::Target,
};
use rmcp::model::{CallToolResult, JsonObject, Tool};

/// The address of a capability of the app's own, `device:<name>`, where another connection has its server's URL.
pub const SCHEME: &str = "device:";

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CapabilityError {
    /// It cannot be used now: a permission is missing. Its tools leave the list until the app opens it again.
    #[error("{reason}")]
    Unavailable { reason: String },
    /// The call could not be done, told to the agent.
    #[error("{reason}")]
    Failed { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for CapabilityError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed { reason: e.reason }
    }
}

/// What a capability answers with, as MCP carries it (ADR 0012): words, an image (JPEG) or a recording (WAV, M4A), their bytes as they are.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ContentBlock {
    Text { text: String },
    Image { data: Vec<u8>, mime_type: String },
    Audio { data: Vec<u8>, mime_type: String },
}

impl From<ContentBlock> for rmcp::model::ContentBlock {
    fn from(content: ContentBlock) -> Self {
        use base64::Engine;
        let base64 = |data: Vec<u8>| base64::engine::general_purpose::STANDARD.encode(data);
        match content {
            ContentBlock::Text { text } => Self::text(text),
            ContentBlock::Image { data, mime_type } => Self::image(base64(data), mime_type),
            ContentBlock::Audio { data, mime_type } => Self::audio(base64(data), mime_type),
        }
    }
}

/// Who a call is for: the agent, by the id Tower verified (none: the person themselves), and its name for the person, as the core makes it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Caller {
    pub agent: Option<String>,
    /// An agent's name, or "You".
    pub by: String,
}

/// Implemented by the app, in its own language.
#[uniffi::export(foreign)]
#[async_trait]
pub trait Capability: Send + Sync {
    /// Its tools, a JSON array of MCP tool definitions; or why it cannot be used now.
    fn tools(&self) -> Result<String, CapabilityError>;
    /// What a call is about, for the person's log (the button it presses, say), or nothing. Never what is typed.
    fn about(&self, tool: String, arguments: String) -> Result<Option<String>, CapabilityError>;
    /// Runs one, with a JSON object of arguments, for `caller`. The answer goes to the agent as it is.
    async fn call(&self, tool: String, arguments: String, caller: Caller) -> Result<Vec<ContentBlock>, CapabilityError>;
    /// Says a tool's answer to `changes` each time it changes, while it is followed (ADR 0006), if this capability knows its own
    /// changes; then true. False: it does not, and the follow calls the tool over and over instead. Stop once `changes` says
    /// nobody follows any more.
    fn watch(&self, tool: String, arguments: String, changes: Arc<Changes>) -> Result<bool, CapabilityError>;
}

/// Where a capability says the changes of a tool it watches.
#[derive(uniffi::Object)]
pub struct Changes {
    said: tokio::sync::mpsc::UnboundedSender<Result<Vec<rmcp::model::ContentBlock>, String>>,
}

impl Changes {
    /// Says each change to `said`.
    pub(crate) fn to(said: tokio::sync::mpsc::UnboundedSender<Result<Vec<rmcp::model::ContentBlock>, String>>) -> Self {
        Self { said }
    }
}

#[uniffi::export]
impl Changes {
    /// The tool's answer now, as `call` would give it. False once nobody follows it: stop watching.
    pub fn said(&self, answer: String) -> bool {
        self.said.send(Ok(vec![rmcp::model::ContentBlock::text(answer)])).is_ok()
    }

    /// Why it cannot go on, which ends the follow. False if nobody followed it any more.
    pub fn failed(&self, reason: String) -> bool {
        self.said.send(Err(reason)).is_ok()
    }

    /// Whether anybody still follows it.
    pub fn followed(&self) -> bool {
        !self.said.is_closed()
    }
}

/// The app's capabilities by name, and MCP servers for every other address.
pub struct Capabilities {
    pub offered: HashMap<String, Arc<dyn Capability>>,
    /// The device's hardware, as the core's interface (ADR 0015), if it has any.
    pub interface: Option<Arc<dyn pilot::interface::Interface>>,
    pub servers: McpAdapter,
}

#[async_trait]
impl Adapter for Capabilities {
    async fn open(&self, connection: &str, target: &Target) -> Result<Arc<dyn Session>, AdapterError> {
        let Some(name) = target.url.strip_prefix(SCHEME) else { return self.servers.open(connection, target).await };
        if let Some(interface) = self.interface.as_ref().filter(|_| name == pilot::interface::CONNECTION) {
            return Ok(Arc::new(pilot::interface::InterfaceSession(interface.clone())));
        }
        let capability = self.offered.get(name).ok_or_else(|| anyhow!("this app has no {name:?}"))?.clone();
        Ok(Arc::new(Open(capability)))
    }
}

struct Open(Arc<dyn Capability>);

fn as_json(arguments: Option<&JsonObject>) -> String {
    arguments.map_or_else(|| "{}".to_owned(), |a| serde_json::Value::from(a.clone()).to_string())
}

#[async_trait]
impl Session for Open {
    async fn tools(&self) -> Result<Vec<Tool>, AdapterError> {
        let tools = self.0.tools().map_err(|e| anyhow!(e))?;
        Ok(serde_json::from_str(&tools).context("the capability's tools")?)
    }

    fn about(&self, tool: &str, arguments: Option<&JsonObject>) -> Option<String> {
        self.0.about(tool.to_owned(), as_json(arguments)).ok().flatten()
    }

    fn watch(&self, tool: &str, arguments: Option<&JsonObject>) -> Option<Watch> {
        let (said, watch) = tokio::sync::mpsc::unbounded_channel();
        // Refused or not known to it: it is read over and over instead, as before.
        self.0.watch(tool.to_owned(), as_json(arguments), Arc::new(Changes { said })).unwrap_or(false).then_some(watch)
    }

    async fn call(
        &self,
        tool: &str,
        arguments: Option<JsonObject>,
        _: Option<&str>,
        agent: Option<&str>,
    ) -> Result<CallToolResult, AdapterError> {
        let arguments = serde_json::to_string(&arguments.unwrap_or_default()).context("the arguments")?;
        let caller = Caller { agent: agent.map(str::to_owned), by: pilot::person::caller_name(agent) };
        // Either way the call was answered: a refusal by the system is for the agent to read, not a broken connection.
        Ok(match self.0.call(tool.to_owned(), arguments, caller).await {
            Ok(answer) => CallToolResult::success(answer.into_iter().map(rmcp::model::ContentBlock::from).collect()),
            Err(e) => CallToolResult::error(vec![rmcp::model::ContentBlock::text(e.to_string())]),
        })
    }
}
