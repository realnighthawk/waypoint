//! Signing in with OAuth against a fake provider: discovery, Pilot registering itself, the browser's round trip (through the callback,
//! or pasted for a loopback-only provider), the token on every call, and a machine client that signs itself in.

mod support;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use axum::{
    Form, Json, Router,
    extract::{Query, Request, State},
    http::{Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use common::{
    contract::CALLER_HEADER,
    testing::TestEngine,
    upstream::{HeaderName, HeaderValue, Upstream},
};
use serde_json::{Value, json};
use support::Pilot;

/// What the fake provider saw.
#[derive(Default)]
struct Seen {
    registered_redirects: Vec<String>,
}

#[derive(Clone)]
struct Provider {
    base: String,
    seen: Arc<Mutex<Seen>>,
}

const USER_TOKEN: &str = "tok-user";
const MACHINE_TOKEN: &str = "tok-machine";

/// Serves the engine at `/mcp`, refusing any call without a token the provider issued, and the provider beside it.
async fn provider() -> (Provider, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let provider = Provider { base: base.clone(), seen: Default::default() };
    let (_engine, engine) = TestEngine::router(true);
    let guarded = engine.layer(middleware::from_fn_with_state(provider.clone(), require_token));
    let app = Router::new()
        .route("/.well-known/oauth-protected-resource", get(resource))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource))
        .route("/.well-known/oauth-authorization-server", get(authorization_server))
        .route("/register", post(register))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .with_state(provider.clone())
        .merge(guarded);
    tokio::spawn(async move { axum::serve(listener, app).await });
    (provider, format!("{base}/mcp"))
}

async fn require_token(State(p): State<Provider>, request: Request, next: Next) -> Response {
    let bearer = request.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("");
    if bearer == format!("Bearer {USER_TOKEN}") || bearer == format!("Bearer {MACHINE_TOKEN}") {
        return next.run(request).await;
    }
    let challenge = format!("Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"", p.base);
    (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, challenge)]).into_response()
}

async fn resource(State(p): State<Provider>) -> Json<Value> {
    Json(json!({ "resource": format!("{}/mcp", p.base), "authorization_servers": [p.base] }))
}

async fn authorization_server(State(p): State<Provider>) -> Json<Value> {
    Json(json!({
        "issuer": p.base,
        "authorization_endpoint": format!("{}/authorize", p.base),
        "token_endpoint": format!("{}/token", p.base),
        "registration_endpoint": format!("{}/register", p.base),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token", "client_credentials"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none", "client_secret_post"],
    }))
}

async fn register(State(p): State<Provider>, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let redirects: Vec<String> = serde_json::from_value(body["redirect_uris"].clone()).unwrap();
    p.seen.lock().unwrap().registered_redirects.extend(redirects.clone());
    (StatusCode::CREATED, Json(json!({ "client_id": "registered-client", "redirect_uris": redirects })))
}

/// The person consents at once: back to the redirect with a code.
async fn authorize(Query(q): Query<HashMap<String, String>>) -> Redirect {
    assert_eq!(q["client_id"], "registered-client");
    assert_eq!(q["code_challenge_method"], "S256");
    Redirect::to(&format!("{}?code=the-code&state={}", q["redirect_uri"], q["state"]))
}

async fn token(Form(form): Form<HashMap<String, String>>) -> Response {
    let access = match form["grant_type"].as_str() {
        "authorization_code" if form["code"] == "the-code" && form.contains_key("code_verifier") => USER_TOKEN,
        "client_credentials" if form.get("client_secret").map(String::as_str) == Some("machine-secret") => MACHINE_TOKEN,
        _ => return (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid_grant" }))).into_response(),
    };
    Json(json!({ "access_token": access, "token_type": "Bearer", "expires_in": 3600, "refresh_token": "ref" })).into_response()
}

/// Follows Pilot's start to the provider, which answers with the address the browser would land on.
async fn sign_in_round_trip(pilot: &Pilot, connection: &str) -> String {
    let browser = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let to_provider = browser.get(format!("{}/oauth/{connection}/start", pilot.base)).send().await.unwrap();
    assert!(to_provider.status().is_redirection(), "start: {}", to_provider.text().await.unwrap());
    let authorize = to_provider.headers()[header::LOCATION].to_str().unwrap().to_owned();
    let back = browser.get(&authorize).send().await.unwrap();
    back.headers()[header::LOCATION].to_str().unwrap().to_owned()
}

async fn status(pilot: &Pilot, connection: &str, want: &str) {
    let path = "/api/connections";
    pilot.until(path, |b| b["items"].as_array().unwrap().iter().any(|i| i["name"] == connection && i["status"] == want)).await;
}

async fn bearer_seen(pilot: &Pilot, tool: &str) -> String {
    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("{}/mcp", pilot.base), headers).await.unwrap();
    let result = agent.call(tool, None).await.unwrap();
    let seen: HashMap<String, String> = serde_json::from_str(&result.content[0].as_text().unwrap().text).unwrap();
    seen["authorization"].clone()
}

#[tokio::test]
async fn a_person_signs_in_through_the_callback() {
    let pilot = Pilot::start().await;
    let (provider, url) = provider().await;
    let connect = json!({ "name": "secure", "url": url, "auth": { "kind": "oauth" } });
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(connect)).await.0, StatusCode::OK);
    status(&pilot, "secure", "needs_sign_in").await;

    let landed = sign_in_round_trip(&pilot, "secure").await;
    let callback = format!("{}/oauth/secure/callback", pilot.base);
    assert!(landed.starts_with(&callback), "{landed}");
    assert_eq!(provider.seen.lock().unwrap().registered_redirects, [callback], "Pilot registered itself for its callback");

    let browser = reqwest::Client::new();
    let done = browser.get(&landed).send().await.unwrap();
    assert_eq!(done.status(), 200, "{}", done.text().await.unwrap());
    status(&pilot, "secure", "available").await;
    assert_eq!(bearer_seen(&pilot, "secure__headers").await, format!("Bearer {USER_TOKEN}"));

    let raw: Vec<u8> =
        sqlx::query_scalar("SELECT sealed FROM oauth_tokens WHERE connection = 'secure'").fetch_one(&pilot.state.db).await.unwrap();
    assert!(!raw.windows(USER_TOKEN.len()).any(|w| w == USER_TOKEN.as_bytes()), "tokens are sealed at rest");

    // The client Pilot registered is kept: signing in again registers nothing new.
    sign_in_round_trip(&pilot, "secure").await;
    assert_eq!(provider.seen.lock().unwrap().registered_redirects.len(), 1);
}

#[tokio::test]
async fn a_loopback_only_provider_is_finished_by_pasting() {
    let pilot = Pilot::start().await;
    let (_provider, url) = provider().await;
    let connect = json!({ "name": "loop", "url": url, "auth": { "kind": "oauth", "loopback": true } });
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(connect)).await.0, StatusCode::OK);

    let landed = sign_in_round_trip(&pilot, "loop").await;
    assert!(landed.starts_with("http://127.0.0.1/oauth/loop/callback?"), "{landed}");

    let (status_code, _) = pilot.send(Method::GET, "/oauth/loop/complete?url=not-an-address", None).await;
    assert_eq!(status_code, StatusCode::BAD_REQUEST);
    let pasted: String = url_encode(&landed);
    let browser = reqwest::Client::new();
    let done = browser.get(format!("{}/oauth/loop/complete?url={pasted}", pilot.base)).send().await.unwrap();
    assert_eq!(done.status(), 200, "{}", done.text().await.unwrap());
    status(&pilot, "loop", "available").await;
    assert_eq!(bearer_seen(&pilot, "loop__headers").await, format!("Bearer {USER_TOKEN}"));
}

#[tokio::test]
async fn a_machine_client_signs_itself_in() {
    let pilot = Pilot::start().await;
    let (_provider, url) = provider().await;
    let connect = json!({ "name": "machine", "url": url, "auth": { "kind": "oauth", "grant": "client_credentials" },
                          "client_id": "machine-client", "client_secret": "machine-secret" });
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(connect)).await.0, StatusCode::OK);
    status(&pilot, "machine", "available").await;
    assert_eq!(bearer_seen(&pilot, "machine__headers").await, format!("Bearer {MACHINE_TOKEN}"));
}

#[tokio::test]
async fn the_client_metadata_document_lists_every_callback() {
    let pilot = Pilot::start().await;
    let (_provider, url) = provider().await;
    pilot.send(Method::POST, "/api/connections", Some(json!({ "name": "secure", "url": url, "auth": { "kind": "oauth" } }))).await;
    let (_, document) = pilot.send(Method::GET, "/oauth/client-metadata.json", None).await;
    assert_eq!(document["client_id"], format!("{}/oauth/client-metadata.json", pilot.base));
    assert_eq!(document["redirect_uris"], json!([format!("{}/oauth/secure/callback", pilot.base)]));
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}
