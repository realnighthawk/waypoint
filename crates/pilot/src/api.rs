//! Pilot's HTTP surface: shared state, the error every handler returns, and the router.

use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, get, post, put},
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

use object_store::ObjectStore;
use tower::ServiceExt;

use crate::{
    activity::Activity, adapter::Adapter, apps, calls, connections, icons, link::Signals, links::Links, mcp, oauth, oauth::SignIn, policy,
    secrets::Sealer, services, sessions, sessions::Sessions, store::Db, tools,
};

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub sealer: Sealer,
    pub links: Arc<Links>,
    pub sign_in: Arc<SignIn>,
    pub signals: Arc<Signals>,
    /// What agents may do.
    pub policy: Arc<policy::Policy>,
    /// What they are doing now, and the person's stop.
    pub activity: Arc<Activity>,
    /// What it is following for someone now (ADR 0006). One at a time.
    pub sessions: Arc<Sessions>,
    /// For the app proxy and the pushes to Tower.
    pub http: reqwest::Client,
    /// Where icons are kept.
    pub icons: Arc<dyn ObjectStore>,
}

/// What a flavour gives the core besides its database and key.
pub struct Options {
    /// What brings tools in.
    pub adapter: Arc<dyn Adapter>,
    /// How often an engine that raises notices is asked for them.
    pub events_poll: Duration,
    /// Where icons are kept.
    pub icons: Arc<dyn ObjectStore>,
}

impl AppState {
    pub fn new(db: Db, sealer: Sealer, sign_in: Arc<SignIn>, options: Options) -> Self {
        let signals = Arc::new(Signals::default());
        let links = Arc::new(Links::new(db.clone(), sealer.clone(), signals.clone(), options.adapter, options.events_poll));
        Self {
            db,
            sealer,
            links,
            sign_in,
            signals,
            policy: Arc::default(),
            activity: Arc::default(),
            sessions: Arc::default(),
            http: reqwest::Client::new(),
            icons: options.icons,
        }
    }
}

/// Asks this Pilot's own API, as the Hub does through Tower, and gives the answer's body; an error says what the API said was wrong.
pub async fn send(app: &Router, method: &str, path: &str, body: String) -> anyhow::Result<String> {
    let request = Request::builder().method(method).uri(path).header("content-type", "application/json");
    let answer = app.clone().oneshot(request.body(Body::from(body))?).await?;
    let status = answer.status();
    let body = axum::body::to_bytes(answer.into_body(), 16 * 1024 * 1024).await?;
    let body = String::from_utf8(body.to_vec())?;
    if !status.is_success() {
        let said = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|b| b["error"].as_str().map(str::to_owned));
        anyhow::bail!(said.unwrap_or_else(|| format!("{method} {path}: {status}")));
    }
    Ok(body)
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/services", get(services::list))
        .route("/api/services/{name}", put(services::put).delete(services::delete))
        .route("/api/connections", get(connections::list).post(connections::connect))
        .route("/api/connections/{name}", axum::routing::delete(connections::disconnect).patch(connections::switch))
        .route("/api/tools", get(tools::list))
        .route(common::contract::OFFERED_TOOLS_PATH, get(tools::offered_route))
        .route(common::contract::CALL_TOOL_PATH, axum::routing::post(tools::call_route))
        .route("/api/tool-switches", axum::routing::post(tools::switch))
        .route("/api/tower", axum::routing::delete(forget_tower))
        .route("/api/rules", get(policy::list).post(policy::change))
        .route("/api/sessions", get(sessions::list))
        .route("/api/sessions/accept", post(sessions::accept))
        .route("/api/sessions/stop", post(sessions::stop))
        .route("/api/sessions/carry", post(sessions::carry))
        .route("/api/sessions/{id}/media/{seq}", get(sessions::media))
        .route("/api/usage", get(calls::usage))
        .route("/api/calls", get(calls::list))
        .route("/api/icons", get(icons::list))
        .route("/api/icons/{name}", get(icons::get).put(icons::put).layer(axum::extract::DefaultBodyLimit::max(icons::MAX_BYTES)))
        .route("/apps/{service}", any(apps::root))
        .route("/apps/{service}/", any(apps::root))
        .route("/apps/{service}/{*rest}", any(apps::forward))
        .route("/oauth/client-metadata.json", get(oauth::client_metadata))
        .route("/oauth/{connection}/start", get(oauth::start))
        .route("/oauth/{connection}/callback", get(oauth::callback))
        .route("/oauth/{connection}/complete", get(oauth::complete))
        .route_service("/mcp", mcp::service(state.clone()))
        .with_state(state)
}

/// `DELETE /api/tower`: trust the next Tower that answers (`link::trust_anew`). Tower does not route here; only the device's own person reaches it.
async fn forget_tower(axum::extract::State(state): axum::extract::State<AppState>) -> ApiResult<StatusCode> {
    crate::link::trust_anew(&state).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    BadGateway(String),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        Self::Internal(e.into())
    }
}

impl From<common::contract::ToolNameError> for ApiError {
    fn from(e: common::contract::ToolNameError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::BadGateway(_) => StatusCode::BAD_GATEWAY,
            Self::Internal(e) => {
                tracing::error!(error = %format!("{e:#}"), "request failed");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        let message = if status == StatusCode::INTERNAL_SERVER_ERROR { "internal error".to_owned() } else { self.to_string() };
        (status, Json(json!({ "error": message }))).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
