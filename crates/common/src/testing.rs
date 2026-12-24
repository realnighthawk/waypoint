//! An MCP engine to test against, served over streamable HTTP on a free port. It speaks 2026-07-28 or only the older protocol, and has
//! three tools: `headers` returns the request's headers as JSON, `change` adds a tool named `added` and announces that the list
//! changed, and `added` answers once it exists. Like many real servers, it announces a change on one session only: the calling
//! session on the older protocol, the latest subscription on the newer. It raises notices as an engine does (`events_pending`,
//! `events_ack`), and serves an app API at `/app/*` that answers with what it was sent.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use crate::contract::{EVENTS_ACK_TOOL, EVENTS_PENDING_TOOL, EngineEvent};
use rmcp::{
    ErrorData, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
        ServerCapabilities, ServerConfig, SubscriptionFilter, Tool,
    },
    service::{RequestContext, RoleServer, SubscriptionContext, SubscriptionSink},
    transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager},
};

#[derive(Clone)]
pub struct TestEngine {
    modern: bool,
    tools: Arc<Mutex<Vec<Tool>>>,
    /// The open `tools/list_changed` subscription, on a modern connection.
    subscription: Arc<Mutex<Option<SubscriptionSink>>>,
    /// Notices raised and not yet acknowledged.
    pending: Arc<Mutex<Vec<EngineEvent>>>,
}

fn tool(name: &'static str) -> Tool {
    Tool::new(name, format!("the {name} tool"), serde_json::Map::from_iter([("type".to_owned(), "object".into())]))
}

impl TestEngine {
    /// Serves a new engine and returns it with its MCP address.
    pub async fn serve(modern: bool) -> (Self, String) {
        let (engine, router) = Self::router(modern);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let address = listener.local_addr().expect("its address");
        tokio::spawn(async move { axum::serve(listener, router).await });
        (engine, format!("http://{address}/mcp"))
    }

    /// A new engine and a router serving it at `/mcp`, for a test to serve behind something of its own (a sign-in check, say).
    pub fn router(modern: bool) -> (Self, axum::Router) {
        let tools = vec![tool("headers"), tool("change"), tool(EVENTS_PENDING_TOOL), tool(EVENTS_ACK_TOOL)];
        let engine = Self { modern, tools: Arc::new(Mutex::new(tools)), subscription: Default::default(), pending: Default::default() };
        let factory = engine.clone();
        let service: StreamableHttpService<Self, LocalSessionManager> = StreamableHttpService::new(
            move || Ok(factory.clone()),
            Default::default(),
            StreamableHttpServerConfig::default().with_legacy_session_mode(true).with_sse_keep_alive(None),
        );
        (engine, axum::Router::new().route_service("/mcp", service).route("/app/{*rest}", axum::routing::any(echo)))
    }

    /// Raises a notice, as an engine does when something happens.
    pub fn raise(&self, event_id: &str, event_key: &str, detail: &str) {
        self.raise_notice(event_id, event_key, detail, None);
    }

    /// Raises a notice that carries something to show the person.
    pub fn raise_notice(&self, event_id: &str, event_key: &str, detail: &str, notice: Option<serde_json::Value>) {
        let event = EngineEvent { event_id: event_id.into(), event_key: event_key.into(), detail: detail.into(), notice };
        self.pending.lock().unwrap().push(event);
    }

    /// The notices not yet acknowledged.
    pub fn pending(&self) -> Vec<String> {
        self.pending.lock().unwrap().iter().map(|e| e.event_id.clone()).collect()
    }

    /// Whether a client has subscribed to `tools/list_changed`.
    pub fn subscribed(&self) -> bool {
        self.subscription.lock().unwrap().is_some()
    }
}

impl ServerHandler for TestEngine {
    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        if self.modern {
            Cow::Borrowed(&[ProtocolVersion::V_2026_07_28, ProtocolVersion::V_2025_11_25])
        } else {
            Cow::Borrowed(&[ProtocolVersion::V_2025_11_25])
        }
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().enable_tool_list_changed().build())
    }

    fn accepted_subscription_filter(&self, requested: &SubscriptionFilter) -> Option<SubscriptionFilter> {
        Some(requested.supported_by(&self.get_info().capabilities))
    }

    async fn listen(&self, context: SubscriptionContext) -> Result<(), ErrorData> {
        *self.subscription.lock().unwrap() = Some(context.sink().clone());
        context.cancelled().await;
        Ok(())
    }

    async fn list_tools(&self, _: Option<PaginatedRequestParams>, _: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.tools.lock().unwrap().clone()))
    }

    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let text = match request.name.as_ref() {
            "headers" => {
                let parts = context.extensions.get::<http::request::Parts>().expect("the HTTP request");
                let headers: BTreeMap<_, _> =
                    parts.headers.iter().map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_owned())).collect();
                serde_json::to_string(&headers).unwrap()
            }
            "change" => {
                self.tools.lock().unwrap().push(tool("added"));
                let sink = self.subscription.lock().unwrap().clone();
                let sent = match sink {
                    Some(sink) => sink.notify_tool_list_changed().await.map_err(|e| e.to_string()),
                    None => context.peer.notify_tool_list_changed().await.map_err(|e| e.to_string()),
                };
                sent.map_err(|e| ErrorData::internal_error(e, None))?;
                "announced".to_owned()
            }
            "added" if self.tools.lock().unwrap().iter().any(|t| t.name == "added") => "added".to_owned(),
            EVENTS_PENDING_TOOL => {
                let items = self.pending.lock().unwrap().clone();
                return Ok(CallToolResult::structured(serde_json::json!({ "items": items })).into());
            }
            EVENTS_ACK_TOOL => {
                let acked: Vec<String> = request
                    .arguments
                    .as_ref()
                    .and_then(|a| a.get("event_ids"))
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                self.pending.lock().unwrap().retain(|e| !acked.contains(&e.event_id));
                "acked".to_owned()
            }
            other => return Err(ErrorData::invalid_params(format!("no tool {other:?}"), None)),
        };
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]).into())
    }
}

/// The app API: answers with the method, path, query, body and headers it was sent.
async fn echo(request: axum::extract::Request) -> axum::Json<serde_json::Value> {
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap_or_default();
    let headers: BTreeMap<_, _> = parts.headers.iter().map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_owned())).collect();
    axum::Json(serde_json::json!({
        "method": parts.method.as_str(),
        "path": parts.uri.path(),
        "query": parts.uri.query(),
        "body": String::from_utf8_lossy(&body),
        "headers": headers,
    }))
}
