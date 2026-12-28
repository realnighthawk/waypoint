//! The services this device can connect (scope row 6): rows, managed through the API. A built-in engine registers its own when it is
//! deployed. Registering connects nothing: a service stays disconnected until the person connects it.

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
    api::{ApiError, ApiResult, AppState, send},
    store::Db,
};

/// The address of a connection the flavour's own adapter serves, `device:<name>`, where another connection has its server's URL.
pub const OWN: &str = "device:";

/// A connection the flavour's own adapter serves: a capability of an app's, or a service of a Pilot of your own.
pub struct Own {
    pub name: String,
    pub title: String,
    pub description: String,
}

/// Offers each of the flavour's own connections, at `device:<name>`, and connects it the first time. After that the person may have
/// disconnected it in the Hub, and it stays so.
pub async fn offer(app: &axum::Router, db: &Db, own: &[Own]) -> anyhow::Result<()> {
    for Own { name, title, description } in own {
        let new = get(db, name).await?.is_none();
        let service = json!({ "display_name": title, "description": description, "url": format!("{OWN}{name}"),
                              "auth": { "kind": "none" }, "tags": ["device"] });
        send(app, "PUT", &format!("/api/services/{name}"), service.to_string()).await?;
        if new {
            send(app, "POST", "/api/connections", json!({ "name": name }).to_string()).await?;
        }
    }
    Ok(())
}

/// How a service is signed in to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Auth {
    None,
    /// One secret sent as a header: an API key or a token.
    Header {
        header: String,
    },
    Oauth {
        #[serde(default)]
        grant: Grant,
        #[serde(default)]
        scopes: String,
        /// The provider accepts only loopback redirects, so the person finishes sign-in by pasting the final URL.
        #[serde(default)]
        loopback: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Grant {
    /// The person consents in a browser.
    #[default]
    AuthorizationCode,
    /// A machine client: the client id and secret are given when connecting, and there is no browser step.
    ClientCredentials,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Service {
    /// Taken from the path when registering.
    #[serde(default)]
    pub name: String,
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    pub url: String,
    #[sqlx(json)]
    pub auth: Auth,
    #[serde(default)]
    #[sqlx(json)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub caller_header: Option<String>,
    #[serde(default)]
    #[sqlx(json)]
    pub tags: Vec<String>,
    /// The service's own HTTP API, served to apps at `/apps/<name>/`. Only engines have one.
    #[serde(default)]
    pub app_url: Option<String>,
}

impl Service {
    fn check(&self) -> ApiResult<()> {
        check_connection_name(&self.name)?;
        if self.url.trim().is_empty() || self.display_name.trim().is_empty() {
            return Err(ApiError::BadRequest("display_name and url are required".into()));
        }
        if matches!(&self.auth, Auth::Header { header } if header.trim().is_empty()) {
            return Err(ApiError::BadRequest("a header service must name its header".into()));
        }
        Ok(())
    }
}

pub async fn get(db: &Db, name: &str) -> sqlx::Result<Option<Service>> {
    sqlx::query_as("SELECT name, display_name, description, url, auth, headers, caller_header, tags, app_url FROM services WHERE name = $1")
        .bind(name)
        .fetch_optional(db)
        .await
}

pub async fn list(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let items: Vec<Service> = sqlx::query_as(
        "SELECT name, display_name, description, url, auth, headers, caller_header, tags, app_url FROM services ORDER BY name",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "items": items })))
}

pub async fn put(State(state): State<AppState>, Path(name): Path<String>, Json(mut service): Json<Service>) -> ApiResult<Json<Service>> {
    service.name = name;
    service.check()?;
    sqlx::query(
        "INSERT INTO services (name, display_name, description, url, auth, headers, caller_header, tags, app_url)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (name) DO UPDATE SET display_name = $2, description = $3, url = $4, auth = $5, headers = $6,
             caller_header = $7, tags = $8, app_url = $9, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
    )
    .bind(&service.name)
    .bind(&service.display_name)
    .bind(&service.description)
    .bind(&service.url)
    .bind(SqlJson(&service.auth))
    .bind(SqlJson(&service.headers))
    .bind(&service.caller_header)
    .bind(SqlJson(&service.tags))
    .bind(&service.app_url)
    .execute(&state.db)
    .await?;
    state.signals.catalog.notify_one();
    Ok(Json(service))
}

pub async fn delete(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<StatusCode> {
    let gone = sqlx::query("DELETE FROM services WHERE name = $1").bind(&name).execute(&state.db).await?.rows_affected();
    if gone == 0 {
        return Err(ApiError::NotFound(format!("no service {name:?}")));
    }
    state.signals.catalog.notify_one();
    Ok(StatusCode::NO_CONTENT)
}
