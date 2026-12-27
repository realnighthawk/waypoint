//! The live sessions Tower carries, kept in its database (ADR 0007 decision 6): so a Tower that restarts still holds the sessions that were
//! open, and as the record of them ADR 0006 decision 3 asks of Tower. What Tower keeps is what was asked and what the device said: that it
//! accepted, and how it ended. No step or word that passed through a session is kept.

use common::link::Down;
use sqlx::{PgPool, types::Json};

/// A session asked for, as it was asked.
pub struct Asked<'a> {
    pub id: &'a str,
    pub device: &'a str,
    pub owner: &'a str,
    pub agent: Option<&'a str>,
    pub mode: &'a str,
    pub tool: Option<&'a str>,
    pub seconds: u32,
    pub ask: &'a Down,
}

pub async fn asked(db: &PgPool, a: Asked<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO sessions (id, device, owner, agent, mode, tool, seconds, ask) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(a.id)
    .bind(a.device)
    .bind(a.owner)
    .bind(a.agent)
    .bind(a.mode)
    .bind(a.tool)
    .bind(i32::try_from(a.seconds).unwrap_or(i32::MAX))
    .bind(Json(a.ask))
    .execute(db)
    .await?;
    Ok(())
}

/// The device said the person accepted it: the ask is answered, and is not offered again.
pub async fn accepted(db: &PgPool, id: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE sessions SET accepted_at = now(), ask = NULL WHERE id = $1 AND accepted_at IS NULL AND ended_at IS NULL")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// How the device said to reach the person with its steps while it sleeps (`Up::Carry`): kept while it is open, the latest said.
pub async fn carried(db: &PgPool, device: &str, id: &str, carry: &Carry) -> sqlx::Result<()> {
    sqlx::query("UPDATE sessions SET address = $3, key = $4 WHERE id = $1 AND device = $2 AND ended_at IS NULL")
        .bind(id)
        .bind(device)
        .bind(&carry.address)
        .bind(&carry.key)
        .execute(db)
        .await?;
    Ok(())
}

/// It ended, and how, as the device or the agent said. Said once: a later word of its end changes nothing. Its key goes with it.
pub async fn ended(db: &PgPool, id: &str, how: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE sessions SET ended_at = now(), ended = $2, ask = NULL, address = NULL, key = NULL WHERE id = $1 AND ended_at IS NULL",
    )
    .bind(id)
    .bind(how)
    .execute(db)
    .await?;
    Ok(())
}

/// A session still open when Tower starts.
#[derive(Debug, PartialEq)]
pub struct Open {
    pub id: String,
    pub device: String,
    pub owner: String,
    /// The ask, if the device has not answered it yet.
    pub ask: Option<Down>,
    /// How to reach the person with its steps while the device sleeps, if the device said.
    pub carry: Option<Carry>,
}

/// Where a session's steps go while its device sleeps, and the key they are sealed with, as the device said (`Up::Carry`).
#[derive(Debug, Clone, PartialEq)]
pub struct Carry {
    pub address: String,
    /// 32 bytes, base64.
    pub key: String,
}

/// What a session's end says when the time it was asked for ran out and its device did not say it ended: a device that is gone cannot.
pub const RAN_OUT: &str = "its time ran out";

/// Ends the sessions whose time ran out, by the seconds they were asked for, and gives their ids: nothing lasts longer than it was asked
/// for, an ask not answered included. Tower carries the device's own limit; it does not set one (ADR 0007 decision 1).
pub async fn ran_out(db: &PgPool) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "UPDATE sessions SET ended_at = now(), ended = $1, ask = NULL, address = NULL, key = NULL
         WHERE ended_at IS NULL AND coalesce(accepted_at, asked_at) + make_interval(secs => seconds) < now()
         RETURNING id",
    )
    .bind(RAN_OUT)
    .fetch_all(db)
    .await
}

/// The sessions open now, those whose time ran out meanwhile ended first.
pub async fn open(db: &PgPool) -> sqlx::Result<Vec<Open>> {
    ran_out(db).await?;
    type Row = (String, String, String, Option<Json<Down>>, Option<String>, Option<String>);
    let rows: Vec<Row> =
        sqlx::query_as("SELECT id, device, owner, ask, address, key FROM sessions WHERE ended_at IS NULL ORDER BY asked_at")
            .fetch_all(db)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, device, owner, ask, address, key)| Open {
            id,
            device,
            owner,
            ask: ask.map(|a| a.0),
            carry: address.zip(key).map(|(address, key)| Carry { address, key }),
        })
        .collect())
}
