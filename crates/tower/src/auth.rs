//! Who is calling (ADR 0003, 1): the layer in front of every `/hub/*` route but the two that carry no token by design. An identity adapter names
//! the caller, the block list may refuse it, and devices are told the person it verified. Tower's routing knows nothing of this.

use std::sync::Arc;

use anyhow::{bail, ensure};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
};
use common::contract::{AGENT_HEADER, CALLER_HEADER};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;

use crate::Tower;

/// Who a request is from, as the identity adapter verified it.
#[derive(Debug, Clone, PartialEq)]
pub struct Principal {
    pub person: String,
    /// The OAuth client acting for the person. None is the person, signed in to an app of ours.
    pub agent: Option<String>,
    /// The agent is one of our own workloads beside Tower, which also reads the engines' notices.
    pub workload: bool,
}

#[async_trait::async_trait]
pub trait CallerIdentity: Send + Sync {
    /// Who sent these headers. An error is a refusal, and says why.
    async fn identify(&self, headers: &HeaderMap) -> anyhow::Result<Principal>;
}

#[derive(Clone)]
pub struct Auth {
    /// Asked in turn; the first to know the caller names it.
    pub identities: Vec<Arc<dyn CallerIdentity>>,
    /// Off, a request that would be refused is only logged, and goes through as it came.
    pub enforce: bool,
}

pub async fn check(State(tower): State<Tower>, mut request: Request, next: Next) -> Response {
    // Only ever Tower's word, never the caller's.
    request.headers_mut().remove(AGENT_HEADER);
    let Some(auth) = &tower.auth else { return next.run(request).await };
    if let Err(why) = admit(&tower.db, auth, &mut request).await {
        let agent = request.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let (method, path, why) = (request.method(), request.uri().path(), format!("{why:#}"));
        tracing::warn!(enforced = auth.enforce, %method, path, user_agent = agent, why, "a caller was not accepted");
        if auth.enforce {
            let refused = (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")], Json(json!({ "error": "sign in first" })));
            return refused.into_response();
        }
    }
    if request.extensions().get::<Principal>().is_some_and(|p| !open_to(p, &request)) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "not available" }))).into_response();
    }
    next.run(request).await
}

/// An agent gets the tools it may use and nothing else: which devices, connections, rules and other agents there are is for the person.
fn open_to(who: &Principal, request: &Request) -> bool {
    if who.agent.is_none() {
        return true;
    }
    match request.uri().path() {
        "/hub/mcp" => true,
        "/hub/api/tools" => request.method().is_safe(),
        "/hub/events" | "/hub/events/stream" => who.workload && request.method().is_safe(),
        _ => false,
    }
}

pub(crate) async fn identify(auth: &Auth, headers: &HeaderMap) -> anyhow::Result<Principal> {
    let mut refusals = Vec::new();
    for identity in &auth.identities {
        match identity.identify(headers).await {
            Ok(principal) => return Ok(principal),
            Err(why) => refusals.push(format!("{why:#}")),
        }
    }
    refusals.dedup();
    bail!(refusals.join("; "))
}

async fn admit(db: &PgPool, auth: &Auth, request: &mut Request) -> anyhow::Result<()> {
    let principal = identify(auth, request.headers()).await?;
    let person = HeaderValue::from_str(&principal.person)?;
    // The token was for Tower: no device or engine sees it, only whom it named.
    request.headers_mut().remove(header::AUTHORIZATION);
    request.headers_mut().insert(CALLER_HEADER, person);
    request.extensions_mut().insert(principal.clone());
    if let Some(agent) = &principal.agent {
        request.headers_mut().insert(AGENT_HEADER, HeaderValue::from_str(agent)?);
        let blocked: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM blocked_agents WHERE id = $1)").bind(agent).fetch_one(db).await?;
        ensure!(!blocked, "the agent {agent:?} is blocked");
    }
    Ok(())
}

/// `/hub/api/blocks`: the agents refused, and `{"id", "blocked"}` to change one.
pub fn routes() -> Router<Tower> {
    Router::new().route("/hub/api/blocks", get(blocks).post(block))
}

#[derive(Deserialize)]
struct Block {
    id: String,
    blocked: bool,
}

async fn blocks(State(tower): State<Tower>) -> Response {
    match sqlx::query_scalar::<_, String>("SELECT id FROM blocked_agents ORDER BY id").fetch_all(&tower.db).await {
        Ok(ids) => Json(json!({ "items": ids })).into_response(),
        Err(e) => failed(e),
    }
}

async fn block(State(tower): State<Tower>, Json(change): Json<Block>) -> Response {
    let sql = if change.blocked {
        "INSERT INTO blocked_agents (id) VALUES ($1) ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM blocked_agents WHERE id = $1"
    };
    match sqlx::query(sql).bind(&change.id).execute(&tower.db).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed(e),
    }
}

fn failed(e: sqlx::Error) -> Response {
    tracing::error!(error = %e, "the block list");
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "internal error" }))).into_response()
}
