//! The devices the tenant has, kept past their links (`devices`): a device added from a client waits until it first links; one that has
//! linked and is not linked now is offline. Only the record is kept; what a device serves comes with its link (`devices.rs`).

use common::link::{Declaration, Offers};
use serde::Serialize;
use sqlx::{PgPool, types::Json};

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
         ON CONFLICT (id) DO UPDATE SET last_seen = now(), waits_until = NULL, signed_out_at = NULL, kind = coalesce($3, devices.kind)",
    )
    .bind(id)
    .bind(kind.unwrap_or_else(|| kind_of(id)))
    .bind(kind)
    .execute(db)
    .await?;
    Ok(())
}

/// How to wake a device, or that it can't be.
pub async fn wakes(db: &PgPool, id: &str, wake: Option<&str>) -> sqlx::Result<()> {
    sqlx::query("UPDATE devices SET wake = $2, declared = CASE WHEN $2 IS NULL THEN NULL ELSE declared END, offers = CASE WHEN $2 IS NULL THEN NULL ELSE offers END WHERE id = $1")
        .bind(id)
        .bind(wake)
        .execute(db)
        .await?;
    Ok(())
}

/// The person signed the device out (`Up::SignedOut`): it is shown so until it next links, and nothing of it is woken or listed meanwhile.
pub async fn signed_out(db: &PgPool, id: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE devices SET signed_out_at = now(), wake = NULL, declared = NULL, offers = NULL WHERE id = $1")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// What a device that can be woken serves and offers, for while it sleeps.
pub async fn keep(db: &PgPool, id: &str, declared: Option<&Declaration>, offers: Option<&Offers>) -> sqlx::Result<()> {
    sqlx::query("UPDATE devices SET declared = coalesce($2, declared), offers = coalesce($3, offers) WHERE id = $1 AND wake IS NOT NULL")
        .bind(id)
        .bind(declared.map(Json))
        .bind(offers.map(Json))
        .execute(db)
        .await?;
    Ok(())
}

/// The devices that can be woken, as they were when Tower last ran.
pub async fn sleeping(db: &PgPool) -> sqlx::Result<Vec<(String, String, Declaration, Offers)>> {
    let rows: Vec<(String, String, Json<Declaration>, Json<Offers>)> =
        sqlx::query_as("SELECT id, wake, declared, offers FROM devices WHERE wake IS NOT NULL AND declared IS NOT NULL AND offers IS NOT NULL ORDER BY added_at")
            .fetch_all(db)
            .await?;
    Ok(rows.into_iter().map(|(id, wake, declared, offers)| (id, wake, declared.0, offers.0)).collect())
}

/// A device's link ended. Not for one the person removed meanwhile.
pub async fn left(db: &PgPool, id: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE devices SET last_seen = now() WHERE id = $1").bind(id).execute(db).await?;
    Ok(())
}

/// What marks a `peer` as an install that links by the person's sign-in, not a node of a network.
const INSTALL: &str = "key:";

pub enum Install {
    /// And the name it had until now, if it was renamed.
    Bound {
        was: Option<String>,
    },
    Taken,
    Removed,
}

/// `bind` for an install, by its own key. The person may rename it: it takes its record along, if the new name is free.
pub async fn bind_install(db: &PgPool, id: &str, key: &str) -> sqlx::Result<Install> {
    let peer = format!("{INSTALL}{key}");
    let removed = sqlx::query_scalar("SELECT EXISTS (SELECT FROM removed_devices WHERE peer = $1)").bind(&peer).fetch_one(db).await?;
    if removed {
        return Ok(Install::Removed);
    }
    let was = sqlx::query_scalar("SELECT id FROM devices WHERE peer = $2 AND id <> $1").bind(id).bind(&peer).fetch_optional(db).await?;
    sqlx::query("UPDATE devices SET id = $1 WHERE peer = $2 AND id <> $1 AND NOT EXISTS (SELECT FROM devices WHERE id = $1)")
        .bind(id)
        .bind(&peer)
        .execute(db)
        .await?;
    Ok(if bind(db, id, &peer).await? { Install::Bound { was } } else { Install::Taken })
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

/// Forgets a device. False if there was none. An install is remembered as removed: its sign-in alone would bring it back.
pub async fn forget(db: &PgPool, id: &str) -> sqlx::Result<bool> {
    let peer: Option<Option<String>> =
        sqlx::query_scalar("DELETE FROM devices WHERE id = $1 RETURNING peer").bind(id).fetch_optional(db).await?;
    let Some(peer) = peer else { return Ok(false) };
    if let Some(install) = peer.filter(|p| p.starts_with(INSTALL)) {
        sqlx::query("INSERT INTO removed_devices (peer) VALUES ($1) ON CONFLICT DO NOTHING").bind(install).execute(db).await?;
    }
    Ok(true)
}

pub async fn all(db: &PgPool) -> sqlx::Result<Vec<Record>> {
    sqlx::query_as(
        "SELECT id, kind,
                CASE WHEN signed_out_at IS NOT NULL THEN 'signed-out' WHEN last_seen IS NOT NULL THEN 'offline'
                     WHEN waits_until > now() THEN 'waiting' ELSE 'expired' END AS status,
                extract(epoch FROM last_seen)::bigint AS last_seen,
                extract(epoch FROM waits_until)::bigint AS waits_until
         FROM devices ORDER BY id",
    )
    .fetch_all(db)
    .await
}
