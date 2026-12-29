//! The device contract, against a real Tower: the link admits the device, routes by what it declares, and carries Tower's requests, notices reach Tower's log and
//! leave the outbox only once committed, every call is logged with its caller, and an engine's app API is served at `/apps/<service>/`.

mod support;

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::StatusCode;
use common::{
    contract::{AGENT_HEADER, CALLER_HEADER},
    testing::TestEngine,
    upstream::{HeaderName, HeaderValue, Upstream},
};
use reqwest::Method;
use serde_json::{Value, json};
use sqlx::{PgPool, SqlitePool};
use support::{Pilot, fresh_database};
use tokio::task::JoinHandle;
use tower_hub::{
    MIGRATOR, Tower,
    auth::{Auth, CallerIdentity, Principal},
    key,
    peer::PeerIdentity,
    records, router,
};

/// A free port for a Tower started later.
async fn free_port() -> SocketAddr {
    tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap()
}

async fn start_tower(at: SocketAddr) -> Tower {
    start_tower_with(at, None, None).await
}

async fn start_tower_with(at: SocketAddr, peers: Option<Arc<dyn PeerIdentity>>, auth: Option<Auth>) -> Tower {
    let db = PgPool::connect(&fresh_database().await).await.unwrap();
    MIGRATOR.run(&db).await.unwrap();
    serve_tower(at, db, peers, auth).await
}

/// A Tower on a database that may have been another's before it, as when its pod is replaced.
async fn serve_tower(at: SocketAddr, db: PgPool, peers: Option<Arc<dyn PeerIdentity>>, auth: Option<Auth>) -> Tower {
    let key = key::load(&db).await.unwrap();
    let mut tower = Tower::new(db, key);
    tower.peers = peers;
    tower.auth = auth;
    let listener = tokio::net::TcpListener::bind(at).await.unwrap();
    tokio::spawn(axum::serve(listener, router(tower.clone()).into_make_service_with_connect_info::<SocketAddr>()).into_future());
    tower
}

fn link(pilot: &Pilot, id: &str, tower: SocketAddr) -> JoinHandle<()> {
    link_as(pilot, id, None, tower)
}

/// Links a device that says what it is, as a native app's does.
fn link_as(pilot: &Pilot, id: &str, kind: Option<&str>, tower: SocketAddr) -> JoinHandle<()> {
    let device = pilot::link::Device { id: id.into(), kind: kind.map(Into::into), login: None, wake: None };
    pilot::link::spawn(pilot.state.clone(), pilot.app.clone(), http1(), device, format!("http://{tower}"))
}

fn http1() -> reqwest::Client {
    reqwest::Client::builder().http1_only().build().unwrap()
}

async fn eventually(what: &str, check: impl AsyncFn() -> bool) {
    for _ in 0..200 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

/// How many notices wait in Pilot's outbox.
async fn outboxed(db: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM events_outbox").fetch_one(db).await.unwrap()
}

/// How many notices Tower's log has.
async fn in_log(db: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM events").fetch_one(db).await.unwrap()
}

async fn connect(pilot: &Pilot, name: &str, url: &str) {
    let (status, body) =
        pilot.send(Method::POST, "/api/connections", Some(json!({ "name": name, "url": url, "auth": { "kind": "none" } }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    pilot
        .until("/api/connections", |b| b["items"].as_array().unwrap().iter().any(|i| i["name"] == name && i["status"] == "available"))
        .await;
}

#[tokio::test]
async fn notices_reach_towers_log_and_leave_the_outbox_only_once_committed() {
    let pilot = Pilot::start().await;
    let at = free_port().await;
    let _link = link(&pilot, "pi", at);
    let (engine, url) = TestEngine::serve(true).await;
    engine.raise("e1", "order.filled", "AAPL");
    connect(&pilot, "broker", &url).await;

    // Drained from the engine into the outbox; Tower is not up yet, so they wait there.
    eventually("the engine is acknowledged", async || engine.pending().is_empty()).await;
    assert_eq!(outboxed(&pilot.state.db).await, 1);

    let tower = start_tower(at).await;
    eventually("Tower's log has the notice", async || in_log(&tower.db).await == 1).await;
    eventually("the outbox is empty", async || outboxed(&pilot.state.db).await == 0).await;
    let logged: (String, String, String) =
        sqlx::query_as("SELECT device, source, event_id FROM events").fetch_one(&tower.db).await.unwrap();
    assert_eq!(logged, ("pi".into(), "broker".into(), "e1".into()));

    engine.raise("e2", "order.filled", "MSFT");
    eventually("a later notice follows", async || in_log(&tower.db).await == 2).await;
}

#[tokio::test]
async fn tower_routes_by_what_the_device_declares_while_it_is_linked() {
    let pilot = Pilot::start().await;
    let at = free_port().await;
    let tower = start_tower(at).await;
    let pi_link = link(&pilot, "pi", at);
    let (_engine, url) = TestEngine::serve(true).await;
    let app = url.trim_end_matches("/mcp").to_owned() + "/app";
    let service = json!({ "display_name": "Broker", "url": url, "auth": { "kind": "none" }, "app_url": app });
    assert_eq!(pilot.send(Method::PUT, "/api/services/broker", Some(service)).await.0, StatusCode::OK);
    connect(&pilot, "broker", &url).await;

    eventually("Tower routes broker to pi", async || tower.devices.serving_connection("broker").as_deref() == Some("pi")).await;
    assert_eq!(tower.devices.serving_app("broker").as_deref(), Some("pi"));

    // Tower's requests reach Pilot over the link it dialed: Pilot's own routes, the app API included.
    let ask = |method: &str, path: &str, body: &str| {
        axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header(CALLER_HEADER, "user_7")
            .body(axum::body::Body::from(body.to_owned()))
            .unwrap()
    };
    let health = tower.devices.request("pi", ask("GET", "/healthz", "")).await.unwrap();
    assert_eq!(axum::body::to_bytes(health.into_body(), 1024).await.unwrap(), "ok");
    let answer = tower.devices.request("pi", ask("POST", "/apps/broker/orders/7?full=1", "hello")).await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    let seen: Value = serde_json::from_slice(&axum::body::to_bytes(answer.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(
        (seen["path"].as_str(), seen["query"].as_str(), seen["body"].as_str()),
        (Some("/app/orders/7"), Some("full=1"), Some("hello"))
    );

    let mut changed = tower.devices.subscribe();
    let switch = json!({ "connection": "broker", "tools": { "change": false } });
    assert_eq!(pilot.send(Method::POST, "/api/tool-switches", Some(switch)).await.0, StatusCode::NO_CONTENT);
    tokio::time::timeout(Duration::from_secs(5), changed.recv()).await.expect("Tower hears that agents' tools changed").unwrap();

    assert_eq!(pilot.send(Method::DELETE, "/api/connections/broker", None).await.0, StatusCode::NO_CONTENT);
    eventually("a removed connection is no longer routed", async || tower.devices.serving_connection("broker").is_none()).await;

    pi_link.abort();
    eventually("a dropped link takes the device with it", async || tower.devices.linked().is_empty()).await;
}

/// A TCP relay to Tower that can go silent the way a Tower pod replaced behind a VPN does: its open connections stop carrying anything and
/// are never closed (no reset reaches the device), and new connections reach the Tower it points at now.
struct Relay {
    at: SocketAddr,
    target: tokio::sync::watch::Sender<SocketAddr>,
}

impl Relay {
    async fn start(target: SocketAddr) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let (sender, receiver) = tokio::sync::watch::channel(target);
        tokio::spawn(async move {
            loop {
                let (mut inbound, _) = listener.accept().await.unwrap();
                let mut target = receiver.clone();
                let to = *target.borrow_and_update();
                tokio::spawn(async move {
                    let Ok(mut outbound) = tokio::net::TcpStream::connect(to).await else { return };
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound) => {}
                        // Silent: both ends held open, carrying nothing, for good.
                        _ = target.changed() => std::future::pending::<()>().await,
                    }
                });
            }
        });
        Self { at, target: sender }
    }
}

#[tokio::test]
async fn a_device_relinks_when_its_tower_goes_silent_and_another_takes_its_address() {
    let pilot = Pilot::start().await;
    let first = free_port().await;
    let old = start_tower(first).await;
    let relay = Relay::start(first).await;
    let _link = link(&pilot, "pi", relay.at);
    eventually("the first Tower links the device", async || old.devices.linked() == ["pi"]).await;

    let second = free_port().await;
    let new = serve_tower(second, old.db.clone(), None, None).await;
    relay.target.send(second).unwrap();
    // yamux pings every 10 s and gives up on an unanswered one after 30 s; then Pilot redials.
    for _ in 0..90 {
        if new.devices.linked() == ["pi"] {
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    panic!("the device never relinked to the Tower that took the address");
}

#[tokio::test]
async fn a_device_keeps_to_the_tower_it_first_linked_to() {
    use pilot::link::Linked;
    let pilot = Pilot::start().await;
    let (first, second) = (free_port().await, free_port().await);
    let ours = start_tower(first).await;
    let relay = Relay::start(first).await;
    let before = link(&pilot, "pi", relay.at);
    eventually("it links", async || ours.devices.linked() == ["pi"]).await;

    // Another Tower takes the address, and the device dials it: it says so, and tells it nothing, not even its name.
    let another = start_tower(second).await;
    relay.target.send(second).unwrap();
    before.abort();
    let _link = link(&pilot, "pi", relay.at);
    let mut linked = pilot.state.signals.linked.subscribe();
    tokio::time::timeout(Duration::from_secs(20), linked.wait_for(|l| *l == Linked::NotTheTower)).await.expect("it notices").unwrap();
    assert!(another.devices.linked().is_empty());
    let known: i64 = sqlx::query_scalar("SELECT count(*) FROM devices").fetch_one(&another.db).await.unwrap();
    assert_eq!(known, 0);

    // The person says it is theirs.
    assert_eq!(pilot.send(Method::DELETE, "/api/tower", None).await.0, StatusCode::NO_CONTENT);
    eventually("it links to the new one", async || another.devices.linked() == ["pi"]).await;
}

#[tokio::test]
async fn a_second_device_with_a_linked_id_is_refused() {
    let (first, second) = (Pilot::start().await, Pilot::start().await);
    let at = free_port().await;
    let tower = start_tower(at).await;
    let _a = link(&first, "pi", at);
    eventually("the first links", async || tower.devices.linked().len() == 1).await;
    let _b = link(&second, "pi", at);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(tower.devices.linked(), ["pi"]);
    // The first keeps it: requests still reach the first Pilot.
    let request = axum::http::Request::builder().uri("/api/connections").body(axum::body::Body::empty()).unwrap();
    assert_eq!(tower.devices.request("pi", request).await.unwrap().status(), StatusCode::OK);
}

/// Every link comes from the node it names.
struct From(Mutex<&'static str>);

#[async_trait::async_trait]
impl PeerIdentity for From {
    async fn identify(&self, _: SocketAddr) -> anyhow::Result<String> {
        let node = *self.0.lock().unwrap();
        anyhow::ensure!(!node.is_empty(), "not on the network");
        Ok(node.to_owned())
    }
}

#[tokio::test]
async fn a_device_id_belongs_to_the_node_that_first_linked_with_it() {
    let pilot = Pilot::start().await;
    let at = free_port().await;
    let from = Arc::new(From(Mutex::new("n1")));
    let tower = start_tower_with(at, Some(from.clone()), None).await;
    // Links as `id` from `node`, and says whether Tower admitted it.
    let links = async |node, id: &str| {
        *from.0.lock().unwrap() = node;
        let task = link_as(&pilot, id, Some("mac"), at);
        tokio::time::sleep(Duration::from_millis(400)).await;
        let linked = tower.devices.linked() == [id];
        task.abort();
        eventually("the link closes", async || tower.devices.linked().is_empty()).await;
        linked
    };
    assert!(links("n1", "pi").await);
    let kind: String = sqlx::query_scalar("SELECT kind FROM devices WHERE id = 'pi'").fetch_one(&tower.db).await.unwrap();
    assert_eq!(kind, "mac", "what the device says it is, over what its name suggests");
    assert!(!links("n2", "pi").await, "another node took the id");
    assert!(!links("n1", "home").await, "one node took a second id");
    assert!(!links("", "office").await, "an unknown peer linked");
    assert!(links("n1", "pi").await, "its own node links again");
    // Forgotten in the Hub (a reflashed Pi is a new node), the id is free for whoever links next.
    assert!(records::forget(&tower.db, "pi").await.unwrap());
    assert!(links("n2", "pi").await);
}

/// Takes `Bearer me` as the person and `Bearer bot` as an agent of theirs.
struct Tokens;

#[async_trait::async_trait]
impl CallerIdentity for Tokens {
    async fn identify(&self, headers: &axum::http::HeaderMap) -> anyhow::Result<Principal> {
        let agent = match headers.get("authorization").and_then(|v| v.to_str().ok()) {
            Some("Bearer me") => None,
            Some("Bearer bot") => Some("bot".to_owned()),
            _ => anyhow::bail!("no token"),
        };
        Ok(Principal { person: "user_a".into(), agent, workload: false })
    }
}

#[tokio::test]
async fn callers_are_identified_before_anything_is_routed() {
    let pilot = Pilot::start().await;
    let (_engine, url) = TestEngine::serve(true).await;
    connect(&pilot, "broker", &url).await;
    for enforce in [false, true] {
        let at = free_port().await;
        let tower = start_tower_with(at, None, Some(Auth { identities: vec![Arc::new(Tokens)], enforce })).await;
        let linked = link(&pilot, "pi", at);
        eventually("the link needs no caller", async || tower.devices.serving_connection("broker").is_some()).await;
        let send = async |method: Method, path: &str, token: Option<&str>, body: Option<Value>| {
            let mut request = reqwest::Client::new().request(method, format!("http://{at}{path}"));
            if let Some(token) = token {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            if let Some(body) = body {
                request = request.header("content-type", "application/json").body(body.to_string());
            }
            request.send().await.unwrap().status().as_u16()
        };
        let refused = if enforce { 401 } else { 200 };
        for path in ["/hub/api/tools", "/hub/api/devices", "/hub/events", "/hub/api/blocks"] {
            assert_eq!(send(Method::GET, path, None, None).await, refused, "{path}, enforce {enforce}");
            assert_eq!(send(Method::GET, path, Some("me"), None).await, 200, "{path}, enforce {enforce}");
        }
        if enforce {
            assert_eq!(send(Method::POST, "/hub/mcp", None, Some(json!({}))).await, 401);
            assert_eq!(send(Method::GET, "/hub/apps/broker/x", None, None).await, 401);
            assert_eq!(send(Method::GET, "/hub/oauth/broker/start", None, None).await, 401);
        }
        // Without a token by design.
        assert_eq!(send(Method::GET, "/healthz", None, None).await, 200);
        assert_ne!(send(Method::GET, "/hub/oauth/broker/callback?state=x&code=y", None, None).await, 401);
        assert_ne!(send(Method::GET, "/hub/oauth/client-metadata.json", None, None).await, 401);

        // The verified person replaces whatever the caller claimed, and the token stays at Tower.
        let headers = HashMap::from([
            (HeaderName::from_static("authorization"), HeaderValue::from_static("Bearer bot")),
            (HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("someone_else")),
            (HeaderName::from_static(AGENT_HEADER), HeaderValue::from_static("another_agent")),
        ]);
        let agent = Upstream::connect(&format!("http://{at}/hub/mcp"), headers).await.unwrap();
        agent.call("pi__headers", None).await.unwrap();
        let (_, usage) = pilot.send(Method::GET, "/api/usage", None).await;
        let last = &usage["items"][0]["recent"][0];
        assert_eq!((&last["caller"], &last["agent"]), (&json!("user_a"), &json!("bot")), "{usage}");
        assert_eq!(usage["items"][0]["agents"], json!(["bot"]));
        // The person themselves: no agent, even if the request claims one.
        let headers = HashMap::from([
            (HeaderName::from_static("authorization"), HeaderValue::from_static("Bearer me")),
            (HeaderName::from_static(AGENT_HEADER), HeaderValue::from_static("another_agent")),
        ]);
        let person = Upstream::connect(&format!("http://{at}/hub/mcp"), headers).await.unwrap();
        person.call("pi__headers", None).await.unwrap();
        let (_, usage) = pilot.send(Method::GET, "/api/usage", None).await;
        assert_eq!(usage["items"][0]["recent"][0]["agent"], Value::Null, "{usage}");

        // A blocked agent is refused at once, the person is not, and an agent cannot lift its own block.
        let block = |blocked: bool| Some(json!({ "id": "bot", "blocked": blocked }));
        assert_eq!(send(Method::POST, "/hub/api/blocks", Some("bot"), block(false)).await, 403);
        // Nor write itself a rule, or a switch. The person can, and it holds for the agent through Tower.
        let deny = |effect: Value| Some(json!({ "agent": "bot", "connection": "broker", "tool": "headers", "effect": effect }));
        assert_eq!(send(Method::POST, "/hub/api/rules", Some("bot"), deny(json!("allow"))).await, 403);
        assert_eq!(
            send(Method::POST, "/hub/api/tool-switches", Some("bot"), Some(json!({ "connection": "broker", "tools": {} }))).await,
            403
        );
        assert_eq!(send(Method::POST, "/hub/api/rules", Some("me"), deny(json!("deny"))).await, 204);
        let hub = async |path: &str| -> Value {
            let answer =
                reqwest::Client::new().get(format!("http://{at}{path}")).header("authorization", "Bearer me").send().await.unwrap();
            serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap()
        };
        // An agent reads the tools it may use and which device each is on; nothing else of Tower's is for it.
        let tools = async |token: &str| -> Value {
            let request = reqwest::Client::new().get(format!("http://{at}/hub/api/tools?detail=name"));
            let answer = request.header("authorization", format!("Bearer {token}")).send().await.unwrap();
            serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap()
        };
        let headers_tool = |listed: &Value| listed["items"].as_array().unwrap().iter().any(|t| t["tool"] == "headers");
        let (person_sees, agent_sees) = (tools("me").await, tools("bot").await);
        assert!(headers_tool(&person_sees) && person_sees["items"][0]["device"] == "pi", "{person_sees}");
        assert!(!headers_tool(&agent_sees), "a denied tool is listed: {agent_sees}");
        assert!(!agent_sees["items"].as_array().unwrap().is_empty(), "{agent_sees}");
        assert!(agent_sees["items"][0]["device"] == "pi" && agent_sees["unreachable"].is_null(), "{agent_sees}");
        for path in ["devices", "connections", "services", "rules", "blocks", "usage", "icons"] {
            assert_eq!(send(Method::GET, &format!("/hub/api/{path}"), Some("bot"), None).await, 403, "{path}");
        }
        for path in ["/hub/events", "/hub/events/stream", "/hub/apps/broker/x", "/hub/oauth/broker/start"] {
            assert_eq!(send(Method::GET, path, Some("bot"), None).await, 403, "{path}");
        }
        assert_eq!(hub("/hub/api/usage").await["items"][0]["agents"], json!(["bot"]));
        let rule = json!({ "agent": "bot", "connection": "broker", "tool": "headers", "effect": "deny", "device": "pi" });
        assert_eq!(hub("/hub/api/rules").await["items"], json!([rule]));
        assert!(agent.call("pi__headers", None).await.is_err());
        let described = agent.tools().await.unwrap();
        assert!(
            // The device is in the name, and no more in the description (ADR 0008).
            described
                .iter()
                .filter(|t| t.name != "follow" && t.name != "progress")
                .all(|t| t.name.starts_with("pi__") && !t.description.as_deref().unwrap_or_default().starts_with("On ")),
            "{described:?}"
        );
        assert!(!described.iter().any(|t| t.name == "pi__headers"), "a denied tool is not listed");
        assert!(person.tools().await.unwrap().iter().any(|t| t.name == "pi__headers"));
        person.call("pi__headers", None).await.unwrap();
        assert_eq!(send(Method::POST, "/hub/api/rules", Some("me"), deny(Value::Null)).await, 204);
        agent.call("pi__headers", None).await.unwrap();
        assert_eq!(send(Method::POST, "/hub/api/blocks", Some("me"), block(true)).await, 204);
        assert_eq!(send(Method::GET, "/hub/api/tools", Some("bot"), None).await, refused);
        assert_eq!(send(Method::GET, "/hub/api/tools", Some("me"), None).await, 200);
        assert_eq!(send(Method::POST, "/hub/api/blocks", Some("me"), block(false)).await, 204);
        assert_eq!(send(Method::GET, "/hub/api/tools", Some("bot"), None).await, 200);
        linked.abort();
    }
}

#[tokio::test]
async fn every_call_is_logged_with_its_caller_and_notice_tools_stay_hidden() {
    let pilot = Pilot::start().await;
    let (_engine, url) = TestEngine::serve(true).await;
    connect(&pilot, "eng", &url).await;
    let (_, tools) = pilot.send(Method::GET, "/api/tools?detail=name", None).await;
    assert_eq!(tools["items"].as_array().unwrap().len(), 2, "agents never see the notice tools: {tools}");

    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("{}/mcp", pilot.base), headers).await.unwrap();
    agent.call("eng__headers", None).await.unwrap();
    agent.call("eng__headers", None).await.unwrap();

    let (_, usage) = pilot.send(Method::GET, "/api/usage", None).await;
    let eng = &usage["items"][0];
    assert_eq!((eng["connection"].as_str(), eng["calls"].as_i64(), eng["failures"].as_i64()), (Some("eng"), Some(2), Some(0)));
    assert_eq!(eng["callers"], json!(["user_7"]));
    assert_eq!(eng["recent"][0]["tool"], "headers");
}

#[tokio::test]
async fn an_engines_app_api_is_served_through_pilot() {
    let pilot = Pilot::start().await;
    let (_engine, url) = TestEngine::serve(true).await;
    let app = url.trim_end_matches("/mcp").to_owned() + "/app";
    let service = json!({ "display_name": "Broker", "url": url, "auth": { "kind": "none" }, "app_url": app, "caller_header": "x-user" });
    assert_eq!(pilot.send(Method::PUT, "/api/services/broker", Some(service)).await.0, StatusCode::OK);

    let answer = reqwest::Client::new()
        .post(format!("{}/apps/broker/orders/7?full=1", pilot.base))
        .header(CALLER_HEADER, "user_7")
        .body("hello")
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    let seen: Value = serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap();
    assert_eq!(
        (seen["method"].as_str(), seen["path"].as_str(), seen["query"].as_str()),
        (Some("POST"), Some("/app/orders/7"), Some("full=1"))
    );
    assert_eq!(seen["body"], "hello");
    assert_eq!(seen["headers"]["x-user"], "user_7", "the caller goes to a service that asked, in its own header");

    let missing = reqwest::get(format!("{}/apps/nothing/x", pilot.base)).await.unwrap();
    assert_eq!(missing.status(), 404);
}

/// A Pilot with `broker` connected to a fresh engine (an app too), linked as `pi` to a Tower serving at the returned address.
async fn linked_broker() -> (Pilot, Tower, String, TestEngine, JoinHandle<()>) {
    linked_broker_as("pi").await
}

async fn linked_broker_as(id: &str) -> (Pilot, Tower, String, TestEngine, JoinHandle<()>) {
    let pilot = Pilot::start().await;
    let at = free_port().await;
    let tower = start_tower(at).await;
    let link = link(&pilot, id, at);
    let (engine, url) = TestEngine::serve(true).await;
    let app = url.trim_end_matches("/mcp").to_owned() + "/app";
    let service = json!({ "display_name": "Broker", "url": url, "auth": { "kind": "none" }, "app_url": app, "caller_header": "x-user" });
    assert_eq!(pilot.send(Method::PUT, "/api/services/broker", Some(service)).await.0, StatusCode::OK);
    connect(&pilot, "broker", &url).await;
    eventually("Tower routes broker", async || tower.devices.serving_connection("broker").is_some()).await;
    (pilot, tower, format!("http://{at}"), engine, link)
}

#[tokio::test]
async fn an_agent_uses_every_device_through_hub_mcp() {
    let (pilot, _tower, base, _engine, _link) = linked_broker().await;
    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("{base}/hub/mcp"), headers).await.unwrap();
    let names = |tools: Vec<rmcp::model::Tool>| tools.into_iter().map(|t| t.name.to_string()).collect::<Vec<_>>();
    assert_eq!(names(agent.tools().await.unwrap()), ["follow", "pi__change", "pi__headers", "progress"]);

    let result = agent.call("pi__headers", None).await.unwrap();
    assert_ne!(result.is_error, Some(true));
    let (_, usage) = pilot.send(Method::GET, "/api/usage", None).await;
    assert_eq!(usage["items"][0]["callers"], json!(["user_7"]), "the caller reaches the device");
    let missing = agent.call("nowhere__x", None).await.unwrap_err().to_string();
    assert!(missing.contains("is not available"), "{missing}");

    // Callers name Tower by service name or cluster IP, never loopback: any Host is served.
    let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}});
    let by_name = reqwest::Client::new()
        .post(format!("{base}/hub/mcp"))
        .header("host", "tower.waypoint:8100")
        .header("accept", "application/json, text/event-stream")
        .json(&initialize)
        .send()
        .await
        .unwrap();
    assert_eq!(by_name.status(), StatusCode::OK, "a service-name Host is served");

    // A switch made through the hub reaches the device, and the agent hears that its tools changed.
    let switch = json!({ "connection": "broker", "tools": { "change": false } });
    let switched = reqwest::Client::new().post(format!("{base}/hub/api/tool-switches")).json(&switch).send().await.unwrap();
    assert_eq!(switched.status(), 204);
    tokio::time::timeout(Duration::from_secs(5), agent.tools_changed()).await.expect("the agent hears the change");
    assert_eq!(names(agent.tools().await.unwrap()), ["follow", "pi__headers", "progress"]);
}

/// Agents see every tool's name with underscores for hyphens, the device's name too, and call it by that name alone.
#[tokio::test]
async fn an_agent_sees_and_calls_tools_by_their_published_names() {
    let (_pilot, _tower, base, _engine, _link) = linked_broker_as("home-pi").await;
    let agent = Upstream::connect(&format!("{base}/hub/mcp"), HashMap::new()).await.unwrap();
    let names: Vec<String> = agent.tools().await.unwrap().into_iter().map(|t| t.name.to_string()).collect();
    assert_eq!(names, ["follow", "home_pi__change", "home_pi__headers", "progress"]);
    assert_ne!(agent.call("home_pi__headers", None).await.unwrap().is_error, Some(true));
    let hyphened = agent.call("home-pi__headers", None).await.unwrap_err().to_string();
    assert!(hyphened.contains("is not available"), "only the published name is a tool's: {hyphened}");
    let progress = |device: &str| Some(json!({ "device": device, "seconds": 60 }).as_object().unwrap().clone());
    assert_ne!(
        agent.call("progress", progress("home_pi")).await.unwrap().is_error,
        Some(true),
        "progress names the device as its tools do"
    );
    assert!(agent.call("progress", progress("home-pi")).await.is_err());
}

/// A session lives as long as it was accepted for, not as long as a link (ADR 0007 decision 3): an ask offered again on a new link is the
/// same ask, and what the device says while its link is down reaches the agent once it links again.
#[tokio::test]
async fn a_session_outlives_its_link() {
    let (pilot, tower, base, _engine, _link) = linked_broker().await;
    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("{base}/hub/mcp"), headers).await.unwrap();
    let args = |value: Value| value.as_object().unwrap().clone();
    let started = agent.call("follow", Some(args(json!({ "tool": "pi__headers", "seconds": 60 })))).await.unwrap();
    let text = started.content[0].as_text().unwrap().text.clone();
    let id = text.split("(session ").nth(1).and_then(|rest| rest.split(')').next()).expect(&text).to_owned();
    pilot.until("/api/sessions", |v| v["ask"]["id"] == id.as_str()).await;
    let relinked = async || {
        tower.devices.remove("pi").await; // as a network that drops it: the device dials again by itself
        eventually("it links again", async || tower.devices.linked().contains(&"pi".to_owned())).await;
    };

    // The link drops before the person answers. Tower offers the ask again on the next; it is the same ask, still waiting.
    relinked().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (_, waiting) = pilot.send(Method::GET, "/api/sessions", None).await;
    assert_eq!(waiting["ask"]["id"], id.as_str(), "{waiting}");
    pilot.send(Method::POST, "/api/sessions/accept", None).await;
    let first = agent.call("follow", Some(args(json!({ "session": id, "after": 0 })))).await.unwrap();
    assert!(first.content[0].as_text().unwrap().text.contains("after 1"), "{first:?}");

    // The link drops while it runs, and the person stops it before the device links again: Tower hears it once it does.
    tower.devices.remove("pi").await;
    pilot.send(Method::POST, "/api/sessions/stop", None).await;
    eventually("it links again", async || tower.devices.linked().contains(&"pi".to_owned())).await;
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let heard = agent.call("follow", Some(args(json!({ "session": id, "after": 1 })))).await.unwrap();
            let text = heard.content[0].as_text().unwrap().text.clone();
            if text.contains("Ended") {
                return text;
            }
        }
    })
    .await
    .expect("the agent hears it ended");
    assert!(ended.contains("Ended: stopped"), "{ended}");
}

/// Stop works from whichever of a device's processes the person used (ADR 0007 decision 3): one that never ran the session, as an app does
/// that iOS stopped and started again for the Lock Screen's Stop, still ends it at Tower, by its id.
#[tokio::test]
async fn a_session_is_stopped_by_its_id_from_a_process_that_never_ran_it() {
    let (pilot, tower, _base, _engine, _link) = linked_broker().await;
    sqlx::query(
        "INSERT INTO sessions (id, device, owner, mode, seconds, accepted_at) VALUES ('elsewhere', 'pi', 'user_7', 'progress', 300, now())",
    )
    .execute(&tower.db)
    .await
    .unwrap();
    tower.devices.restore(tower_hub::kept::Open {
        id: "elsewhere".into(),
        device: "pi".into(),
        owner: "user_7".into(),
        ask: None,
        carry: None,
    });
    let (_, here) = pilot.send(Method::GET, "/api/sessions", None).await;
    assert!(here["session"].is_null() && here["progress"].is_null() && here["ask"].is_null(), "this process runs nothing: {here}");

    let (status, _) = pilot.send(Method::POST, "/api/sessions/stop", Some(json!({ "id": "elsewhere" }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    eventually("Tower hears it was stopped", async || {
        tower.devices.followed("elsewhere", "user_7", 0, Duration::from_millis(10)).await
            == tower_hub::devices::Heard::Ended { why: "stopped".into(), text: String::new() }
    })
    .await;
    eventually("and keeps it so", async || {
        sqlx::query_scalar::<_, Option<String>>("SELECT ended FROM sessions WHERE id = 'elsewhere'")
            .fetch_one(&tower.db)
            .await
            .unwrap()
            .as_deref()
            == Some("stopped")
    })
    .await;
}

/// Only a session's own device says what became of it: the link says which device speaks, and another's session is not its to accept or
/// end, in Tower's record or for the agent waiting on it.
#[tokio::test]
async fn a_device_speaks_only_of_its_own_sessions() {
    let (_pilot, tower, _base, _engine, _link) = linked_broker().await;
    sqlx::query("INSERT INTO sessions (id, device, owner, mode, seconds) VALUES ('theirs', 'pi', 'user_7', 'progress', 300)")
        .execute(&tower.db)
        .await
        .unwrap();
    tower.devices.restore(tower_hub::kept::Open {
        id: "theirs".into(),
        device: "pi".into(),
        owner: "user_7".into(),
        ask: None,
        carry: None,
    });
    use common::link::FollowState::{Ended, Started};
    assert!(!tower.session_said("elsewhere", "theirs", Started, 0, None, 0).await, "not another's to accept");
    assert!(!tower.session_said("elsewhere", "theirs", Ended, 0, Some("stopped".into()), 0).await, "nor to end");
    let kept: (bool, Option<String>) =
        sqlx::query_as("SELECT accepted_at IS NOT NULL, ended FROM sessions WHERE id = 'theirs'").fetch_one(&tower.db).await.unwrap();
    assert_eq!(kept, (false, None), "its record is as it was");
    assert_eq!(tower.devices.followed("theirs", "user_7", 0, Duration::from_millis(10)).await, tower_hub::devices::Heard::NoChange);
    assert!(tower.session_said("pi", "theirs", Ended, 0, Some("stopped".into()), 0).await, "its own device may");
    assert_eq!(
        tower.devices.followed("theirs", "user_7", 0, Duration::from_millis(10)).await,
        tower_hub::devices::Heard::Ended { why: "stopped".into(), text: String::new() }
    );
}

/// Tower keeps its sessions (ADR 0007 decision 6): what was asked, that the person accepted, how it ended, and nothing that passed through
/// it; one that restarts holds those still open, and ends those whose time ran out meanwhile.
#[tokio::test]
async fn tower_keeps_its_sessions_and_a_tower_that_restarts_holds_them() {
    let (pilot, tower, base, _engine, _link) = linked_broker().await;
    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("{base}/hub/mcp"), headers).await.unwrap();
    let args = |value: Value| value.as_object().unwrap().clone();
    let started = agent.call("follow", Some(args(json!({ "tool": "pi__headers", "seconds": 30 })))).await.unwrap();
    let text = started.content[0].as_text().unwrap().text.clone();
    let id = text.split("(session ").nth(1).and_then(|rest| rest.split(')').next()).expect(&text).to_owned();
    type Row = (String, String, String, Option<String>, i32, bool, bool, Option<String>);
    let row = async || -> Row {
        sqlx::query_as(
            "SELECT device, owner, mode, tool, seconds, ask IS NOT NULL, accepted_at IS NOT NULL, ended FROM sessions WHERE id = $1",
        )
        .bind(&id)
        .fetch_one(&tower.db)
        .await
        .unwrap()
    };
    let asked = row().await;
    assert_eq!(asked, ("pi".into(), "user_7".into(), "follow".into(), Some("pi__headers".into()), 30, true, false, None), "kept as asked");

    // A Tower that starts on the same database holds it, and offers the ask to the device again.
    let again = Tower::new(tower.db.clone(), key::load(&tower.db).await.unwrap());
    again.remember().await.unwrap();
    assert!(again.devices.holds("pi", &id), "held after a restart");

    // Accepted, then stopped: kept as the device said, with nothing of what it said in between.
    pilot.until("/api/sessions", |v| v["ask"]["tool"] == "broker__headers").await;
    pilot.send(Method::POST, "/api/sessions/accept", None).await;
    eventually("accepted is kept", async || row().await.6).await;
    assert!(!row().await.5, "an accepted ask is not offered again");
    pilot.send(Method::POST, "/api/sessions/stop", None).await;
    eventually("its end is kept", async || row().await.7.as_deref() == Some("stopped")).await;
    let columns: Vec<String> = sqlx::query_scalar("SELECT column_name::text FROM information_schema.columns WHERE table_name = 'sessions'")
        .fetch_all(&tower.db)
        .await
        .unwrap();
    assert!(!columns.iter().any(|c| c.contains("text") || c.contains("word") || c.contains("step")), "{columns:?}");

    // One whose time ran out while Tower was not running is ended as it starts, and not held.
    sqlx::query("INSERT INTO sessions (id, device, owner, mode, seconds, ask, asked_at) VALUES ('old', 'pi', 'user_7', 'progress', 30, '{}', now() - interval '1 hour')")
        .execute(&tower.db)
        .await
        .unwrap();
    let later = Tower::new(tower.db.clone(), key::load(&tower.db).await.unwrap());
    later.remember().await.unwrap();
    assert_eq!(later.devices.holder("old"), None, "not held");
    let ended: Option<String> = sqlx::query_scalar("SELECT ended FROM sessions WHERE id = 'old'").fetch_one(&tower.db).await.unwrap();
    assert_eq!(ended.as_deref(), Some(tower_hub::kept::RAN_OUT));

    // While Tower runs too: one whose time ran out, that no device said ended, is ended, and whoever waits on it hears why.
    sqlx::query("INSERT INTO sessions (id, device, owner, mode, seconds, asked_at) VALUES ('stale', 'pi', 'user_7', 'follow', 5, now() - interval '1 minute')")
        .execute(&tower.db)
        .await
        .unwrap();
    later.devices.restore(tower_hub::kept::Open {
        id: "stale".into(),
        device: "pi".into(),
        owner: "user_7".into(),
        ask: None,
        carry: None,
    });
    later.end_ran_out().await.unwrap();
    let heard = later.devices.followed("stale", "user_7", 0, Duration::from_millis(50)).await;
    assert_eq!(heard, tower_hub::devices::Heard::Ended { why: tower_hub::kept::RAN_OUT.into(), text: String::new() });

    // Many on a device at once (ADR 0011): asking another ends none.
    let session = |answer: rmcp::model::CallToolResult| {
        answer.content[0].as_text().unwrap().text.split("(session ").nth(1).and_then(|r| r.split(')').next()).unwrap().to_owned()
    };
    let first = session(agent.call("follow", Some(args(json!({ "tool": "pi__headers", "seconds": 30 })))).await.unwrap());
    let second = session(agent.call("follow", Some(args(json!({ "tool": "pi__headers", "seconds": 30 })))).await.unwrap());
    for id in [&first, &second] {
        let ended: Option<String> =
            sqlx::query_scalar("SELECT ended FROM sessions WHERE id = $1").bind(id).fetch_one(&tower.db).await.unwrap();
        assert_eq!(ended, None, "{id} runs");
        assert!(tower.devices.holds("pi", id));
    }
}

/// The tools an agent sees are made once for each change of them, and are made anew as soon as they change.
#[tokio::test]
async fn the_tools_are_listed_anew_when_they_change_and_not_otherwise() {
    let (pilot, tower, base, _engine, _link) = linked_broker().await;
    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("{base}/hub/mcp"), headers).await.unwrap();
    let names = |tools: Vec<rmcp::model::Tool>| tools.into_iter().map(|t| t.name.to_string()).collect::<Vec<_>>();
    assert_eq!(names(agent.tools().await.unwrap()), ["follow", "pi__change", "pi__headers", "progress"]);

    // Changed on the device without its saying so, it is not asked again: the list made before is what the agent gets.
    sqlx::query("UPDATE tools SET enabled = 0 WHERE connection = 'broker' AND name = 'change'").execute(&pilot.state.db).await.unwrap();
    assert_eq!(names(agent.tools().await.unwrap()), ["follow", "pi__change", "pi__headers", "progress"], "kept until a change");

    // Once Tower hears of a change, the next list is made anew from the device. The agent lists them when it hears of it, as agents do.
    tower.devices.notify();
    tokio::time::timeout(Duration::from_secs(5), agent.tools_changed()).await.expect("the agent hears the change");
    assert_eq!(names(agent.tools().await.unwrap()), ["follow", "pi__headers", "progress"], "made anew after a change");

    // A switch on the device says so itself, and the agent's next list has it at once.
    let switch = json!({ "connection": "broker", "tools": { "change": true } });
    assert_eq!(pilot.send(Method::POST, "/api/tool-switches", Some(switch)).await.0, StatusCode::NO_CONTENT);
    tokio::time::timeout(Duration::from_secs(5), agent.tools_changed()).await.expect("the agent hears the change");
    assert_eq!(names(agent.tools().await.unwrap()), ["follow", "pi__change", "pi__headers", "progress"], "a switch shows at once");
}

#[tokio::test]
async fn an_agent_follows_a_device_tool_as_it_changes() {
    let (pilot, _tower, base, _engine, _link) = linked_broker().await;
    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("{base}/hub/mcp"), headers).await.unwrap();
    let args = |value: Value| value.as_object().unwrap().clone();
    let started = agent.call("follow", Some(args(json!({ "tool": "pi__headers", "seconds": 30 })))).await.unwrap();
    assert_ne!(started.is_error, Some(true), "{started:?}");
    let text = started.content[0].as_text().unwrap().text.clone();
    assert!(text.contains("Asked the person"), "{text}");
    let id = text.split("(session ").nth(1).and_then(|rest| rest.split(')').next()).expect(&text).to_owned();
    // Nothing runs until the person accepts it on the device: the ask is shown, and there is no session yet.
    let asked = pilot.until("/api/sessions", |v| v["ask"]["tool"] == "broker__headers").await;
    assert!(asked["session"].is_null(), "{asked}");

    // The person accepts, and only then does the session run.
    let (status, _) = pilot.send(Method::POST, "/api/sessions/accept", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let running = pilot.until("/api/sessions", |v| v["session"]["tool"] == "broker__headers").await;
    assert!(running["ask"].is_null(), "{running}");

    // The next call waits for the tool's first word inside the same session.
    let next = agent.call("follow", Some(args(json!({ "session": id, "after": 0 })))).await.unwrap();
    assert_ne!(next.is_error, Some(true), "{next:?}");
    let text = next.content[0].as_text().unwrap().text.clone();
    assert!(text.contains("after 1"), "{text}");

    // The person's Stop ends it, and the agent hears why.
    let (status, _) = pilot.send(Method::POST, "/api/sessions/stop", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let ended = agent.call("follow", Some(args(json!({ "session": id, "after": 1 })))).await.unwrap();
    let text = ended.content[0].as_text().unwrap().text.clone();
    assert!(text.contains("Ended: stopped"), "{text}");
    let (_, after) = pilot.send(Method::GET, "/api/sessions", None).await;
    assert!(after["session"].is_null(), "{after}");

    // The ask, its words and its end changed no tool, so the agent was not told to list them again: every agent would, and the
    // list is as long as every device's tools.
    assert!(
        tokio::time::timeout(Duration::from_millis(500), agent.tools_changed()).await.is_err(),
        "a session's words are not a change of tools"
    );
}

/// Where the test says what a watched source would.
type Pushes = Arc<Mutex<Option<tokio::sync::mpsc::UnboundedSender<Result<Vec<rmcp::model::ContentBlock>, String>>>>>;

/// A source that says its own changes: what it says is what a follow hears, and the tool is not read again and again meanwhile.
struct Pushing {
    pushes: Pushes,
    calls: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl pilot::adapter::Adapter for Pushing {
    async fn open(
        &self,
        _: &str,
        _: &pilot::connections::Target,
    ) -> Result<Arc<dyn pilot::adapter::Session>, pilot::adapter::AdapterError> {
        Ok(Arc::new(Pushing { pushes: self.pushes.clone(), calls: self.calls.clone() }))
    }
}

#[async_trait::async_trait]
impl pilot::adapter::Session for Pushing {
    async fn tools(&self) -> Result<Vec<rmcp::model::Tool>, pilot::adapter::AdapterError> {
        Ok(vec![serde_json::from_value(json!({ "name": "where", "inputSchema": { "type": "object" } })).unwrap()])
    }

    async fn call(
        &self,
        _: &str,
        _: Option<rmcp::model::JsonObject>,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<rmcp::model::CallToolResult, pilot::adapter::AdapterError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(rmcp::model::CallToolResult::success(vec![rmcp::model::ContentBlock::text("asked")]))
    }

    fn watch(&self, _: &str, _: Option<&rmcp::model::JsonObject>) -> Option<pilot::adapter::Watch> {
        let (said, watch) = tokio::sync::mpsc::unbounded_channel();
        *self.pushes.lock().unwrap() = Some(said);
        Some(watch)
    }
}

#[tokio::test]
async fn a_followed_source_that_says_its_changes_is_not_read_over_and_over() {
    let (pushes, calls) = (Arc::new(Mutex::new(None)), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
    let source = Pushing { pushes: pushes.clone(), calls: calls.clone() };
    let pilot = Pilot::with(|_| Arc::new(source)).await;
    let at = free_port().await;
    let tower = start_tower(at).await;
    let _link = link(&pilot, "phone", at);
    connect(&pilot, "place", "http://place.invalid").await;
    eventually("Tower routes place", async || tower.devices.serving_connection("place").is_some()).await;

    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("http://{at}/hub/mcp"), headers).await.unwrap();
    let args = |value: Value| value.as_object().unwrap().clone();
    let started = agent.call("follow", Some(args(json!({ "tool": "phone__where", "seconds": 30 })))).await.unwrap();
    let text = started.content[0].as_text().unwrap().text.clone();
    let id = text.split("(session ").nth(1).and_then(|rest| rest.split(')').next()).expect(&text).to_owned();
    pilot.until("/api/sessions", |v| v["ask"]["tool"] == "place__where").await;
    pilot.send(Method::POST, "/api/sessions/accept", None).await;
    pilot.until("/api/sessions", |v| v["session"]["tool"] == "place__where").await;
    let said = || pushes.lock().unwrap().clone().expect("it is watched");

    // Each change the source says is heard once, in order; saying the same again is no change.
    let next = async |after: u64| {
        let heard = agent.call("follow", Some(args(json!({ "session": id, "after": after })))).await.unwrap();
        heard.content[0].as_text().unwrap().text.clone()
    };
    said().send(Ok(vec![rmcp::model::ContentBlock::text("home")])).unwrap();
    let first = next(0).await;
    assert!(first.starts_with("home") && first.contains("after 1"), "{first}");
    said().send(Ok(vec![rmcp::model::ContentBlock::text("home")])).unwrap();
    said().send(Ok(vec![rmcp::model::ContentBlock::text("work")])).unwrap();
    let second = next(1).await;
    assert!(second.starts_with("work") && second.contains("after 2"), "{second}");

    // Nothing was read meanwhile: the source said it all.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0, "a watched tool is not called");

    // The source says why it cannot go on, and the follow ends with that.
    said().send(Err("the place is not known any more".into())).unwrap();
    let ended = next(2).await;
    assert!(ended.contains("Ended: the place is not known any more"), "{ended}");
}

#[tokio::test]
async fn an_agent_reports_progress_and_the_person_sees_it() {
    let (pilot, tower, base, _engine, _link) = linked_broker().await;
    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("{base}/hub/mcp"), headers).await.unwrap();
    let args = |value: Value| value.as_object().unwrap().clone();
    let started = agent.call("progress", Some(args(json!({ "device": "pi", "seconds": 30 })))).await.unwrap();
    assert_ne!(started.is_error, Some(true), "{started:?}");
    let text = started.content[0].as_text().unwrap().text.clone();
    assert!(text.contains("Asked the person"), "{text}");
    let id = text.split("(session ").nth(1).and_then(|rest| rest.split(')').next()).expect(&text).to_owned();

    // Nothing shows until the person accepts it on the device: the ask is there, and no progress is showing yet.
    let asked = pilot.until("/api/sessions", |v| v["ask"]["mode"] == "progress").await;
    assert!(asked["progress"].is_null(), "{asked}");

    // The person accepts, and only then does the device show the progress.
    let (status, _) = pilot.send(Method::POST, "/api/sessions/accept", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let showing = pilot.until("/api/sessions", |v| !v["progress"].is_null()).await;
    assert!(showing["ask"].is_null(), "{showing}");

    // The agent's step is what the person reads on the device.
    let step = agent.call("progress", Some(args(json!({ "session": id, "text": "the first step" })))).await.unwrap();
    assert_ne!(step.is_error, Some(true), "{step:?}");
    let shown = pilot.until("/api/sessions", |v| v["progress"]["text"] == "the first step").await;
    assert!(shown["session"].is_null(), "{shown}");

    // Tower heard it was accepted: a link that connects now, as a phone's does whenever it wakes, is not asked again.
    tower.devices.reoffer("pi");
    tower.devices.notify();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (_, again) = pilot.send(Method::GET, "/api/sessions", None).await;
    assert!(again["ask"].is_null() && again["progress"]["text"] == "the first step", "asked again: {again}");

    // The agent is done, and the device stops showing it.
    let done = agent.call("progress", Some(args(json!({ "session": id })))).await.unwrap();
    assert_ne!(done.is_error, Some(true), "{done:?}");
    let after = pilot.until("/api/sessions", |v| v["progress"].is_null()).await;
    assert!(after["ask"].is_null(), "{after}");

    // A step sent after that hears the session ended, rather than going nowhere.
    let late = agent.call("progress", Some(args(json!({ "session": id, "text": "one too many" })))).await.unwrap();
    assert_ne!(late.is_error, Some(true), "{late:?}");
    assert!(late.content[0].as_text().unwrap().text.contains("ended"), "{late:?}");
}

/// While its device sleeps, a session's steps go where the device said, sealed with its key (ADR 0007 decisions 2, 4 and 5): the front
/// sees only sealed bytes, then that it ended; Tower keeps where to, and forgets it once it ended.
#[tokio::test]
async fn a_sessions_steps_go_sealed_where_its_device_said() {
    let (pilot, tower, base, _engine, _link) = linked_broker().await;
    let (took, mut posted) = tokio::sync::mpsc::unbounded_channel::<Value>();
    async fn take(
        axum::extract::State(took): axum::extract::State<tokio::sync::mpsc::UnboundedSender<Value>>,
        axum::Json(v): axum::Json<Value>,
    ) {
        took.send(v).ok();
    }
    let front = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/device/activity/opaque", front.local_addr().unwrap());
    tokio::spawn(
        axum::serve(front, axum::Router::new().route("/device/activity/opaque", axum::routing::post(take)).with_state(took)).into_future(),
    );

    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("{base}/hub/mcp"), headers).await.unwrap();
    let args = |value: Value| value.as_object().unwrap().clone();
    let started = agent.call("progress", Some(args(json!({ "device": "pi", "seconds": 60 })))).await.unwrap();
    let text = started.content[0].as_text().unwrap().text.clone();
    let id = text.split("(session ").nth(1).and_then(|rest| rest.split(')').next()).expect(&text).to_owned();
    pilot.until("/api/sessions", |v| v["ask"]["mode"] == "progress").await;
    pilot.send(Method::POST, "/api/sessions/accept", None).await;
    pilot.until("/api/sessions", |v| !v["progress"].is_null()).await;
    agent.call("progress", Some(args(json!({ "session": id, "text": "before it said where" })))).await.unwrap();

    const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
    let bad = pilot.send(Method::POST, "/api/sessions/carry", Some(json!({ "id": id, "address": address, "key": "AAEC" }))).await.0;
    assert_eq!(bad, StatusCode::BAD_REQUEST, "a key that is not one");
    let said = pilot.send(Method::POST, "/api/sessions/carry", Some(json!({ "id": id, "address": address, "key": KEY }))).await.0;
    assert_eq!(said, StatusCode::NO_CONTENT);

    let sealer = pilot::secrets::Sealer::from_base64(KEY).unwrap();
    let mut next_step = async || {
        let post = tokio::time::timeout(Duration::from_secs(10), posted.recv()).await.expect("the front is posted to").unwrap();
        let sealed = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, post["sealed"].as_str().expect("a step")).unwrap();
        String::from_utf8(sealer.open(&id, &sealed).expect("it opens with the device's key, as this session's")).unwrap()
    };
    assert_eq!(next_step().await, "before it said where", "the latest step goes as soon as it knows where");
    agent.call("progress", Some(args(json!({ "session": id, "text": "the second step" })))).await.unwrap();
    assert_eq!(next_step().await, "the second step");
    let kept = || sqlx::query_scalar::<_, Option<String>>("SELECT address FROM sessions WHERE id = $1").bind(&id).fetch_one(&tower.db);
    assert_eq!(kept().await.unwrap().as_deref(), Some(address.as_str()), "kept for a Tower that restarts");
    let restored = tower_hub::kept::open(&tower.db).await.unwrap().into_iter().find(|open| open.id == id).expect("open");
    assert_eq!(
        restored.carry,
        Some(tower_hub::kept::Carry { address: address.clone(), key: KEY.into() }),
        "and a Tower that restarts has it"
    );

    agent.call("progress", Some(args(json!({ "session": id })))).await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(10), posted.recv()).await.unwrap().unwrap();
    assert_eq!(end, json!({ "end": true }));
    eventually("forgotten once it ended", async || kept().await.unwrap().is_none()).await;
}

/// A tool is named by its device (ADR 0008): two devices with a connection of the same name each keep their tools, and a call goes to the
/// device its name says, whichever links first or last.
#[tokio::test]
async fn two_devices_with_a_connection_of_the_same_name_each_keep_their_tools() {
    let (pilot, tower, base, _engine, _link) = linked_broker().await;
    let at: SocketAddr = base.trim_start_matches("http://").parse().unwrap();
    let other = Pilot::start().await;
    let (_other_engine, url) = TestEngine::serve(true).await;
    connect(&other, "broker", &url).await;
    let _other_link = link(&other, "home", at);
    eventually("both are linked", async || tower.devices.linked() == ["home", "pi"]).await;

    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let agent = Upstream::connect(&format!("{base}/hub/mcp"), headers).await.unwrap();
    let mut names: Vec<String> = agent.tools().await.unwrap().into_iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(names, ["follow", "home__change", "home__headers", "pi__change", "pi__headers", "progress"]);
    agent.call("home__headers", None).await.unwrap();
    let used = async |p: &Pilot| p.send(Method::GET, "/api/usage", None).await.1["items"].as_array().map_or(0, Vec::len);
    assert_eq!((used(&other).await, used(&pilot).await), (1, 0), "home's went to home");
    agent.call("pi__headers", None).await.unwrap();
    assert_eq!(used(&pilot).await, 1, "and pi's to pi");
    let missing = agent.call("nowhere__headers", None).await.unwrap_err().to_string();
    assert!(missing.contains("is not available"), "{missing}");
}

/// By connecting alone, on either protocol: what every agent is told, and the skill for those that take one.
#[tokio::test]
async fn an_agent_is_told_how_to_use_the_devices() {
    let (_pilot, _tower, base, _engine, _link) = linked_broker().await;
    let newer = |method: &str, mut params: Value| {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "t", "version": "0" },
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let request = reqwest::Client::new()
            .post(format!("{base}/hub/mcp"))
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2026-07-28")
            .header("mcp-method", method)
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }));
        let request = match params["uri"].as_str() {
            Some(uri) => request.header("mcp-name", uri),
            None => request,
        };
        async move {
            let text = request.send().await.unwrap().text().await.unwrap();
            let json = text.lines().find_map(|l| l.strip_prefix("data: ").filter(|d| d.starts_with('{'))).unwrap_or(&text);
            serde_json::from_str::<Value>(json).unwrap_or_else(|_| panic!("{text}"))
        }
    };
    let hello = newer("server/discover", json!({})).await;
    assert!(hello["result"]["capabilities"]["extensions"]["io.modelcontextprotocol/skills"].is_object(), "{hello}");
    let start: String = hello["result"]["instructions"].as_str().unwrap().chars().take(512).collect();
    assert!(start.contains("waits for their tap") && start.contains("Ask once"), "some clients read no further: {start}");

    let skills = newer("skills/list", json!({})).await;
    let skill = &skills["result"]["skills"][0];
    assert_eq!(skill["frontmatter"]["name"], "waypoint", "{skills}");
    assert_eq!(newer("skills/get", json!({ "uri": skill["uri"] })).await["result"]["skill"], *skill);
    let read = newer("resources/read", json!({ "uri": skill["uri"] })).await;
    let text = read["result"]["contents"][0]["text"].as_str().unwrap();
    assert_eq!(skill["resources"][0]["size"], text.len(), "the file is the one that was listed");

    let older = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}});
    let request = reqwest::Client::new().post(format!("{base}/hub/mcp")).header("accept", "application/json, text/event-stream");
    assert!(request.json(&older).send().await.unwrap().text().await.unwrap().contains("waits for their tap"));
}

#[tokio::test]
async fn consumers_read_the_event_log_by_pull_and_by_stream() {
    let (_pilot, _tower, base, engine, _link) = linked_broker().await;
    let notice = json!({ "kind": "order", "title": "AAPL filled", "body": "10 at 200" });
    engine.raise_notice("e1", "order.filled", "AAPL", Some(notice.clone()));
    let http = reqwest::Client::new();
    let mut pulled = Value::Null;
    for _ in 0..200 {
        pulled = http.get(format!("{base}/hub/events?after=0")).send().await.unwrap().json().await.unwrap();
        if !pulled["items"].as_array().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let first = &pulled["items"][0];
    assert_eq!((first["device"].as_str(), first["source"].as_str(), first["event_id"].as_str()), (Some("pi"), Some("broker"), Some("e1")));
    assert_eq!(first["notice"], notice, "the engine's notice reaches the log as given");
    let cursor = pulled["next"].as_i64().unwrap();

    // A stream resumes after the cursor it is given, and delivers what is committed later.
    let mut stream =
        http.get(format!("{base}/hub/events/stream")).header("last-event-id", cursor.to_string()).send().await.unwrap().bytes_stream();
    engine.raise("e2", "order.filled", "MSFT");
    let mut seen = String::new();
    let read = async {
        use futures_util::StreamExt;
        while !seen.contains("\"e2\"") {
            seen.push_str(&String::from_utf8_lossy(&stream.next().await.unwrap().unwrap()));
        }
    };
    tokio::time::timeout(Duration::from_secs(5), read).await.expect("the stream delivers the later notice");
    assert!(!seen.contains("\"e1\""), "the stream starts after the cursor: {seen}");
    assert!(seen.contains(&format!("id: {}", cursor + 1)), "{seen}");
}

/// The person's Stop shows in the Hub: a stopped device stays linked, and is listed as stopped until they resume.
#[tokio::test]
async fn a_stopped_device_is_listed_as_stopped_until_it_resumes() {
    let (pilot, _tower, base, _engine, _link) = linked_broker().await;
    let http = reqwest::Client::new();
    let status = async || -> String {
        let devices: Value = http.get(format!("{base}/hub/api/devices")).send().await.unwrap().json().await.unwrap();
        devices["items"][0]["status"].as_str().unwrap_or_default().to_owned()
    };
    assert_eq!(status().await, "online");
    pilot.state.activity.set_stopped(true);
    eventually("the Hub lists it as stopped", async || status().await == "stopped").await;
    pilot.state.activity.set_stopped(false);
    eventually("the Hub lists it as online again", async || status().await == "online").await;
}
#[tokio::test]
async fn apps_and_management_reach_the_device_through_the_hub() {
    let (pilot, _tower, base, _engine, _link) = linked_broker().await;
    let http = reqwest::Client::new();

    let answer =
        http.post(format!("{base}/hub/apps/broker/orders/7?full=1")).header(CALLER_HEADER, "user_7").body("hello").send().await.unwrap();
    assert_eq!(answer.status(), 200);
    let seen: Value = answer.json().await.unwrap();
    assert_eq!(
        (seen["path"].as_str(), seen["body"].as_str(), seen["headers"]["x-user"].as_str()),
        (Some("/app/orders/7"), Some("hello"), Some("user_7"))
    );
    assert_eq!(http.get(format!("{base}/hub/apps/maps/")).send().await.unwrap().status(), 503);

    let listed: Value = http.get(format!("{base}/hub/api/connections")).send().await.unwrap().json().await.unwrap();
    assert_eq!((listed["items"][0]["name"].as_str(), listed["items"][0]["device"].as_str()), (Some("broker"), Some("pi")));
    let devices: Value = http.get(format!("{base}/hub/api/devices")).send().await.unwrap().json().await.unwrap();
    let pi = &devices["items"][0];
    assert_eq!((pi["id"].as_str(), pi["status"].as_str(), pi["kind"].as_str()), (Some("pi"), Some("online"), Some("cloud")));
    assert_eq!((&pi["connections"], &pi["services"], &pi["apps"]), (&json!(["broker"]), &json!(["broker"]), &json!(["broker"])));
    assert!(pi["last_seen"].is_i64(), "a linked device is recorded");

    // A cloud device made in the workspace waits until it links; it is listed, and can be forgotten. Any other joins with its code.
    let waiting = json!({ "kind": "cloud", "wait_secs": 3600 });
    assert_eq!(http.put(format!("{base}/hub/api/devices/office")).json(&waiting).send().await.unwrap().status(), 201);
    assert_eq!(http.put(format!("{base}/hub/api/devices/office")).json(&waiting).send().await.unwrap().status(), 409);
    let image = json!({ "kind": "pi", "wait_secs": 3600 });
    assert_eq!(http.put(format!("{base}/hub/api/devices/pi-new")).json(&image).send().await.unwrap().status(), 400, "no more Pi images");
    let devices: Value = http.get(format!("{base}/hub/api/devices")).send().await.unwrap().json().await.unwrap();
    let new = devices["items"].as_array().unwrap().iter().find(|d| d["id"] == "office").expect("listed");
    assert_eq!((new["status"].as_str(), new["kind"].as_str(), &new["connections"]), (Some("waiting"), Some("cloud"), &json!([])));
    assert_eq!(http.delete(format!("{base}/hub/api/devices/office")).send().await.unwrap().status(), 204);
    assert_eq!(http.delete(format!("{base}/hub/api/devices/home")).send().await.unwrap().status(), 400);

    // Switched off through the hub, a connection offers nothing until it is on again.
    for on in [false, true] {
        let switched = http.patch(format!("{base}/hub/api/connections/broker")).json(&json!({ "enabled": on })).send().await.unwrap();
        assert_eq!(switched.status(), 204);
        let listed: Value = http.get(format!("{base}/hub/api/connections")).send().await.unwrap().json().await.unwrap();
        assert_eq!(listed["items"].as_array().unwrap().iter().find(|c| c["name"] == "broker").unwrap()["enabled"], on);
        let (_, offered) = pilot.send(Method::GET, "/api/tools/offered", None).await;
        assert_eq!(offered["tools"].as_array().unwrap().is_empty(), !on, "{offered}");
    }

    // A connection no device offers as a service needs a device named; then it is made there.
    let (_other_engine, other) = TestEngine::serve(true).await;
    let raw = json!({ "name": "raw", "url": other, "auth": { "kind": "none" } });
    assert_eq!(http.post(format!("{base}/hub/api/connections")).json(&raw).send().await.unwrap().status(), 404);
    assert_eq!(http.post(format!("{base}/hub/api/connections?device=pi")).json(&raw).send().await.unwrap().status(), 200);
    pilot.until("/api/connections", |b| b["items"].as_array().unwrap().iter().any(|i| i["name"] == "raw")).await;
    assert_eq!(http.delete(format!("{base}/hub/api/connections/broker")).send().await.unwrap().status(), 204);
    pilot.until("/api/connections", |b| b["items"].as_array().unwrap().iter().all(|i| i["name"] != "broker")).await;
}

/// An agent on the older protocol: it initializes, and hears changes on its session.
#[derive(Clone, Default)]
struct OlderAgent {
    heard: std::sync::Arc<tokio::sync::Notify>,
}

impl rmcp::ClientHandler for OlderAgent {
    fn get_info(&self) -> rmcp::model::ClientConfig {
        rmcp::model::ClientConfig::default()
    }

    async fn on_tool_list_changed(&self, _: rmcp::service::NotificationContext<rmcp::RoleClient>) {
        self.heard.notify_one();
    }
}

#[tokio::test]
async fn an_agent_on_the_older_protocol_hears_changes_on_its_session() {
    use rmcp::{
        model::ProtocolVersion,
        service::{ClientLifecycleMode, ClientServiceExt},
        transport::StreamableHttpClientTransport,
    };
    let (_pilot, tower, base, _engine, _link) = linked_broker().await;
    let agent = OlderAgent::default();
    // An older client knows only the initialize handshake.
    let transport = StreamableHttpClientTransport::from_uri(format!("{base}/hub/mcp"));
    let session = agent.clone().serve_with_lifecycle(transport, ClientLifecycleMode::Initialize).await.unwrap();
    assert_eq!(session.peer_info().unwrap().protocol_version, ProtocolVersion::V_2025_11_25);
    let tools = session.list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 4);

    tower.devices.notify();
    tokio::time::timeout(Duration::from_secs(5), agent.heard.notified()).await.expect("the older agent hears the change");
}

#[tokio::test]
async fn icons_go_through_the_hub_to_the_device_that_keeps_them() {
    let (_pilot, _tower, base, _engine, _link) = linked_broker().await;
    let http = reqwest::Client::new();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#.to_vec();
    // With one device linked, an upload needs no device named.
    let uploaded = http
        .put(format!("{base}/hub/api/icons/grafana?mono=true"))
        .header("content-type", "image/svg+xml")
        .body(svg.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(uploaded.status(), StatusCode::NO_CONTENT);
    let listed: Value = http.get(format!("{base}/hub/api/icons")).send().await.unwrap().json().await.unwrap();
    assert_eq!(listed["items"], json!([{ "name": "grafana", "content_type": "image/svg+xml", "mono": true, "device": "pi" }]));
    let served = http.get(format!("{base}/hub/api/icons/grafana")).send().await.unwrap();
    assert_eq!(served.headers()["content-type"], "image/svg+xml");
    assert_eq!(served.bytes().await.unwrap().to_vec(), svg);
    assert_eq!(http.get(format!("{base}/hub/api/icons/nothing")).send().await.unwrap().status(), StatusCode::NOT_FOUND);
}

/// A provider that signs in whoever asks: it registers any client, and answers any code with the tokens of a person who has devices here.
async fn provider() -> String {
    use axum::{Json, Router, routing::get, routing::post};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let metadata = json!({ "issuer": url, "authorization_endpoint": format!("{url}/authorize"), "token_endpoint": format!("{url}/token"),
                           "registration_endpoint": format!("{url}/register"), "response_types_supported": ["code"],
                           "code_challenge_methods_supported": ["S256"], "scopes_supported": ["openid"] });
    let id_token = format!("x.{}.x", base64_url(br#"{"email":"me@example.com"}"#));
    let tokens =
        json!({ "access_token": "device-token", "token_type": "Bearer", "expires_in": 3600, "refresh_token": "r", "id_token": id_token });
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(async move || Json(metadata)))
        .route(
            "/register",
            post(async |Json(asked): Json<Value>| Json(json!({ "client_id": "c1", "redirect_uris": asked["redirect_uris"] }))),
        )
        .route("/token", post(async move || Json(tokens)));
    tokio::spawn(axum::serve(listener, app).into_future());
    url
}

fn base64_url(bytes: &[u8]) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Takes a device's own token and no other.
struct DeviceTokens;

#[async_trait::async_trait]
impl CallerIdentity for DeviceTokens {
    async fn identify(&self, headers: &axum::http::HeaderMap) -> anyhow::Result<Principal> {
        anyhow::ensure!(headers["authorization"] == "Bearer device-token", "another token");
        Ok(Principal { person: "user_a".into(), agent: Some("c1".into()), workload: false })
    }
}

/// A Mac of the person's: its sign-in, and its link while `device` runs.
struct Mac {
    pilot: Pilot,
    login: Arc<pilot::login::Login>,
    address: String,
    /// For one that sleeps.
    wake: Option<String>,
}

impl Mac {
    async fn new(address: &str) -> Self {
        let pilot = Pilot::start().await;
        let sealer = pilot::secrets::Sealer::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").unwrap();
        let (db, sign_in) = (pilot.state.db.clone(), pilot.state.sign_in.clone());
        let login = Arc::new(pilot::login::Login::new(db, sealer, sign_in, address, "waypoint:/signed-in".into()));
        Self { pilot, login, address: address.into(), wake: None }
    }

    fn link(&self, id: &str) -> JoinHandle<()> {
        let device =
            pilot::link::Device { id: id.into(), kind: Some("mac".into()), login: Some(self.login.clone()), wake: self.wake.clone() };
        pilot::link::spawn(self.pilot.state.clone(), self.pilot.app.clone(), http1(), device, self.address.clone())
    }

    /// What the browser would do: it is sent to the provider, and returns with a code. Through the device's sign-in API (ADR 0009), as its
    /// app and the Hub do.
    async fn sign_in(&self) {
        let api = pilot::login::routes(self.login.clone(), self.pilot.state.signals.clone());
        let call = async |method: Method, path: &str, body: Option<Value>| {
            let request = axum::http::Request::builder().method(method).uri(path).header("content-type", "application/json");
            let body = body.map_or_else(axum::body::Body::empty, |b| axum::body::Body::from(b.to_string()));
            let answer = tower::ServiceExt::oneshot(api.clone(), request.body(body).unwrap()).await.unwrap();
            let status = answer.status();
            let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX).await.unwrap();
            (status, serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null))
        };
        let url = |answer: &Value| reqwest::Url::parse(answer["url"].as_str().unwrap()).unwrap();
        let get = |asked: &reqwest::Url, key: &str| asked.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned()).unwrap();
        assert_ne!(call(Method::GET, "/api/sign-in", None).await.1["state"], "signed-in");

        // Begun from the Hub, the browser returns to the front, which gives the device what it returned with.
        let from_hub = url(&call(Method::POST, "/api/sign-in", Some(json!({ "return": "hub" }))).await.1);
        assert_eq!(get(&from_hub, "redirect_uri"), format!("{}/device/signed-in", self.address));
        assert_eq!(call(Method::GET, "/api/sign-in", None).await.1["state"], "signing-in");

        let asked = url(&call(Method::POST, "/api/sign-in", None).await.1);
        assert_eq!(
            (get(&asked, "redirect_uri").as_str(), get(&asked, "resource")),
            ("waypoint:/signed-in", format!("{}/device/link", self.address))
        );
        let wrong =
            call(Method::POST, "/api/sign-in/finish", Some(json!({ "returned": "waypoint:/signed-in?code=x&state=another" }))).await;
        assert_eq!(wrong.0, StatusCode::BAD_REQUEST, "another sign-in's answer was taken");
        let asked = url(&call(Method::POST, "/api/sign-in", None).await.1);
        let returned = format!("waypoint:/signed-in?code=x&state={}", get(&asked, "state"));
        assert_eq!(call(Method::POST, "/api/sign-in/finish", Some(json!({ "returned": returned }))).await.0, StatusCode::NO_CONTENT);
        let stands = call(Method::GET, "/api/sign-in", None).await.1;
        assert_eq!((stands["state"].as_str(), stands["account"].as_str()), (Some("signed-in"), Some("me@example.com")));
    }

    /// Signs out through the device's sign-in API, as its app and the Hub do.
    async fn sign_out(&self) -> StatusCode {
        let api = pilot::login::routes(self.login.clone(), self.pilot.state.signals.clone());
        let request = axum::http::Request::delete("/api/sign-in").body(axum::body::Body::empty()).unwrap();
        tower::ServiceExt::oneshot(api, request).await.unwrap().status()
    }

    async fn stands(&self, what: &str, check: impl Fn(&pilot::link::Linked) -> bool) {
        let mut linked = self.pilot.state.signals.linked.subscribe();
        let found = tokio::time::timeout(Duration::from_secs(10), linked.wait_for(check)).await.is_ok();
        assert!(found, "never {what}: {:?}", self.pilot.state.signals.linked.borrow());
    }
}

#[tokio::test]
async fn a_device_links_from_anywhere_once_its_person_signs_in() {
    use pilot::link::Linked;
    // Tower as `start_tower`, behind an address that says where to sign in.
    let db = PgPool::connect(&fresh_database().await).await.unwrap();
    MIGRATOR.run(&db).await.unwrap();
    let mut tower = Tower::new(db.clone(), key::load(&db).await.unwrap());
    tower.peers = Some(Arc::new(From(Mutex::new("")))); // it comes from no node of Tower's network
    tower.logins = Some(Arc::new(DeviceTokens));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let resource = json!({ "resource": format!("{address}/device/link"), "authorization_servers": [provider().await], "scopes_supported": ["openid"] });
    let gate = async |request: axum::extract::Request, next: axum::middleware::Next| {
        let link = request.uri().path() == common::link::LINK_PATH;
        if link && !request.headers().contains_key("authorization") {
            return axum::response::IntoResponse::into_response(StatusCode::UNAUTHORIZED);
        }
        next.run(request).await
    };
    let front = router(tower.clone())
        .route("/.well-known/oauth-protected-resource/device/link", axum::routing::get(async move || axum::Json(resource)))
        .layer(axum::middleware::from_fn(gate));
    tokio::spawn(axum::serve(listener, front.into_make_service_with_connect_info::<SocketAddr>()).into_future());

    let (first, second) = (Mac::new(&address).await, Mac::new(&address).await);
    let running = first.link("macbook");
    // Not signed in, it waits to be added in the Hub as well (ADR 0009): either is being asked to sign in.
    first.stands("asked to sign in", |l| matches!(l, Linked::SignedOut | Linked::Waiting(_))).await;
    first.sign_in().await;
    first.stands("linked", |l| *l == Linked::Yes).await;
    assert_eq!(first.login.account().await.unwrap().as_deref(), Some("me@example.com"));
    // Tower's requests travel in the WebSocket, a large answer too.
    let big = "x".repeat(1 << 20);
    let (_engine, url) = TestEngine::serve(true).await;
    let app = url.trim_end_matches("/mcp").to_owned() + "/app";
    let service = json!({ "display_name": "Broker", "url": url, "auth": { "kind": "none" }, "app_url": app });
    assert_eq!(first.pilot.send(Method::PUT, "/api/services/broker", Some(service)).await.0, StatusCode::OK);
    let echo = axum::http::Request::post("/apps/broker/x").body(axum::body::Body::from(big.clone())).unwrap();
    let answer = tower.devices.request("macbook", echo).await.unwrap();
    let answer: Value = serde_json::from_slice(&axum::body::to_bytes(answer.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(answer["body"].as_str().map(str::len), Some(big.len()));

    // Another Mac of the same name is told so; under its own it links.
    let other = second.link("macbook");
    second.sign_in().await;
    second.stands("refused", |l| matches!(l, Linked::No(why) if why.contains("another device named"))).await;
    other.abort();
    let _other = second.link("studio");
    eventually("both are linked", async || tower.devices.linked() == ["macbook", "studio"]).await;

    // Renamed, it is the same device; dialing while its last link still seems open, it takes that one's place.
    let renamed = first.link("air");
    eventually("its record goes with it", async || {
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM devices ORDER BY id").fetch_all(&db).await.unwrap();
        ids == ["air", "studio"]
    })
    .await;
    running.abort();
    let again = first.link("air");
    // That it holds is Tower's to say: two link tasks share this one Pilot's link state, as no app has them, and the one replaced may say
    // it is down after the new one said it is up.
    eventually("the new link holds", async || tower.devices.linked() == ["air", "studio"]).await;
    renamed.abort();

    // Removed, it is signed out and stays away, though its token is still good; signing in makes it new.
    let removed = reqwest::Client::new().delete(format!("{address}/hub/api/devices/air")).send().await.unwrap();
    assert_eq!(removed.status(), 204);
    first.stands("signed out", |l| matches!(l, Linked::SignedOut | Linked::Waiting(_))).await;
    assert_eq!(first.login.account().await.unwrap(), None);
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM devices").fetch_all(&db).await.unwrap();
    assert_eq!(ids, ["studio"], "a removed device is not listed again");
    first.sign_in().await;
    eventually("it is back", async || tower.devices.linked() == ["air", "studio"]).await;
    again.abort();
}

/// Tower at a new address, where a device's token is taken as `a_device_links_from_anywhere_once_its_person_signs_in` has it.
async fn signed_in_tower(db: &PgPool) -> (Tower, String) {
    let mut tower = Tower::new(db.clone(), key::load(db).await.unwrap());
    tower.remember().await.unwrap();
    tower.logins = Some(Arc::new(DeviceTokens));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let resource = json!({ "resource": format!("{address}/device/link"), "authorization_servers": [provider().await], "scopes_supported": ["openid"] });
    let front = router(tower.clone())
        .route("/.well-known/oauth-protected-resource/device/link", axum::routing::get(async move || axum::Json(resource)));
    tokio::spawn(axum::serve(listener, front.into_make_service_with_connect_info::<SocketAddr>()).into_future());
    (tower, address)
}

/// A device that is not signed in waits with a code; its person claims it in the Hub and signs it in from there, through its own sign-in
/// API, and it links (ADR 0009). Waiting, it is reached only for signing in.
#[tokio::test]
async fn a_device_waits_with_a_code_and_is_signed_in_from_the_hub() {
    use pilot::link::Linked;
    let db = PgPool::connect(&fresh_database().await).await.unwrap();
    MIGRATOR.run(&db).await.unwrap();
    let (tower, address) = signed_in_tower(&db).await;
    let headless = Mac::new(&address).await;
    let _link = headless.link("nas");
    headless.stands("waiting with a code", |l| matches!(l, Linked::Waiting(_))).await;
    let Linked::Waiting(code) = headless.pilot.state.signals.linked.borrow().clone() else { unreachable!() };
    assert!(tower.devices.linked().is_empty(), "waiting, it is no device of Tower's");

    let hub = reqwest::Client::new();
    let post = async |path: &str, body: Value| hub.post(format!("{address}{path}")).json(&body).send().await.unwrap();
    assert_eq!(post("/hub/api/waiting", json!({ "code": "AAAA-2222" })).await.status(), StatusCode::NOT_FOUND, "no device has that code");
    let claimed = post("/hub/api/waiting", json!({ "code": code.to_lowercase() })).await;
    assert_eq!(claimed.status(), StatusCode::OK);
    assert_eq!(claimed.json::<Value>().await.unwrap(), json!({ "code": code, "device": "nas" }), "claimed, as typed");
    let listed: Value = hub.get(format!("{address}/hub/api/waiting")).send().await.unwrap().json().await.unwrap();
    assert_eq!(listed["items"], json!([{ "code": code, "device": "nas" }]));
    let other = hub.get(format!("{address}/hub/api/waiting/{code}/tools")).send().await.unwrap();
    assert_eq!(other.status(), StatusCode::NOT_FOUND, "nothing but its sign-in is reached");

    let begun: Value = post(&format!("/hub/api/waiting/{code}/sign-in"), json!({ "return": "hub" })).await.json().await.unwrap();
    let asked = reqwest::Url::parse(begun["url"].as_str().unwrap()).unwrap();
    let get = |key: &str| asked.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned()).unwrap();
    assert_eq!(get("redirect_uri"), format!("{address}/device/signed-in"), "back to the front, which gives it to the Hub");
    let returned = format!("{address}/device/signed-in?code=x&state={}", get("state"));
    let finished = post(&format!("/hub/api/waiting/{code}/sign-in/finish"), json!({ "returned": returned })).await;
    assert_eq!(finished.status(), StatusCode::NO_CONTENT);
    headless.stands("linked", |l| *l == Linked::Yes).await;
    eventually("it is a device of Tower's", async || tower.devices.linked() == ["nas"]).await;
    eventually("and waits no more", async || tower.waiting.claimed().is_empty()).await;

    // A wait handed on as claimed comes with its person's sign-in, which a Tower with no auth layer takes from nobody.
    let handed = hub
        .get(format!("{address}/device/wait"))
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .header(common::link::CLAIMED_HEADER, "KTRM-4821")
        .send()
        .await
        .unwrap();
    assert_eq!(handed.status(), StatusCode::UNAUTHORIZED);
}

/// Signed out by its person (ADR 0009), a device that sleeps says so first: Tower forgets how to wake it and what it offered, shows it signed
/// out, and lists none of its tools, until it next links.
#[tokio::test]
async fn a_device_signed_out_is_neither_listed_nor_woken() {
    let db = PgPool::connect(&fresh_database().await).await.unwrap();
    MIGRATOR.run(&db).await.unwrap();
    let (tower, address) = signed_in_tower(&db).await;
    let mut phone = Mac::new(&address).await;
    phone.wake = Some("http://127.0.0.1:9/wake".into());
    let (_engine, url) = TestEngine::serve(true).await;
    connect(&phone.pilot, "broker", &url).await;
    phone.sign_in().await;
    let link = phone.link("iphone");
    eventually("it says what it offers", async || {
        sqlx::query_scalar("SELECT offers IS NOT NULL FROM devices WHERE id = 'iphone'").fetch_optional(&db).await.unwrap() == Some(true)
    })
    .await;
    let status = async || tower_hub::records::all(&db).await.unwrap().into_iter().find(|r| r.id == "iphone").map(|r| r.status);

    assert_eq!(phone.sign_out().await, StatusCode::NO_CONTENT);
    link.abort(); // as the app lets go of Pilot once signed out: at once
    eventually("it is not held, so not woken", async || !tower.devices.knows("iphone")).await;
    assert!(tower.devices.offered_asleep(None).is_empty(), "none of its tools are listed");
    assert_eq!(status().await.as_deref(), Some("signed-out"));
    let kept: (bool, bool) =
        sqlx::query_as("SELECT wake IS NULL, offers IS NULL FROM devices WHERE id = 'iphone'").fetch_one(&db).await.unwrap();
    assert_eq!(kept, (true, true), "how to wake it and what it offered are forgotten");

    // A Tower that starts anew does not hold it either; signed in again, it links and is no longer signed out.
    let again = Tower::new(db.clone(), key::load(&db).await.unwrap());
    again.remember().await.unwrap();
    assert!(!again.devices.knows("iphone"));
    phone.sign_in().await;
    let _link = phone.link("iphone");
    eventually("it links again", async || tower.devices.linked() == ["iphone"]).await;
    eventually("and is no longer signed out", async || status().await.as_deref() != Some("signed-out")).await;
}

#[tokio::test]
async fn a_sleeping_device_keeps_its_tools_and_is_woken_to_use_them() {
    let db = PgPool::connect(&fresh_database().await).await.unwrap();
    MIGRATOR.run(&db).await.unwrap();
    let (tower, address) = signed_in_tower(&db).await;
    let mut phone = Mac::new(&address).await;
    // Whoever sends its notifications: posted to, it says so here, and the phone links.
    let (called, mut calls) = tokio::sync::mpsc::unbounded_channel();
    let caller = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    phone.wake = Some(format!("http://{}/wake", caller.local_addr().unwrap()));
    let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let answers = gone.clone();
    let wake = axum::routing::post(async move || {
        called.send(()).unwrap();
        if answers.load(std::sync::atomic::Ordering::SeqCst) { StatusCode::GONE } else { StatusCode::ACCEPTED }
    });
    tokio::spawn(axum::serve(caller, axum::Router::new().route("/wake", wake)).into_future());

    let (_engine, url) = TestEngine::serve(true).await;
    connect(&phone.pilot, "broker", &url).await;
    let deny = json!({ "agent": "bot", "connection": "broker", "tool": "headers", "effect": "deny" });
    assert_eq!(phone.pilot.send(Method::POST, "/api/rules", Some(deny)).await.0, StatusCode::NO_CONTENT);
    phone.sign_in().await;
    let awake = phone.link("iphone");
    eventually("it says what it offers", async || {
        sqlx::query_scalar("SELECT offers IS NOT NULL FROM devices WHERE id = 'iphone'").fetch_optional(&db).await.unwrap() == Some(true)
    })
    .await;

    let names = |offers: Vec<(String, Vec<rmcp::model::Tool>)>| -> Vec<String> {
        offers.into_iter().flat_map(|(_, tools)| tools).map(|t| t.name.to_string()).collect()
    };
    awake.abort();
    eventually("it sleeps", async || tower.devices.linked().is_empty()).await;
    assert_eq!(names(tower.devices.offered_asleep(None)), ["change", "headers"]);
    assert_eq!(names(tower.devices.offered_asleep(Some("bot"))), ["change"], "a denied tool is not listed because its device sleeps");
    assert_eq!(names(tower.devices.offered_asleep(Some("new"))), ["change", "headers"]);
    let listed: Value = reqwest::get(format!("{address}/hub/api/tools?detail=name")).await.unwrap().json().await.unwrap();
    assert_eq!(listed["items"].as_array().unwrap().len(), 2, "{listed}");
    let devices: Value = reqwest::get(format!("{address}/hub/api/devices")).await.unwrap().json().await.unwrap();
    assert_eq!((&devices["items"][0]["status"], &devices["items"][0]["connections"]), (&json!("asleep"), &json!(["broker"])));
    assert!(calls.try_recv().is_err(), "it was woken only to be listed");

    // Used, it is woken once, however many ask, and answers them all.
    let person = Upstream::connect(&format!("{address}/hub/mcp"), HashMap::new()).await.unwrap();
    let tools = person.tools().await.unwrap();
    assert!(
        tools
            .iter()
            .filter(|t| t.name != "follow" && t.name != "progress")
            .all(|t| t.name.starts_with("iphone__") && !t.description.as_deref().unwrap_or_default().starts_with("On ")),
        "{tools:?}"
    );
    let wakes = async {
        calls.recv().await.unwrap();
        Some(phone.link("iphone"))
    };
    let (one, two, awake) = tokio::join!(person.call("iphone__headers", None), person.call("iphone__headers", None), wakes);
    assert!(one.is_ok() && two.is_ok(), "{one:?} {two:?}");
    assert!(calls.try_recv().is_err(), "woken twice for two calls at once");
    awake.unwrap().abort();
    eventually("it sleeps again", async || tower.devices.linked().is_empty()).await;

    // A notification can be lost: it is called again.
    let lost = async {
        calls.recv().await.unwrap();
        calls.recv().await.unwrap();
        Some(phone.link("iphone"))
    };
    let (answer, awake) = tokio::join!(person.call("iphone__headers", None), lost);
    assert!(answer.is_ok(), "{answer:?}");
    awake.unwrap().abort();
    eventually("it sleeps once more", async || tower.devices.linked().is_empty()).await;

    // A Tower started anew knows it still.
    let (tower, _) = signed_in_tower(&db).await;
    assert_eq!(tower.devices.serving_connection("broker").as_deref(), Some("iphone"));

    // It can't be reached: the call says so at once, not after a wait.
    gone.store(true, std::sync::atomic::Ordering::SeqCst);
    let ask = || axum::http::Request::get("/healthz").body(axum::body::Body::empty()).unwrap();
    let refused = tokio::time::timeout(Duration::from_secs(5), tower.devices.request("iphone", ask())).await.unwrap().unwrap_err();
    assert!(refused.to_string().contains("410"), "{refused}");
}

#[tokio::test]
async fn a_device_switched_off_is_offline_and_not_asleep() {
    let db = PgPool::connect(&fresh_database().await).await.unwrap();
    MIGRATOR.run(&db).await.unwrap();
    let (tower, address) = signed_in_tower(&db).await;
    let mut phone = Mac::new(&address).await;
    phone.wake = Some("https://wake.example/1".into());
    let (_engine, url) = TestEngine::serve(true).await;
    connect(&phone.pilot, "broker", &url).await;
    phone.sign_in().await;
    for (wake, stays) in [(Some("https://wake.example/1"), true), (None, false), (Some("http://10.0.0.1/admin"), false)] {
        phone.wake = wake.map(Into::into);
        let link = phone.link("iphone");
        eventually("it links", async || tower.devices.linked() == ["iphone"] && tower.devices.serving_connection("broker").is_some()).await;
        link.abort();
        eventually("its link ends", async || tower.devices.linked().is_empty()).await;
        assert_eq!(tower.devices.serving_connection("broker").is_some(), stays, "{wake:?}");
    }
    // Removed while it sleeps, it is gone from every list.
    phone.wake = Some("https://wake.example/1".into());
    let link = phone.link("iphone");
    eventually("it links", async || tower.devices.serving_connection("broker").is_some()).await;
    link.abort();
    eventually("it sleeps", async || tower.devices.linked().is_empty()).await;
    assert_eq!(reqwest::Client::new().delete(format!("{address}/hub/api/devices/iphone")).send().await.unwrap().status(), 204);
    assert!(tower.devices.declarations().is_empty());
}
