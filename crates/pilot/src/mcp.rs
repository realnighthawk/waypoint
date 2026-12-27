//! `/mcp` (scope row 1): every tool agents may use on this device, named `<connection>__<tool>`, read from the store on every request so a
//! change shows at once. A call is passed to the connection's service with its credentials; the service validates the arguments.

use rmcp::{
    ErrorData, ServerHandler,
    model::{CallToolRequestParams, CallToolResponse, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig},
    service::{RequestContext, RoleServer},
    transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager},
};

use crate::{api::AppState, tools};

#[derive(Clone)]
pub struct Catalog {
    state: AppState,
}

pub fn service(state: AppState) -> StreamableHttpService<Catalog, LocalSessionManager> {
    StreamableHttpService::new(
        move || Ok(Catalog { state: state.clone() }),
        Default::default(),
        // As Tower's: a device is reached by whatever name or address its network gives it.
        StreamableHttpServerConfig::default().with_json_response(true).disable_allowed_hosts(),
    )
}

fn internal(e: impl std::fmt::Display) -> ErrorData {
    ErrorData::internal_error(e.to_string(), None)
}

fn headers(context: &RequestContext<RoleServer>) -> http::HeaderMap {
    context.extensions.get::<http::request::Parts>().map(|parts| parts.headers.clone()).unwrap_or_default()
}

impl ServerHandler for Catalog {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(
            tools::offered_named(&self.state, &headers(&context), tools::Naming::Connection).await.map_err(internal)?,
        ))
    }

    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        match tools::call(&self.state, &request.name, request.arguments, &headers(&context)).await {
            Ok(result) => Ok(result.into()),
            Err(tools::CallFailure::Invalid(e)) => Err(ErrorData::invalid_params(e, None)),
            Err(e) => Err(internal(e)),
        }
    }
}
