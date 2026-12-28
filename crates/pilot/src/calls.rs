//! The call log (scope row 12): every tool call through `/mcp`, with the caller and the agent Tower vouched for, and who is using what.

use std::time::Duration;

use axum::{
    Json,
    extract::{Query, State},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as SqlJson;

use crate::{
    api::{ApiResult, AppState},
    person,
    store::Db,
};

/// How much of what a failed call said is kept: enough to see why, not whatever a service prints.
const ERROR_KEPT: usize = 300;
/// How many recent calls the usage shows per connection.
const RECENT: i64 = 5;

/// How a call ended.
pub enum Outcome {
    Ok,
    /// And what it said.
    Failed(String),
    /// A rule refused it, so it never ran.
    Denied,
    /// The person had stopped this device, so it never ran.
    Stopped,
}

pub async fn record(
    db: &Db,
    connection: &str,
    tool: &str,
    caller: Option<&str>,
    agent: Option<&str>,
    detail: Option<&str>,
    outcome: Outcome,
) {
    let saved = sqlx::query(
        "INSERT INTO tool_calls (connection, tool, caller, agent, ok, denied, error, detail) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(connection)
    .bind(tool)
    .bind(caller)
    .bind(agent)
    .bind(matches!(outcome, Outcome::Ok))
    .bind(matches!(outcome, Outcome::Denied | Outcome::Stopped))
    .bind(match outcome {
        Outcome::Failed(said) => Some(said.chars().take(ERROR_KEPT).collect::<String>()),
        Outcome::Stopped => Some("this device was stopped".to_owned()),
        _ => None,
    })
    .bind(detail)
    .execute(db)
    .await;
    if let Err(e) = saved {
        // The call itself happened; losing its line in the log must not fail it.
        tracing::error!(connection, tool, error = %e, "recording a tool call");
    }
}

/// Forgets calls older than `days`.
pub async fn prune(db: &Db, days: u32) -> sqlx::Result<u64> {
    Ok(sqlx::query("DELETE FROM tool_calls WHERE called_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-' || $1 || ' days')")
        .bind(days)
        .execute(db)
        .await?
        .rows_affected())
}

/// Prunes once a day, for as long as the process runs.
pub fn prune_daily(db: Db, days: u32) {
    tokio::spawn(async move {
        let mut daily = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
        loop {
            daily.tick().await;
            if let Err(e) = prune(&db, days).await {
                tracing::error!(error = %e, "pruning the call log");
            }
        }
    });
}

#[derive(Debug, Deserialize)]
pub struct Page {
    /// Calls before this one, by its `id`: the last of the page before.
    before: Option<i64>,
    limit: Option<i64>,
    connection: Option<String>,
    agent: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct Call {
    id: i64,
    at: String,
    /// `at`, in seconds since 1970.
    at_secs: f64,
    connection: String,
    tool: String,
    caller: Option<String>,
    agent: Option<String>,
    ok: bool,
    denied: bool,
    error: Option<String>,
    detail: Option<String>,
}

/// `GET /api/calls`: the log itself, newest first, a page at a time.
pub async fn list(State(state): State<AppState>, Query(page): Query<Page>) -> ApiResult<Json<Value>> {
    let calls: Vec<Call> = sqlx::query_as(
        "SELECT id, called_at AS at, (julianday(called_at) - 2440587.5) * 86400.0 AS at_secs, connection, tool, caller, agent, ok, denied,
                error, detail FROM tool_calls
         WHERE ($1 IS NULL OR id < $1) AND ($2 IS NULL OR connection = $2) AND ($3 IS NULL OR agent = $3) ORDER BY id DESC LIMIT $4",
    )
    .bind(page.before)
    .bind(page.connection)
    .bind(page.agent)
    .bind(page.limit.unwrap_or(100).clamp(1, 500))
    .fetch_all(&state.db)
    .await?;
    // With the words the person reads, the same on every device (ADR 0013).
    let items: Vec<Value> = calls
        .into_iter()
        .map(|call| {
            let said = person::call_words(
                &call.connection,
                &call.tool,
                call.agent.as_deref(),
                call.ok,
                call.denied,
                call.error.as_deref(),
                call.detail.as_deref(),
            );
            let mut item = json!(call);
            item["by"] = json!(said.by);
            item["outcome"] = json!(said.outcome);
            item["why"] = json!(said.why);
            item["sentence"] = json!(said.sentence);
            item
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

/// Per connection: how many calls, how many failed or were refused, when it was last used, by whom, and the latest few.
pub async fn usage(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    // `json()` around a subquery's list: SQLite forgets there that the text is JSON, and would quote it.
    let rows: Vec<SqlJson<Value>> = sqlx::query_scalar(
        "SELECT json_object(
             'connection', connection,
             'calls', count(*),
             'failures', count(*) FILTER (WHERE NOT ok AND NOT denied),
             'denied', count(*) FILTER (WHERE denied),
             'last_used', max(called_at),
             'callers', json_group_array(DISTINCT caller) FILTER (WHERE caller IS NOT NULL),
             'agents', json_group_array(DISTINCT agent) FILTER (WHERE agent IS NOT NULL),
             'recent', json((SELECT json_group_array(json_object('tool', tool, 'caller', caller, 'agent', agent, 'ok', json(iif(ok, 'true', 'false')),
                 'denied', json(iif(denied, 'true', 'false')), 'at', at)) FROM (
                 SELECT tool, caller, agent, ok, denied, called_at AS at FROM tool_calls r WHERE r.connection = c.connection
                 ORDER BY called_at DESC, id DESC LIMIT $1))))
         FROM tool_calls c GROUP BY connection ORDER BY connection",
    )
    .bind(RECENT)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "items": rows.into_iter().map(|v| v.0).collect::<Vec<_>>() })))
}
