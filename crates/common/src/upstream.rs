//! A client for an MCP server further down the line: Pilot uses it for its engines and outside services, Tower for its Pilots.
//! Every MCP client call in Waypoint goes through here, so a change in rmcp is met in one place.

use std::{collections::HashMap, sync::Arc};

use rmcp::{
    ClientHandler,
    model::{CallToolRequestParams, CallToolResult, ClientConfig, JsonObject, ProtocolVersion, SubscriptionFilter, Tool},
    service::{ClientLifecycleMode, ClientServiceExt, NotificationContext, RoleClient, RunningService},
    transport::{
        StreamableHttpClientTransport,
        auth::AuthClient,
        streamable_http_client::{StreamableHttpClient, StreamableHttpClientTransportConfig},
    },
};
use tokio::sync::Notify;

pub use http::{HeaderName, HeaderValue};
pub use rmcp::transport::auth::AuthorizationManager;

#[derive(Debug, thiserror::Error)]
pub enum UpstreamError {
    #[error("connecting to {url}: {message}")]
    Connect { url: String, message: String },
    #[error("{0}")]
    Call(#[from] rmcp::ServiceError),
}

/// One open MCP session with a server.
pub struct Upstream {
    session: RunningService<RoleClient, Listener>,
    tools_changed: Arc<Notify>,
    /// Reads the `tools/list_changed` subscription, on servers that speak 2026-07-28 or later.
    subscription: Option<tokio::task::JoinHandle<()>>,
}

/// Hears an older server's notifications (before 2026-07-28 they arrive unasked). Only `tools/list_changed` matters to Waypoint.
struct Listener {
    tools_changed: Arc<Notify>,
}

impl ClientHandler for Listener {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::default()
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        // A stored permit: a change announced while nobody waits is still seen by the next wait.
        self.tools_changed.notify_one();
    }
}

impl Upstream {
    /// Opens a session over streamable HTTP, sending `headers` (credentials, the verified caller) with every request.
    pub async fn connect(url: &str, headers: HashMap<HeaderName, HeaderValue>) -> Result<Self, UpstreamError> {
        Self::open(url, StreamableHttpClientTransport::from_config(Self::config(url, headers))).await
    }

    /// As `connect`, signed in through OAuth: `auth` adds the access token to every request and refreshes it when it is about to expire.
    pub async fn connect_authorized(
        url: &str,
        headers: HashMap<HeaderName, HeaderValue>,
        auth: AuthorizationManager,
    ) -> Result<Self, UpstreamError> {
        let client = AuthClient::new(reqwest::Client::default(), auth);
        Self::open(url, StreamableHttpClientTransport::with_client(client, Self::config(url, headers))).await
    }

    fn config(url: &str, headers: HashMap<HeaderName, HeaderValue>) -> StreamableHttpClientTransportConfig {
        StreamableHttpClientTransportConfig::with_uri(url).custom_headers(headers)
    }

    async fn open<C>(url: &str, transport: StreamableHttpClientTransport<C>) -> Result<Self, UpstreamError>
    where
        C: StreamableHttpClient + Send + Sync + 'static,
    {
        let tools_changed = Arc::new(Notify::new());
        let listener = Listener { tools_changed: tools_changed.clone() };
        // The newest protocol a server offers, else the older handshake: engines and outside services are on both.
        let lifecycle = ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::V_2026_07_28, ProtocolVersion::V_2025_11_25],
            legacy_version: Some(ProtocolVersion::V_2025_11_25),
        };
        let session = listener
            .serve_with_lifecycle(transport, lifecycle)
            .await
            .map_err(|e| UpstreamError::Connect { url: url.to_owned(), message: e.to_string() })?;
        let subscription = Self::subscribe(&session, &tools_changed)
            .await
            .map_err(|e| UpstreamError::Connect { url: url.to_owned(), message: format!("subscribing to tools/list_changed: {e}") })?;
        Ok(Self { session, tools_changed, subscription })
    }

    /// From 2026-07-28 a server sends `tools/list_changed` only to a client that asked for it, so ask, when the server says it sends it.
    async fn subscribe(
        session: &RunningService<RoleClient, Listener>,
        tools_changed: &Arc<Notify>,
    ) -> Result<Option<tokio::task::JoinHandle<()>>, rmcp::ServiceError> {
        let Some(info) = session.peer_info() else { return Ok(None) };
        let announces = info.capabilities.tools.as_ref().and_then(|t| t.list_changed).unwrap_or(false);
        if !announces || info.protocol_version < ProtocolVersion::V_2026_07_28 {
            return Ok(None);
        }
        let mut subscription = session.listen(SubscriptionFilter::builder().tools_list_changed().build()).await?;
        let tools_changed = tools_changed.clone();
        Ok(Some(tokio::spawn(async move {
            while let Ok(Some(_)) = subscription.next().await {
                tools_changed.notify_one();
            }
        })))
    }

    /// Every tool the server offers, all pages.
    pub async fn tools(&self) -> Result<Vec<Tool>, UpstreamError> {
        Ok(self.session.list_all_tools().await?)
    }

    /// Calls one tool by the server's own name for it. A tool that fails reports it in the result (`is_error`), not as an error here.
    pub async fn call(&self, tool: &str, arguments: Option<JsonObject>) -> Result<CallToolResult, UpstreamError> {
        let mut params = CallToolRequestParams::new(tool.to_owned());
        if let Some(arguments) = arguments {
            params = params.with_arguments(arguments);
        }
        Ok(self.session.call_tool(params).await?)
    }

    /// Resolves once the server says its tool list changed, so the caller can read it again.
    pub async fn tools_changed(&self) {
        self.tools_changed.notified().await;
    }

    pub async fn close(self) {
        if let Some(subscription) = self.subscription {
            subscription.abort();
        }
        let _ = self.session.cancel().await;
    }
}
