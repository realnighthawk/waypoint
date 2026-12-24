//! What this device is connected to (scope row 5), and each connection's sealed secrets (row 9).

use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use common::contract::check_connection_name;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as SqlJson;

use crate::{
    api::{ApiError, ApiResult, AppState},
    secrets::Sealer,
    services::{self, Auth, Grant},
    store::Db,
};

/// What a connection keeps sealed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secrets {
    /// Secret headers sent with every call (an API key, a bearer token).
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// The OAuth client, for a provider without dynamic registration or a client-credentials grant.
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    /// Set when Pilot registered the client itself (or named its metadata document), to the redirect it was registered for. A client
    /// the person gave has none. A registration for another redirect is redone.
    #[serde(default)]
    pub registered_for: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct Row {
    name: String,
    url: String,
    #[sqlx(json)]
    auth: Auth,
    #[sqlx(json)]
    headers: BTreeMap<String, String>,
    caller_header: Option<String>,
    secrets: Vec<u8>,
    icon: Option<String>,
}

async fn row(db: &Db, name: &str) -> sqlx::Result<Option<Row>> {
    sqlx::query_as("SELECT name, url, auth, headers, caller_header, secrets, icon FROM connections WHERE name = $1")
        .bind(name)
        .fetch_optional(db)
        .await
}

fn open(sealer: &Sealer, row: &Row) -> anyhow::Result<Secrets> {
    Ok(serde_json::from_slice(&sealer.open(&row.name, &row.secrets)?)?)
}

/// A connection's secrets, opened. None when there is no such connection.
pub async fn secrets(db: &Db, sealer: &Sealer, name: &str) -> anyhow::Result<Option<Secrets>> {
    row(db, name).await?.map(|r| open(sealer, &r)).transpose()
}

async fn upsert(db: &Db, sealer: &Sealer, row: &Row, secrets: &Secrets) -> sqlx::Result<()> {
    let sealed = sealer.seal(&row.name, &serde_json::to_vec(secrets).expect("secrets serialize"));
    sqlx::query(
        "INSERT INTO connections (name, url, auth, headers, caller_header, secrets, icon) VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (name) DO UPDATE SET url = $2, auth = $3, headers = $4, caller_header = $5, secrets = $6, icon = $7, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
    )
    .bind(&row.name)
    .bind(&row.url)
    .bind(SqlJson(&row.auth))
    .bind(SqlJson(&row.headers))
    .bind(&row.caller_header)
    .bind(sealed)
    .bind(&row.icon)
    .execute(db)
    .await?;
    Ok(())
}

/// Where a connection's link is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Opening its link.
    Connecting,
    /// Linked, with its tools read.
    Available,
    /// Its service cannot be reached or refused; `last_error` says why. The link keeps retrying.
    Unavailable,
    /// Waiting for the person to sign in.
    NeedsSignIn,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Available => "available",
            Self::Unavailable => "unavailable",
            Self::NeedsSignIn => "needs_sign_in",
        }
    }
}

pub async fn set_status(db: &Db, name: &str, status: Status, error: Option<&str>) -> sqlx::Result<()> {
    sqlx::query("UPDATE connections SET status = $2, last_error = $3 WHERE name = $1")
        .bind(name)
        .bind(status.as_str())
        .bind(error)
        .execute(db)
        .await?;
    Ok(())
}

/// Everything needed to reach a connection's service: where, how it signs in, and every header it is always sent.
#[derive(Debug, Clone)]
pub struct Target {
    pub url: String,
    pub auth: Auth,
    pub headers: BTreeMap<String, String>,
    pub caller_header: Option<String>,
}

pub async fn target(db: &Db, sealer: &Sealer, name: &str) -> anyhow::Result<Option<Target>> {
    Ok(load(db, sealer, name).await?.map(|(target, _)| target))
}

/// A connection's target and its secrets.
pub async fn load(db: &Db, sealer: &Sealer, name: &str) -> anyhow::Result<Option<(Target, Secrets)>> {
    let Some(row) = row(db, name).await? else { return Ok(None) };
    let secrets = open(sealer, &row)?;
    let mut headers = row.headers.clone();
    headers.extend(secrets.headers.clone());
    Ok(Some((Target { url: row.url, auth: row.auth, headers, caller_header: row.caller_header }, secrets)))
}

pub async fn save_secrets(db: &Db, sealer: &Sealer, name: &str, secrets: &Secrets) -> anyhow::Result<()> {
    let sealed = sealer.seal(name, &serde_json::to_vec(secrets)?);
    sqlx::query("UPDATE connections SET secrets = $2, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE name = $1")
        .bind(name)
        .bind(sealed)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn names(db: &Db) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT name FROM connections").fetch_all(db).await
}

/// A connection as listed: never its secrets.
#[derive(Debug, Serialize, sqlx::FromRow)]
struct Listed {
    name: String,
    display_name: String,
    url: String,
    #[sqlx(json)]
    auth: Auth,
    description: String,
    #[sqlx(json)]
    tags: Vec<String>,
    status: String,
    last_error: Option<String>,
    icon: Option<String>,
    enabled: bool,
}

pub async fn list(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let items: Vec<Listed> = sqlx::query_as(
        "SELECT c.name, coalesce(s.display_name, c.name) AS display_name, c.url, c.auth,
                coalesce(s.description, '') AS description, coalesce(s.tags, '[]') AS tags, c.status, c.last_error, c.icon, c.enabled
         FROM connections c LEFT JOIN services s ON s.name = c.name ORDER BY c.name",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "items": items })))
}

/// A request to connect, or to update a connection. Only what is sent changes: a secret already stored is kept unless replaced.
#[derive(Debug, Deserialize)]
pub struct Connect {
    pub name: String,
    /// For a connection not made from a service; otherwise the service's.
    pub url: Option<String>,
    pub auth: Option<Auth>,
    /// The secret for a header service. Sent as `Bearer <token>` when the header is `Authorization`.
    pub token: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    /// The icon clients draw for it, by name from their shared set; empty clears it.
    pub icon: Option<String>,
}

pub async fn connect(State(state): State<AppState>, Json(req): Json<Connect>) -> ApiResult<Json<Value>> {
    check_connection_name(&req.name)?;
    let existing = row(&state.db, &req.name).await?;
    let service = services::get(&state.db, &req.name).await?;

    let mut secrets = existing.as_ref().map(|r| open(&state.sealer, r)).transpose()?.unwrap_or_default();
    let mut row = match (existing, &service) {
        (Some(row), _) => row,
        (None, Some(service)) => Row {
            name: service.name.clone(),
            url: service.url.clone(),
            auth: service.auth.clone(),
            headers: service.headers.clone(),
            caller_header: service.caller_header.clone(),
            secrets: Vec::new(),
            icon: None,
        },
        (None, None) => Row {
            name: req.name.clone(),
            url: String::new(),
            auth: Auth::None,
            headers: BTreeMap::new(),
            caller_header: None,
            secrets: Vec::new(),
            icon: None,
        },
    };
    if let Some(url) = req.url {
        row.url = url;
    }
    if let Some(auth) = req.auth {
        row.auth = auth;
    }
    if let Some(icon) = req.icon {
        if !icon.is_empty() && check_connection_name(&icon).is_err() {
            return Err(ApiError::BadRequest(format!("{icon:?} is not an icon name")));
        }
        row.icon = Some(icon).filter(|i| !i.is_empty());
    }
    if row.url.trim().is_empty() {
        return Err(ApiError::BadRequest(format!("{:?} is not a known service, so url and auth are required", req.name)));
    }

    secrets.headers.extend(req.headers);
    if let Some(token) = req.token {
        let Auth::Header { header } = &row.auth else {
            return Err(ApiError::BadRequest("a token is only for a service signed in to with a header".into()));
        };
        let value = if header.eq_ignore_ascii_case("authorization") { format!("Bearer {token}") } else { token };
        secrets.headers.insert(header.clone(), value);
    }
    if req.client_id.is_some() {
        secrets.client_id = req.client_id;
        secrets.registered_for = None;
    }
    if req.client_secret.is_some() {
        secrets.client_secret = req.client_secret;
    }

    match &row.auth {
        Auth::Header { header } if !secrets.headers.keys().any(|k| k.eq_ignore_ascii_case(header)) => {
            return Err(ApiError::BadRequest("a token is required for this connection".into()));
        }
        Auth::Oauth { grant: Grant::ClientCredentials, .. } if secrets.client_id.is_none() || secrets.client_secret.is_none() => {
            return Err(ApiError::BadRequest("client_id and client_secret are required for this connection".into()));
        }
        _ => {}
    }

    upsert(&state.db, &state.sealer, &row, &secrets).await?;
    state.links.start(&row.name).await?;
    Ok(Json(json!({ "name": row.name, "url": row.url, "auth": row.auth })))
}

#[derive(Debug, Deserialize)]
pub struct Switch {
    enabled: bool,
}

/// `PATCH /api/connections/{name}`: switches a connection off, tools and all, or on again.
pub async fn switch(State(state): State<AppState>, Path(name): Path<String>, Json(to): Json<Switch>) -> ApiResult<StatusCode> {
    let found = sqlx::query("UPDATE connections SET enabled = $2 WHERE name = $1").bind(&name).bind(to.enabled).execute(&state.db).await?;
    if found.rows_affected() == 0 {
        return Err(ApiError::NotFound(format!("no connection {name:?}")));
    }
    state.signals.catalog.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

pub async fn disconnect(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<StatusCode> {
    let gone = sqlx::query("DELETE FROM connections WHERE name = $1").bind(&name).execute(&state.db).await?.rows_affected();
    if gone == 0 {
        return Err(ApiError::NotFound(format!("no connection {name:?}")));
    }
    state.links.stop(&name);
    state.signals.catalog.notify_one();
    Ok(StatusCode::NO_CONTENT)
}
