//! What each agent may do on this device (ADR 0003, 3): rules that allow or deny an agent a connection or one of its tools. The most specific
//! rule decides: one naming the agent before one for any agent, then one naming the tool before one for the whole connection. With no rule, a
//! call is allowed. The person themselves is not an agent, and is not held to rules.
//!
//! casbin decides; the rules are this Pilot's own rows (`rules`), given to it in that order, so the first that matches wins.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use casbin::{CoreApi, DefaultModel, Enforcer, MemoryAdapter, MgmtApi};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::RwLock;

use crate::{
    api::{ApiError, ApiResult, AppState},
    store::Db,
};

const ANY: &str = "*";
const MODEL: &str = r#"
[request_definition]
r = agent, connection, tool
[policy_definition]
p = agent, connection, tool, eft
[policy_effect]
e = priority(p.eft) || deny
[matchers]
m = (p.agent == "*" || p.agent == r.agent) && (p.connection == "*" || p.connection == r.connection) && (p.tool == "*" || p.tool == r.tool)
"#;

/// The rules as casbin holds them, read from the store when first needed and again after a change.
#[derive(Default)]
pub struct Policy(RwLock<Option<Arc<Enforcer>>>);

impl Policy {
    /// The rules now, to ask about any number of tools.
    pub async fn rules(&self, db: &Db) -> anyhow::Result<Arc<Enforcer>> {
        if let Some(loaded) = &*self.0.read().await {
            return Ok(loaded.clone());
        }
        // Held while reading, so a change made meanwhile is not lost: it waits, then clears what is stored here.
        let mut slot = self.0.write().await;
        let mut enforcer = Enforcer::new(DefaultModel::from_str(MODEL).await?, MemoryAdapter::default()).await?;
        let mut rows = sqlx::query_as::<_, (String, String, String, String)>(
            "SELECT agent, connection, tool, effect FROM rules ORDER BY agent = '*', tool = '*', agent, connection, tool",
        )
        .fetch_all(db)
        .await?;
        rows.push((ANY.into(), ANY.into(), ANY.into(), "allow".into()));
        enforcer.add_policies(rows.into_iter().map(|(a, c, t, e)| vec![a, c, t, e]).collect()).await?;
        Ok(slot.insert(Arc::new(enforcer)).clone())
    }

    async fn changed(&self) {
        *self.0.write().await = None;
    }
}

/// Whether `agent` may use the tool. None is the person themselves.
pub fn allows(rules: &Enforcer, agent: Option<&str>, connection: &str, tool: &str) -> anyhow::Result<bool> {
    let Some(agent) = agent else { return Ok(true) };
    Ok(rules.enforce((agent, connection, tool))?)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Effect {
    Allow,
    Deny,
}

#[derive(Debug, Deserialize)]
pub struct Change {
    /// The agent's id as the call log names it, or `*`.
    agent: String,
    connection: String,
    /// A tool by its service's own name, or `*`.
    tool: String,
    /// Null removes the rule.
    effect: Option<Effect>,
}

/// `GET /api/rules`, the ones that decide first at the top.
pub async fn list(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let rows: Vec<(String, String, String, String)> =
        sqlx::query_as("SELECT agent, connection, tool, effect FROM rules ORDER BY agent = '*', tool = '*', agent, connection, tool")
            .fetch_all(&state.db)
            .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(agent, connection, tool, effect)| json!({ "agent": agent, "connection": connection, "tool": tool, "effect": effect }))
        .collect();
    Ok(Json(json!({ "items": items })))
}

/// `POST /api/rules`: sets one rule, or removes it. It holds from the next call.
pub async fn change(State(state): State<AppState>, Json(change): Json<Change>) -> ApiResult<StatusCode> {
    // `*` is the whole connection, not every connection: an agent refused everywhere is blocked at Tower.
    common::contract::check_connection_name(&change.connection)?;
    if change.agent.is_empty() || change.tool.is_empty() {
        return Err(ApiError::BadRequest("agent and tool are an id, or * for any".into()));
    }
    let query = match change.effect {
        Some(effect) => sqlx::query(
            "INSERT INTO rules (agent, connection, tool, effect) VALUES ($1, $2, $3, $4)
             ON CONFLICT (agent, connection, tool) DO UPDATE SET effect = excluded.effect",
        )
        .bind(&change.agent)
        .bind(&change.connection)
        .bind(&change.tool)
        .bind(match effect {
            Effect::Allow => "allow",
            Effect::Deny => "deny",
        }),
        None => sqlx::query("DELETE FROM rules WHERE agent = $1 AND connection = $2 AND tool = $3")
            .bind(&change.agent)
            .bind(&change.connection)
            .bind(&change.tool),
    };
    query.execute(&state.db).await?;
    state.policy.changed().await;
    state.signals.catalog.notify_one();
    Ok(StatusCode::NO_CONTENT)
}
