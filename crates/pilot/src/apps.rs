//! `/apps/<service>/*` (scope row 16): a service's own HTTP API, for the apps, streamed through to it. The caller Tower vouched for goes
//! to a service that asked to be told, in its own header.

use axum::{
    extract::{Path, Request, State},
    http::{HeaderName, HeaderValue},
    response::Response,
};
use common::contract::CALLER_HEADER;

use crate::api::{ApiError, ApiResult, AppState};

pub async fn root(state: State<AppState>, Path(service): Path<String>, request: Request) -> ApiResult<Response> {
    forward(state, Path((service, String::new())), request).await
}

pub async fn forward(
    State(state): State<AppState>,
    Path((service, rest)): Path<(String, String)>,
    request: Request,
) -> ApiResult<Response> {
    let found: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT app_url, caller_header FROM services WHERE name = $1").bind(&service).fetch_optional(&state.db).await?;
    let Some((Some(app_url), caller_header)) = found else {
        return Err(ApiError::NotFound(format!("no app {service:?} on this device")));
    };
    let mut target = format!("{}/{rest}", app_url.trim_end_matches('/'));
    if let Some(query) = request.uri().query() {
        target = format!("{target}?{query}");
    }
    let caller = request.headers().get(CALLER_HEADER).cloned();
    let mut set: Vec<(HeaderName, HeaderValue)> = Vec::new();
    if let (Some(header), Some(caller)) = (caller_header, caller) {
        let header = HeaderName::try_from(header).map_err(|e| ApiError::Internal(e.into()))?;
        set.push((header, caller));
    }
    common::proxy::forward(&state.http, &target, request, &set)
        .await
        .map_err(|e| ApiError::BadGateway(format!("{service} did not answer: {e}")))
}
