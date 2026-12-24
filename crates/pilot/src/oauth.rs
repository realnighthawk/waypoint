//! Signing in to a service with OAuth (scope rows 8 and 8b), on the MCP SDK's client.
//!
//! The person opens `/oauth/<connection>/start` and is sent to the provider. The provider returns them to
//! `/oauth/<connection>/callback`, or, for a provider that accepts only loopback redirects, to a dead loopback page whose address the
//! person pastes into `/oauth/<connection>/complete`. Either way the code is exchanged for tokens, stored sealed, and the link opens.
//!
//! The client Pilot signs in as is, in order: the one given when connecting; Pilot's metadata document, when the provider accepts one
//! (CIMD); or one Pilot registers with the provider (DCR), kept for next time. A machine client (client credentials) needs no browser:
//! its link gets a token itself.

use async_trait::async_trait;
use axum::{
    Json,
    extract::{Path, Query, State},
    response::{Html, IntoResponse, Redirect, Response},
};
use rmcp::transport::{
    AuthError, AuthorizationManager, AuthorizationRequest, AuthorizationSession, ClientCredentialsConfig, CredentialStore, StateStore,
    StoredAuthorizationState, StoredCredentials, auth::OAuthClientConfig,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    api::{ApiError, ApiResult, AppState},
    connections::{self, Secrets},
    secrets::Sealer,
    services::{Auth, Grant},
    store::Db,
};

/// What Pilot calls itself to providers.
const CLIENT_NAME: &str = "Waypoint Pilot";

/// Why a link could not get a usable token.
#[derive(Debug, thiserror::Error)]
pub enum NotSignedIn {
    #[error("the person must sign in")]
    NeedsSignIn,
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

pub struct SignIn {
    db: Db,
    sealer: Sealer,
    /// Where the person's browser reaches Pilot, for redirects: `PILOT_BASE_URL`.
    base_url: Option<String>,
}

/// One connection's OAuth settings, from its auth and its secrets.
struct Plan {
    url: String,
    grant: Grant,
    scopes: Vec<String>,
    redirect_uri: String,
    secrets: Secrets,
}

impl SignIn {
    pub fn new(db: Db, sealer: Sealer, base_url: Option<String>) -> Self {
        Self { db, sealer, base_url: base_url.map(|b| b.trim_end_matches('/').to_owned()) }
    }

    fn base(&self) -> ApiResult<&str> {
        self.base_url.as_deref().ok_or_else(|| ApiError::BadRequest("PILOT_BASE_URL is not set, so no sign-in can return here".into()))
    }

    fn metadata_url(&self) -> ApiResult<String> {
        Ok(format!("{}/oauth/client-metadata.json", self.base()?))
    }

    async fn plan(&self, connection: &str) -> ApiResult<Plan> {
        let (target, secrets) = connections::load(&self.db, &self.sealer, connection)
            .await?
            .ok_or_else(|| ApiError::NotFound(format!("no connection {connection:?}")))?;
        let Auth::Oauth { grant, scopes, loopback } = target.auth else {
            return Err(ApiError::BadRequest(format!("{connection:?} does not sign in with OAuth")));
        };
        let redirect_uri = if loopback {
            format!("http://127.0.0.1/oauth/{connection}/callback")
        } else {
            format!("{}/oauth/{connection}/callback", self.base()?)
        };
        Ok(Plan { url: target.url, grant, scopes: scopes.split_whitespace().map(str::to_owned).collect(), redirect_uri, secrets })
    }

    /// A manager for the provider that `url` says to sign in with, its metadata resolved. The flag says whether the provider accepts a client named by the
    /// address of its metadata document (CIMD).
    pub(crate) async fn provider(
        &self,
        url: &str,
        tokens: impl CredentialStore + 'static,
    ) -> Result<(AuthorizationManager, bool), AuthError> {
        // Engines live on private addresses; every URL here was registered by whoever runs the device.
        let mut manager = AuthorizationManager::new_allowing_private_addresses(url).await?;
        manager.set_credential_store(tokens);
        manager.set_state_store(States { db: self.db.clone(), sealer: self.sealer.clone() });
        let metadata = manager.resolve_metadata().await?.metadata;
        let accepts_document =
            metadata.additional_fields.get("client_id_metadata_document_supported").and_then(Value::as_bool) == Some(true);
        manager.set_metadata(metadata);
        Ok((manager, accepts_document))
    }

    fn tokens(&self, connection: &str) -> Tokens {
        Tokens { db: self.db.clone(), sealer: self.sealer.clone(), connection: connection.to_owned() }
    }

    /// The client to sign in as, registering one when needed. The second value is its secret, if it has one.
    async fn client(
        &self,
        connection: &str,
        plan: &mut Plan,
        manager: &mut AuthorizationManager,
        accepts_document: bool,
    ) -> ApiResult<(String, Option<String>)> {
        let current = plan.secrets.registered_for.as_deref().is_none_or(|r| r == plan.redirect_uri);
        if let (Some(id), true) = (&plan.secrets.client_id, current) {
            return Ok((id.clone(), plan.secrets.client_secret.clone()));
        }
        // A provider fetches the document itself, so it must be at a public https address.
        let metadata = self.metadata_url().ok().filter(|u| u.starts_with("https://"));
        let (id, secret) = match metadata {
            Some(document) if accepts_document => (document, None),
            _ => {
                let scopes: Vec<&str> = plan.scopes.iter().map(String::as_str).collect();
                let registered = manager.register_client(CLIENT_NAME, &plan.redirect_uri, &scopes).await.map_err(|e| {
                    ApiError::BadRequest(format!(
                        "the provider would not register Pilot ({e}); give client_id and client_secret when connecting {connection:?}"
                    ))
                })?;
                (registered.client_id, registered.client_secret)
            }
        };
        plan.secrets.client_id = Some(id.clone());
        plan.secrets.client_secret = secret.clone();
        plan.secrets.registered_for = Some(plan.redirect_uri.clone());
        connections::save_secrets(&self.db, &self.sealer, connection, &plan.secrets).await?;
        Ok((id, secret))
    }

    fn configure(manager: &mut AuthorizationManager, plan: &Plan, id: String, secret: Option<String>) -> Result<(), AuthError> {
        let mut config = OAuthClientConfig::new(id, plan.redirect_uri.clone()).with_scopes(plan.scopes.clone());
        if let Some(secret) = secret {
            config = config.with_client_secret(secret);
        }
        manager.configure_client(config)
    }

    /// Where to send the person to sign in.
    pub async fn start(&self, connection: &str) -> ApiResult<String> {
        let mut plan = self.plan(connection).await?;
        if plan.grant == Grant::ClientCredentials {
            return Err(ApiError::BadRequest(format!("{connection:?} is a machine client and signs itself in")));
        }
        let (mut manager, accepts_document) = self.provider(&plan.url, self.tokens(connection)).await.map_err(provider)?;
        let (id, secret) = self.client(connection, &mut plan, &mut manager, accepts_document).await?;
        let mut request =
            AuthorizationRequest::new(plan.redirect_uri.clone()).with_preregistered_client(id).with_scopes(plan.scopes.clone());
        if let Some(secret) = secret {
            request = request.with_client_secret(secret);
        }
        let session = AuthorizationSession::new(manager, request).await.map_err(|(_, e)| provider(e))?;
        Ok(session.get_authorization_url().to_owned())
    }

    /// Exchanges the code the provider returned for tokens, and stores them.
    pub async fn finish(&self, connection: &str, code: &str, state: &str, issuer: Option<&str>) -> ApiResult<()> {
        let plan = self.plan(connection).await?;
        let id =
            plan.secrets.client_id.clone().ok_or_else(|| ApiError::BadRequest(format!("no sign-in was started for {connection:?}")))?;
        let (mut manager, _) = self.provider(&plan.url, self.tokens(connection)).await.map_err(provider)?;
        Self::configure(&mut manager, &plan, id, plan.secrets.client_secret.clone()).map_err(provider)?;
        manager.exchange_code_for_token_with_issuer(code, state, issuer).await.map_err(provider)?;
        Ok(())
    }

    /// A manager holding a usable token for a link, refreshed when it is about to expire.
    pub async fn authorized(&self, connection: &str) -> Result<AuthorizationManager, NotSignedIn> {
        let plan = self.plan(connection).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        let (mut manager, _) = self.provider(&plan.url, self.tokens(connection)).await.map_err(anyhow::Error::from)?;
        match plan.grant {
            Grant::AuthorizationCode => {
                let Some(id) = plan.secrets.client_id.clone() else {
                    return Err(NotSignedIn::NeedsSignIn);
                };
                Self::configure(&mut manager, &plan, id, plan.secrets.client_secret.clone()).map_err(anyhow::Error::from)?;
                match manager.get_access_token().await {
                    Ok(_) => Ok(manager),
                    Err(AuthError::AuthorizationRequired) => Err(NotSignedIn::NeedsSignIn),
                    Err(e) => Err(anyhow::Error::from(e).into()),
                }
            }
            Grant::ClientCredentials => {
                let (Some(client_id), Some(client_secret)) = (plan.secrets.client_id.clone(), plan.secrets.client_secret.clone()) else {
                    return Err(anyhow::anyhow!("a machine client needs its client id and secret").into());
                };
                let config = ClientCredentialsConfig::ClientSecret {
                    client_id,
                    client_secret,
                    scopes: plan.scopes.clone(),
                    resource: Some(plan.url.clone()),
                };
                manager.configure_client_credentials(&config).map_err(anyhow::Error::from)?;
                manager.exchange_client_credentials(&config).await.map_err(anyhow::Error::from)?;
                Ok(manager)
            }
        }
    }

    /// Pilot as an OAuth client, for providers that identify a client by the address of its metadata document. Its redirects are the
    /// callbacks of every connection that signs in through the browser.
    async fn document(&self) -> ApiResult<Value> {
        let base = self.base()?;
        let names: Vec<String> =
            sqlx::query_scalar("SELECT name FROM connections WHERE auth->>'kind' = 'oauth' ORDER BY name").fetch_all(&self.db).await?;
        Ok(json!({
            "client_id": self.metadata_url()?,
            "client_name": CLIENT_NAME,
            "redirect_uris": names.iter().map(|n| format!("{base}/oauth/{n}/callback")).collect::<Vec<_>>(),
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        }))
    }
}

fn provider(e: AuthError) -> ApiError {
    ApiError::BadRequest(format!("the provider refused: {e}"))
}

/// rmcp's token store for one connection: its tokens, sealed, in `oauth_tokens`.
struct Tokens {
    db: Db,
    sealer: Sealer,
    connection: String,
}

pub(crate) fn store_error(e: impl std::fmt::Display) -> AuthError {
    AuthError::CredentialStoreError(e.to_string())
}

#[async_trait]
impl CredentialStore for Tokens {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        let sealed: Option<Vec<u8>> = sqlx::query_scalar("SELECT sealed FROM oauth_tokens WHERE connection = $1")
            .bind(&self.connection)
            .fetch_optional(&self.db)
            .await
            .map_err(store_error)?;
        let Some(sealed) = sealed else { return Ok(None) };
        let plain = self.sealer.open(&format!("oauth:{}", self.connection), &sealed).map_err(store_error)?;
        serde_json::from_slice(&plain).map(Some).map_err(store_error)
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let plain = serde_json::to_vec(&credentials).map_err(store_error)?;
        let sealed = self.sealer.seal(&format!("oauth:{}", self.connection), &plain);
        sqlx::query(
            "INSERT INTO oauth_tokens (connection, sealed) VALUES ($1, $2)
             ON CONFLICT (connection) DO UPDATE SET sealed = $2, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        )
        .bind(&self.connection)
        .bind(sealed)
        .execute(&self.db)
        .await
        .map_err(store_error)?;
        Ok(())
    }

    async fn clear(&self) -> Result<(), AuthError> {
        sqlx::query("DELETE FROM oauth_tokens WHERE connection = $1")
            .bind(&self.connection)
            .execute(&self.db)
            .await
            .map_err(store_error)?;
        Ok(())
    }
}

/// rmcp's store for sign-ins in progress, in `oauth_states`, kept 15 minutes.
struct States {
    db: Db,
    sealer: Sealer,
}

#[async_trait]
impl StateStore for States {
    async fn save(&self, state: &str, stored: StoredAuthorizationState) -> Result<(), AuthError> {
        sqlx::query("DELETE FROM oauth_states WHERE created_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-15 minutes')")
            .execute(&self.db)
            .await
            .map_err(store_error)?;
        let sealed = self.sealer.seal("oauth-state", &serde_json::to_vec(&stored).map_err(store_error)?);
        sqlx::query("INSERT INTO oauth_states (state, sealed) VALUES ($1, $2)")
            .bind(state)
            .bind(sealed)
            .execute(&self.db)
            .await
            .map_err(store_error)?;
        Ok(())
    }

    async fn load(&self, state: &str) -> Result<Option<StoredAuthorizationState>, AuthError> {
        let sealed: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT sealed FROM oauth_states WHERE state = $1 AND created_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-15 minutes')",
        )
        .bind(state)
        .fetch_optional(&self.db)
        .await
        .map_err(store_error)?;
        let Some(sealed) = sealed else { return Ok(None) };
        let plain = self.sealer.open("oauth-state", &sealed).map_err(store_error)?;
        serde_json::from_slice(&plain).map(Some).map_err(store_error)
    }

    async fn delete(&self, state: &str) -> Result<(), AuthError> {
        sqlx::query("DELETE FROM oauth_states WHERE state = $1").bind(state).execute(&self.db).await.map_err(store_error)?;
        Ok(())
    }
}

// ── Routes ───────────────────────────────────────────────────────────────────────────────────────────────────────────────────────

pub async fn start(State(state): State<AppState>, Path(connection): Path<String>) -> ApiResult<Redirect> {
    Ok(Redirect::to(&state.sign_in.start(&connection).await?))
}

#[derive(Debug, Deserialize)]
pub struct Returned {
    code: Option<String>,
    state: Option<String>,
    iss: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

async fn finish(state: &AppState, connection: &str, returned: Returned) -> ApiResult<Html<String>> {
    if let Some(error) = returned.error {
        return Err(ApiError::BadRequest(format!("the provider said {error}: {}", returned.error_description.unwrap_or_default())));
    }
    let (Some(code), Some(csrf)) = (returned.code, returned.state) else {
        return Err(ApiError::BadRequest("the provider's answer has no code and state".into()));
    };
    state.sign_in.finish(connection, &code, &csrf, returned.iss.as_deref()).await?;
    state.links.start(connection).await?;
    Ok(Html(format!("<!doctype html><title>Signed in</title><p>{connection} is signed in. You can close this window.</p>")))
}

pub async fn callback(
    State(state): State<AppState>,
    Path(connection): Path<String>,
    Query(returned): Query<Returned>,
) -> ApiResult<Html<String>> {
    finish(&state, &connection, returned).await
}

#[derive(Debug, Deserialize)]
pub struct Pasted {
    url: Option<String>,
}

/// For a provider that accepts only loopback redirects: its answer lands on a dead loopback page, and the person pastes that page's
/// address here. Without one, the form to paste it into.
pub async fn complete(State(state): State<AppState>, Path(connection): Path<String>, Query(pasted): Query<Pasted>) -> ApiResult<Response> {
    let Some(url) = pasted.url.filter(|u| !u.trim().is_empty()) else {
        return Ok(Html(format!(
            "<!doctype html><title>Finish signing in</title><form><p>Paste the address the sign-in for {connection} ended on:</p>\
             <p><input name=url size=80 autofocus></p><p><button>Finish</button></p></form>"
        ))
        .into_response());
    };
    let url =
        reqwest::Url::parse(url.trim()).map_err(|_| ApiError::BadRequest("that is not an address; copy the whole address bar".into()))?;
    let get = |key: &str| url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
    let returned = Returned {
        code: get("code"),
        state: get("state"),
        iss: get("iss"),
        error: get("error"),
        error_description: get("error_description"),
    };
    Ok(finish(&state, &connection, returned).await?.into_response())
}

pub async fn client_metadata(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(state.sign_in.document().await?))
}
