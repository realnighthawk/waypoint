//! Signing in to Tower, for a device on no network of Tower's: the person signs in through the browser, as an MCP client's would, and every link
//! carries their token. Which provider that is, Tower's address says (RFC 9728); the client is the one described at `CLIENT_PATH` beside it, or one
//! registered with the provider.

use std::sync::Arc;

use anyhow::Context;
use async_trait::async_trait;
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use common::link::{ACTIVITY_PATH, CLIENT_PATH, LINK_PATH, SIGNED_IN_PATH, WAKE_PATH};
use rmcp::transport::{
    AuthError, AuthorizationRequest, AuthorizationSession, CredentialStore, StoredCredentials,
    auth::{OAuthClientConfig, OAuthTokenResponse},
};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::{
    api::{ApiError, ApiResult},
    link::Signals,
    oauth::{NotSignedIn, SignIn, store_error},
    secrets::Sealer,
    store::Db,
};

const CLIENT_NAME: &str = "Waypoint";

/// This device's sign-in at one Tower.
pub struct Login {
    db: Db,
    sealer: Sealer,
    sign_in: Arc<SignIn>,
    tower: String,
    /// Where the browser returns the person to: the app's own scheme.
    redirect: String,
    /// The sign-in the person is in the middle of. A new one takes its place.
    pending: Mutex<Option<AuthorizationSession>>,
}

impl Login {
    pub fn new(db: Db, sealer: Sealer, sign_in: Arc<SignIn>, tower: &str, redirect: String) -> Self {
        Self { db, sealer, sign_in, tower: tower.trim_end_matches('/').to_owned(), redirect, pending: Mutex::default() }
    }

    fn resource(&self) -> String {
        format!("{}{LINK_PATH}", self.tower)
    }

    fn tokens(&self) -> Tokens {
        Tokens { db: self.db.clone(), sealer: self.sealer.clone(), tower: self.tower.clone() }
    }

    /// Where to send the person to sign in, and where the browser returns them: to the app, or to the Hub that began it (ADR 0009).
    pub async fn start(&self, back: Back) -> anyhow::Result<String> {
        let (manager, _) = self.sign_in.provider(&self.resource(), self.tokens()).await.context("finding where to sign in")?;
        let redirect = match back {
            Back::App => self.redirect.clone(),
            Back::Hub => format!("{}{SIGNED_IN_PATH}", self.tower),
        };
        let mut request = AuthorizationRequest::new(&redirect)
            .with_client_name(CLIENT_NAME)
            .with_application_type("native")
            .with_initial_scope_selection();
        if self.tower.starts_with("https://") {
            request = request.with_client_metadata_url(format!("{}{CLIENT_PATH}", self.tower));
        }
        let session = AuthorizationSession::new(manager, request).await.map_err(|(_, e)| e)?;
        let url = session.get_authorization_url().to_owned();
        *self.pending.lock().await = Some(session);
        Ok(url)
    }

    /// Takes the address the browser returned with, and stores the tokens its code is good for.
    pub async fn finish(&self, returned: &str) -> anyhow::Result<()> {
        let session = self.pending.lock().await.take().context("no sign-in was started")?;
        let tokens = session.handle_callback_url(returned).await?;
        sqlx::query("UPDATE tower_sign_ins SET account = $2 WHERE url = $1")
            .bind(&self.tower)
            .bind(email(&tokens))
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// The token to link with, renewed if it is about to run out. None if this device is not signed in here.
    pub(crate) async fn token(&self) -> Result<Option<String>, NotSignedIn> {
        let Some(stored) = self.tokens().load().await.map_err(anyhow::Error::from)? else { return Ok(None) };
        let (mut manager, _) = self.sign_in.provider(&self.resource(), self.tokens()).await.map_err(anyhow::Error::from)?;
        manager.configure_client(OAuthClientConfig::new(stored.client_id, &self.redirect)).map_err(anyhow::Error::from)?;
        match manager.get_access_token().await {
            Ok(token) => Ok(Some(token)),
            Err(AuthError::AuthorizationRequired) => Err(NotSignedIn::NeedsSignIn),
            Err(e) => Err(anyhow::Error::from(e).into()),
        }
    }

    /// The address that wakes this phone, for Tower to post to, from whoever fronts Tower and sends the app's notifications. `phone` is how to
    /// notify it, in their terms (JSON).
    pub async fn wake_address(&self, http: &reqwest::Client, phone: String) -> anyhow::Result<String> {
        self.address(http, WAKE_PATH, phone).await
    }

    /// The address that updates one of this phone's Live Activities, for Tower to post a session's sealed steps to (ADR 0007 decision 4),
    /// from the same front. `activity` is its push token, in their terms (JSON).
    pub async fn activity_address(&self, http: &reqwest::Client, activity: String) -> anyhow::Result<String> {
        self.address(http, ACTIVITY_PATH, activity).await
    }

    async fn address(&self, http: &reqwest::Client, path: &str, phone: String) -> anyhow::Result<String> {
        #[derive(serde::Deserialize)]
        struct Given {
            url: String,
        }
        let token = self.token().await?.context("sign in first")?;
        let request = http.post(format!("{}{path}", self.tower)).bearer_auth(token).header("content-type", "application/json");
        let answer = request.body(phone).send().await?.error_for_status()?;
        Ok(serde_json::from_slice::<Given>(&answer.bytes().await?)?.url)
    }

    /// What tells this install from the person's others.
    pub(crate) async fn key(&self) -> sqlx::Result<Option<String>> {
        sqlx::query_scalar("SELECT key FROM tower_sign_ins WHERE url = $1").bind(&self.tower).fetch_optional(&self.db).await
    }

    /// Whose sign-in it is, if there is one and it said.
    pub async fn account(&self) -> sqlx::Result<Option<String>> {
        let found = sqlx::query_scalar("SELECT account FROM tower_sign_ins WHERE url = $1 AND sealed IS NOT NULL");
        Ok(found.bind(&self.tower).fetch_optional(&self.db).await?.flatten())
    }

    /// How this device's sign-in stands, as the apps and the Hub show it.
    pub async fn stands(&self) -> anyhow::Result<Stands> {
        let signed_in = self.tokens().load().await?.is_some();
        let state = if signed_in {
            "signed-in"
        } else if self.pending.lock().await.is_some() {
            "signing-in"
        } else {
            "signed-out"
        };
        Ok(Stands { state, account: if signed_in { self.account().await? } else { None } })
    }

    /// Forgets the tokens. A link that is open stays until it is dropped.
    pub async fn sign_out(&self) -> anyhow::Result<()> {
        Ok(self.tokens().clear().await?)
    }

    /// The person removed this device: signed out, and another install from now on.
    pub(crate) async fn removed(&self) -> sqlx::Result<()> {
        sqlx::query("DELETE FROM tower_sign_ins WHERE url = $1").bind(&self.tower).execute(&self.db).await?;
        Ok(())
    }
}

/// Where the browser returns the person after they sign in.
#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Back {
    /// To the app on this device, at its own scheme.
    #[default]
    App,
    /// To the Hub, which signs this device in from elsewhere (ADR 0009).
    Hub,
}

/// How a device's sign-in stands.
#[derive(Debug, serde::Serialize)]
pub struct Stands {
    /// `signed-out`, `signing-in` or `signed-in`.
    pub state: &'static str,
    /// Who, once signed in, as their provider names them.
    pub account: Option<String>,
}

/// Signing in is this device's API (ADR 0009), the same for its app and for the Hub through Tower: `GET /api/sign-in` says how it stands,
/// `POST /api/sign-in` (`{"return": "hub"}` from the Hub) gives the address to open, `POST /api/sign-in/finish` takes what the browser
/// returned with and dials Tower, and `DELETE /api/sign-in` signs out. Mounted by a flavour that signs in.
pub fn routes(login: Arc<Login>, signals: Arc<Signals>) -> Router {
    Router::new()
        .route("/api/sign-in", get(stands).post(begin).delete(sign_out))
        .route("/api/sign-in/finish", post(finish))
        .with_state((login, signals))
}

type Signing = State<(Arc<Login>, Arc<Signals>)>;

async fn stands(State((login, _)): Signing) -> ApiResult<Json<Stands>> {
    Ok(Json(login.stands().await?))
}

#[derive(Debug, Default, serde::Deserialize)]
struct Begin {
    #[serde(default, rename = "return")]
    back: Back,
}

async fn begin(State((login, _)): Signing, body: axum::body::Bytes) -> ApiResult<Json<Value>> {
    let begin: Begin =
        if body.is_empty() { Begin::default() } else { serde_json::from_slice(&body).map_err(|e| ApiError::BadRequest(e.to_string()))? };
    Ok(Json(serde_json::json!({ "url": login.start(begin.back).await? })))
}

#[derive(Debug, serde::Deserialize)]
struct Returned {
    returned: String,
}

async fn finish(State((login, signals)): Signing, Json(back): Json<Returned>) -> ApiResult<StatusCode> {
    login.finish(&back.returned).await.map_err(|e| ApiError::BadRequest(format!("{e:#}")))?;
    signals.dial.notify_waiters();
    Ok(StatusCode::NO_CONTENT)
}

async fn sign_out(State((login, signals)): Signing) -> ApiResult<StatusCode> {
    // Tower is told first, over the link while it is open, so it stops listing and waking this device; unlinked, nothing is said.
    let left = signals.left.notified();
    tokio::pin!(left);
    left.as_mut().enable();
    signals.leaving.send_modify(|asked| *asked += 1);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), left).await;
    login.sign_out().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The address in the ID token. Not verified: it came from the provider itself, and is only shown.
fn email(tokens: &OAuthTokenResponse) -> Option<String> {
    let claims = tokens.extra_fields().0.get("id_token")?.as_str()?.split('.').nth(1)?.to_owned();
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).ok()?).ok()?;
    claims["email"].as_str().map(str::to_owned)
}

struct Tokens {
    db: Db,
    sealer: Sealer,
    tower: String,
}

impl Tokens {
    fn owner(&self) -> String {
        format!("tower:{}", self.tower)
    }
}

#[async_trait]
impl CredentialStore for Tokens {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        let sealed: Option<Option<Vec<u8>>> = sqlx::query_scalar("SELECT sealed FROM tower_sign_ins WHERE url = $1")
            .bind(&self.tower)
            .fetch_optional(&self.db)
            .await
            .map_err(store_error)?;
        let Some(sealed) = sealed.flatten() else { return Ok(None) };
        serde_json::from_slice(&self.sealer.open(&self.owner(), &sealed).map_err(store_error)?).map(Some).map_err(store_error)
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let sealed = self.sealer.seal(&self.owner(), &serde_json::to_vec(&credentials).map_err(store_error)?);
        sqlx::query("INSERT INTO tower_sign_ins (url, sealed) VALUES ($1, $2) ON CONFLICT (url) DO UPDATE SET sealed = $2")
            .bind(&self.tower)
            .bind(sealed)
            .execute(&self.db)
            .await
            .map_err(store_error)?;
        Ok(())
    }

    async fn clear(&self) -> Result<(), AuthError> {
        sqlx::query("UPDATE tower_sign_ins SET sealed = NULL, account = NULL WHERE url = $1")
            .bind(&self.tower)
            .execute(&self.db)
            .await
            .map_err(store_error)?;
        Ok(())
    }
}
