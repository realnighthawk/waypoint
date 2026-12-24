//! The devices the tenant has, kept past their links (`devices`): a device added from a client waits until it first links; one that has
//! linked and is not linked now is offline. Only the record is kept; what a device serves comes with its link (`devices.rs`).

use serde::Serialize;
use sqlx::PgPool;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Record {
    pub id: String,
    pub kind: String,
    /// Not counting its link, which only Tower's memory knows: `offline` (it has linked before), `waiting` (added, not linked yet), or
    /// `expired` (added, and its key ran out first).
    pub status: String,
    /// When it last linked or unlinked, in seconds since the epoch.
    pub last_seen: Option<i64>,
    /// Until when a waiting device may first link, in seconds since the epoch.
    pub waits_until: Option<i64>,
}

/// What a device is, from its id, for one found by linking: the workspace's own `home`, a Raspberry Pi's `pi-…`, or a cloud device.
pub fn kind_of(id: &str) -> &'static str {
    if id == "home" {
        "home"
    } else if id.starts_with("pi-") {
        "pi"
    } else {
        "cloud"
    }
}

/// A device linked (or unlinked) now: found, or seen again, and no longer waiting. `kind` is what it says it is, if it does.
pub async fn seen(db: &PgPool, id: &str, kind: Option<&str>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO devices (id, kind, last_seen) VALUES ($1, $2, now())
         ON CONFLICT (id) DO UPDATE SET last_seen = now(), waits_until = NULL, kind = coalesce($3, devices.kind)",
    )
    .bind(id)
    .bind(kind.unwrap_or_else(|| kind_of(id)))
    .bind(kind)
    .execute(db)
    .await?;
    Ok(())
}

/// Binds a device id to the node linking as it, on its first identified link. False if the id is another node's, or the node another device's.
pub async fn bind(db: &PgPool, id: &str, peer: &str) -> sqlx::Result<bool> {
    let bound = sqlx::query(
        "INSERT INTO devices (id, kind, peer) VALUES ($1, $2, $3)
         ON CONFLICT (id) DO UPDATE SET peer = excluded.peer WHERE devices.peer IS NULL OR devices.peer = excluded.peer",
    )
    .bind(id)
    .bind(kind_of(id))
    .bind(peer)
    .execute(db)
    .await;
    match bound {
        Ok(done) => Ok(done.rows_affected() == 1),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(false),
        Err(e) => Err(e),
    }
}

/// A device added from a client, waiting `wait_secs` to first link. False if the id is taken.
pub async fn add(db: &PgPool, id: &str, kind: &str, wait_secs: i64) -> sqlx::Result<bool> {
    let added = sqlx::query(
        "INSERT INTO devices (id, kind, waits_until) VALUES ($1, $2, now() + make_interval(secs => $3)) ON CONFLICT (id) DO NOTHING",
    )
    .bind(id)
    .bind(kind)
    .bind(wait_secs as f64)
    .execute(db)
    .await?;
    Ok(added.rows_affected() == 1)
}

/// Forgets a device. False if there was none.
pub async fn forget(db: &PgPool, id: &str) -> sqlx::Result<bool> {
    Ok(sqlx::query("DELETE FROM devices WHERE id = $1").bind(id).execute(db).await?.rows_affected() == 1)
}

pub async fn all(db: &PgPool) -> sqlx::Result<Vec<Record>> {
    sqlx::query_as(
        "SELECT id, kind,
                CASE WHEN last_seen IS NOT NULL THEN 'offline' WHEN waits_until > now() THEN 'waiting' ELSE 'expired' END AS status,
                extract(epoch FROM last_seen)::bigint AS last_seen,
                extract(epoch FROM waits_until)::bigint AS waits_until
         FROM devices ORDER BY id",
    )
    .fetch_all(db)
    .await
}
