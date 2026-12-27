//! Notices from engines (scope row 11). A link drains the notices its connection has pending into the outbox and only then acknowledges them, so
//! a notice is never in neither place. The push to Tower takes them from the outbox and removes them once Tower has committed them.

use common::contract::{DeviceEvent, EngineEvent};
use sqlx::types::Json;

use crate::{adapter::Session, store::Db};

/// Moves what an engine has pending into the outbox, then acknowledges it. Returns how many it moved.
pub async fn drain(db: &Db, connection: &str, session: &dyn Session) -> anyhow::Result<usize> {
    let events = session.events().await?;
    if events.is_empty() {
        return Ok(0);
    }

    let mut tx = crate::store::writing(db).await?;
    for event in &events {
        sqlx::query(
            "INSERT INTO events_outbox (event_id, source, event_key, detail, notice) VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
        )
        .bind(&event.event_id)
        .bind(connection)
        .bind(&event.event_key)
        .bind(&event.detail)
        .bind(event.notice.as_ref().map(Json))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let ids: Vec<&str> = events.iter().map(|e| e.event_id.as_str()).collect();
    if let Err(e) = session.acknowledge(&ids).await {
        // Held safely already: the engine offers them again, and the outbox and Tower both ignore an event id they have seen.
        tracing::warn!(connection, error = %e, "acknowledging notices failed");
    }
    Ok(events.len())
}

#[derive(sqlx::FromRow)]
struct Outboxed {
    source: String,
    event_id: String,
    event_key: String,
    detail: String,
    notice: Option<Json<serde_json::Value>>,
}

/// The oldest notices waiting for Tower.
pub async fn oldest(db: &Db, limit: i64) -> sqlx::Result<Vec<DeviceEvent>> {
    let rows: Vec<Outboxed> = sqlx::query_as("SELECT source, event_id, event_key, detail, notice FROM events_outbox ORDER BY seq LIMIT $1")
        .bind(limit)
        .fetch_all(db)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| DeviceEvent {
            source: r.source,
            event: EngineEvent { event_id: r.event_id, event_key: r.event_key, detail: r.detail, notice: r.notice.map(|n| n.0) },
        })
        .collect())
}

/// Forgets notices Tower has committed.
pub async fn delivered(db: &Db, ids: &[String]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM events_outbox WHERE event_id IN (SELECT value FROM json_each($1))").bind(Json(ids)).execute(db).await?;
    Ok(())
}
