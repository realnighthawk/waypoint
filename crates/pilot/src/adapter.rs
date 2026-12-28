//! The capability interface (ADR 0003, decision 5): what brings tools into Pilot. An adapter opens a connection; the open session lists its
//! tools, runs them, says when they change, and hands over the notices it raises. Everything else is the core's: which connections there
//! are, retrying, the catalog, switches, the call log and the outbox. The vocabulary is MCP's own, so an MCP server needs no translation.
//!
//! A flavour bakes in one adapter ([`crate::api::Options::adapter`]). One with several kinds of connection tells them apart by address, as
//! `pilot-native` does.

use std::sync::Arc;

use async_trait::async_trait;
use common::contract::EngineEvent;
use rmcp::model::{CallToolResult, JsonObject, Tool};

use crate::connections::Target;

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    /// Nothing to retry until the person signs in.
    #[error("the person needs to sign in")]
    NeedsSignIn,
    #[error("{0:#}")]
    Failed(#[from] anyhow::Error),
}

/// What a watched tool says as it changes: each answer, as the tool would give it (words, an image, a recording), or why it cannot go on
/// (`Session::watch`).
pub type Watch = tokio::sync::mpsc::UnboundedReceiver<Result<Vec<rmcp::model::ContentBlock>, String>>;

#[async_trait]
pub trait Adapter: Send + Sync + 'static {
    /// Opens a connection. The core calls this again, with backoff, whenever a session fails.
    async fn open(&self, connection: &str, target: &Target) -> Result<Arc<dyn Session>, AdapterError>;
}

/// One open connection. Dropping it closes it.
#[async_trait]
pub trait Session: Send + Sync + 'static {
    /// Every tool agents may be offered, by its own name. Also how the core finds that a session has died.
    async fn tools(&self) -> Result<Vec<Tool>, AdapterError>;

    /// Runs one tool. `caller` is whom the call is for, and `agent` which agent asks, by the id Tower verified (none: the person
    /// themselves). A tool that fails says so in its result; an error here means it could not be run.
    async fn call(
        &self,
        tool: &str,
        arguments: Option<JsonObject>,
        caller: Option<&str>,
        agent: Option<&str>,
    ) -> Result<CallToolResult, AdapterError>;

    /// What a call is about, for the person's log: the button it presses, say. Never what the person or the agent wrote.
    fn about(&self, _tool: &str, _arguments: Option<&JsonObject>) -> Option<String> {
        None
    }

    /// Says a tool's answer each time it changes, if this session can tell: a source that knows its own changes is not read again
    /// and again while it is followed (ADR 0006). None: it cannot, and a follow reads the tool over and over instead. Each item is
    /// the answer as the tool would give it now, or why it cannot go on; watching ends when the receiver is dropped.
    fn watch(&self, _tool: &str, _arguments: Option<&JsonObject>) -> Option<Watch> {
        None
    }

    /// Resolves once the tools may have changed since they were last read. The default never does: the core re-reads now and then anyway.
    async fn changed(&self) {
        std::future::pending().await
    }

    /// Whether it raises notices; known once its tools have been read.
    fn raises_events(&self) -> bool {
        false
    }

    /// The notices raised and not yet acknowledged.
    async fn events(&self) -> Result<Vec<EngineEvent>, AdapterError> {
        Ok(Vec::new())
    }

    /// Tells it these notices are held safely and may be forgotten.
    async fn acknowledge(&self, _event_ids: &[&str]) -> Result<(), AdapterError> {
        Ok(())
    }
}
