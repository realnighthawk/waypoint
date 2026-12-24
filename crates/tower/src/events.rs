//! The event log: notices committed once each, by event id, and kept for the retention window.

use common::contract::DeviceEvent;
use sqlx::{PgPool, types::Json};

pub async fn commit(db: &PgPool, device: &str, events: &[DeviceEvent]) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    // Commits take turns, so `seq` becomes visible in order and a consumer's cursor never skips a notice committed late.
    sqlx::query("SELECT pg_advisory_xact_lock(7231)").execute(&mut *tx).await?;
    for e in events {
        sqlx::query(
            "INSERT INTO events (event_id, device, source, event_key, detail, notice) VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (event_id) DO NOTHING",
        )
        .bind(&e.event.event_id)
        .bind(device)
        .bind(&e.source)
        .bind(&e.event.event_key)
        .bind(&e.event.detail)
        .bind(e.event.notice.as_ref().map(Json))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Forgets notices older than `days`.
pub async fn prune(db: &PgPool, days: u32) -> sqlx::Result<u64> {
    Ok(sqlx::query("DELETE FROM events WHERE received_at < now() - make_interval(days => $1)")
        .bind(i32::try_from(days).unwrap_or(i32::MAX))
        .execute(db)
        .await?
        .rows_affected())
}

/// A notice as consumers read it. `seq` is the cursor.
#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
pub struct Logged {
    pub seq: i64,
    pub event_id: String,
    pub device: String,
    pub source: String,
    pub event_key: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<Json<serde_json::Value>>,
    /// ISO 8601, UTC, as Postgres formats it.
    pub received_at: String,
}

/// The notices after `after`, oldest first.
pub async fn after(db: &PgPool, after: i64, limit: i64) -> sqlx::Result<Vec<Logged>> {
    sqlx::query_as(
        "SELECT seq, event_id, device, source, event_key, detail, notice, to_char(received_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS received_at
         FROM events WHERE seq > $1 ORDER BY seq LIMIT $2",
    )
    .bind(after)
    .bind(limit)
    .fetch_all(db)
    .await
}
