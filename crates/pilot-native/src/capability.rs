//! A capability the app implements, as Pilot's adapter interface sees it. JSON crosses between the languages: tools are MCP's own
//! definitions, arguments and results what MCP carries.

use std::{collections::HashMap, sync::Arc};

use adapter_mcp::McpAdapter;
use anyhow::{Context, anyhow};
use async_trait::async_trait;
use pilot::{
    adapter::{Adapter, AdapterError, Session},
    connections::Target,
};
use rmcp::model::{CallToolResult, ContentBlock, JsonObject, Tool};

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

/// Implemented by the app, in its own language.
#[uniffi::export(foreign)]
#[async_trait]
pub trait Capability: Send + Sync {
    /// Its tools, a JSON array of MCP tool definitions; or why it cannot be used now.
    fn tools(&self) -> Result<String, CapabilityError>;
    /// What a call is about, for the person's log (the button it presses, say), or nothing. Never what is typed.
    fn about(&self, tool: String, arguments: String) -> Result<Option<String>, CapabilityError>;
    /// Runs one, with a JSON object of arguments. The answer goes to the agent as text.
    async fn call(&self, tool: String, arguments: String) -> Result<String, CapabilityError>;
}

/// The app's capabilities by name, and MCP servers for every other address.
pub struct Capabilities {
    pub offered: HashMap<String, Arc<dyn Capability>>,
    pub servers: McpAdapter,
}

#[async_trait]
impl Adapter for Capabilities {
    async fn open(&self, connection: &str, target: &Target) -> Result<Arc<dyn Session>, AdapterError> {
        let Some(name) = target.url.strip_prefix(SCHEME) else { return self.servers.open(connection, target).await };
        let capability = self.offered.get(name).ok_or_else(|| anyhow!("this app has no {name:?}"))?.clone();
        Ok(Arc::new(Open(capability)))
    }
}

struct Open(Arc<dyn Capability>);

#[async_trait]
impl Session for Open {
    async fn tools(&self) -> Result<Vec<Tool>, AdapterError> {
        let tools = self.0.tools().map_err(|e| anyhow!(e))?;
        Ok(serde_json::from_str(&tools).context("the capability's tools")?)
    }

    fn about(&self, tool: &str, arguments: Option<&JsonObject>) -> Option<String> {
        let arguments = arguments.map_or_else(|| "{}".to_owned(), |a| serde_json::Value::from(a.clone()).to_string());
        self.0.about(tool.to_owned(), arguments).ok().flatten()
    }

    async fn call(&self, tool: &str, arguments: Option<JsonObject>, _: Option<&str>) -> Result<CallToolResult, AdapterError> {
        let arguments = serde_json::to_string(&arguments.unwrap_or_default()).context("the arguments")?;
        // Either way the call was answered: a refusal by the system is for the agent to read, not a broken connection.
        Ok(match self.0.call(tool.to_owned(), arguments).await {
            Ok(answer) => CallToolResult::success(vec![ContentBlock::text(answer)]),
            Err(e) => CallToolResult::error(vec![ContentBlock::text(e.to_string())]),
        })
    }
}
