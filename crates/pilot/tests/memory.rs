//! What Tower's memory does under the traffic it has in use: a device with as many tools as a person's home has, two agents that list
//! them again on every change, and follows. Not a test of anything: it is run by hand, under a memory profiler, to see what holds
//! memory (`cargo test -p pilot --test memory -- --ignored --nocapture`). It prints the process's memory as it goes.

mod support;

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use common::{
    contract::CALLER_HEADER,
    upstream::{HeaderName, HeaderValue, Upstream},
};
use reqwest::Method;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Pilot, fresh_database};
use tower_hub::{MIGRATOR, Tower, key, router};

/// About what a person's home offers: 330 tools, 880 KB as an agent reads them.
const TOOLS: usize = 330;
/// How many changes the agents hear of, each listing the tools again.
const ROUNDS: u32 = 200;

type Pushes = Arc<Mutex<Option<tokio::sync::mpsc::UnboundedSender<Result<Vec<rmcp::model::ContentBlock>, String>>>>>;

/// A device as large as a home, with one tool that says its own changes, for follows.
struct Home {
    pushes: Pushes,
}

#[async_trait::async_trait]
impl pilot::adapter::Adapter for Home {
    async fn open(
        &self,
        _: &str,
        _: &pilot::connections::Target,
    ) -> Result<Arc<dyn pilot::adapter::Session>, pilot::adapter::AdapterError> {
        Ok(Arc::new(Home { pushes: self.pushes.clone() }))
    }
}

#[async_trait::async_trait]
impl pilot::adapter::Session for Home {
    async fn tools(&self) -> Result<Vec<rmcp::model::Tool>, pilot::adapter::AdapterError> {
        let properties: serde_json::Map<String, Value> = (0..19)
            .map(|p| (format!("field_{p}"), json!({ "type": "string", "description": "What this field is for, in a sentence or two, as tools describe their arguments." })))
            .collect();
        Ok((0..TOOLS)
            .map(|n| {
                serde_json::from_value(json!({
                    "name": format!("tool_{n:03}"),
                    "description": "Does one thing for the person, described the way real tools are: what it does, what it needs and what it gives back, with a caveat or two.",
                    "inputSchema": { "type": "object", "properties": properties, "required": ["field_0"] },
                    "annotations": { "readOnlyHint": true }
                }))
                .unwrap()
            })
            .collect())
    }

    async fn call(
        &self,
        _: &str,
        _: Option<rmcp::model::JsonObject>,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<rmcp::model::CallToolResult, pilot::adapter::AdapterError> {
        Ok(rmcp::model::CallToolResult::success(vec![rmcp::model::ContentBlock::text("done")]))
    }

    fn watch(&self, _: &str, _: Option<&rmcp::model::JsonObject>) -> Option<pilot::adapter::Watch> {
        let (said, watch) = tokio::sync::mpsc::unbounded_channel();
        *self.pushes.lock().unwrap() = Some(said);
        Some(watch)
    }
}

fn resident() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS")).map(|l| l.split_whitespace().nth(1).unwrap_or("?").to_owned()))
        .map_or_else(|| "?".into(), |kb| format!("{} MiB", kb.parse::<u64>().unwrap_or(0) / 1024))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by hand, under a profiler"]
async fn tower_under_the_traffic_it_has_in_use() {
    let pushes: Pushes = Arc::new(Mutex::new(None));
    let home = Home { pushes: pushes.clone() };
    let pilot = Pilot::with(|_| Arc::new(home)).await;
    let at: SocketAddr = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
    let db = PgPool::connect(&fresh_database().await).await.unwrap();
    MIGRATOR.run(&db).await.unwrap();
    let tower = Tower::new(db.clone(), key::load(&db).await.unwrap());
    let listener = tokio::net::TcpListener::bind(at).await.unwrap();
    tokio::spawn(axum::serve(listener, router(tower.clone()).into_make_service_with_connect_info::<SocketAddr>()).into_future());
    let device = pilot::link::Device { id: "home".into(), kind: None, login: None, wake: None };
    let client = reqwest::Client::builder().http1_only().build().unwrap();
    let _link = pilot::link::spawn(pilot.state.clone(), pilot.app.clone(), client, device, format!("http://{at}"));
    let (status, body) = pilot
        .send(Method::POST, "/api/connections", Some(json!({ "name": "life", "url": "http://life.invalid", "auth": { "kind": "none" } })))
        .await;
    assert!(status.is_success(), "{body}");
    pilot.until("/api/connections", |b| b["items"][0]["status"] == "available").await;
    while tower.devices.serving_connection("life").is_none() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static("user_7"))]);
    let one = Upstream::connect(&format!("http://{at}/hub/mcp"), headers.clone()).await.unwrap();
    let two = Upstream::connect(&format!("http://{at}/hub/mcp"), headers).await.unwrap();
    let listed = one.tools().await.unwrap();
    println!("listed {} tools, {} bytes as JSON; memory {}", listed.len(), serde_json::to_vec(&listed).unwrap().len(), resident());

    let args = |value: Value| value.as_object().unwrap().clone();
    for round in 1..=ROUNDS {
        // A change agents hear of, as a device linking or a switch makes: both list the tools again, at once.
        tower.devices.notify();
        let (a, b) = tokio::join!(one.tools(), two.tools());
        assert_eq!((a.unwrap().len(), b.unwrap().len()), (TOOLS + 2, TOOLS + 2));
        // Now and then a follow, with a few changes said and the session waited on, as an agent does.
        if round % 20 == 0 {
            let started = one.call("follow", Some(args(json!({ "tool": "life__tool_000", "seconds": 30 })))).await.unwrap();
            let text = started.content[0].as_text().unwrap().text.clone();
            let id = text.split("(session ").nth(1).and_then(|rest| rest.split(')').next()).unwrap().to_owned();
            pilot.until("/api/sessions", |v| v["ask"].is_object()).await;
            pilot.send(Method::POST, "/api/sessions/accept", None).await;
            pilot.until("/api/sessions", |v| v["session"].is_object()).await;
            for word in 1..=5u64 {
                pushes.lock().unwrap().clone().unwrap().send(Ok(vec![rmcp::model::ContentBlock::text(format!("change {word}"))])).unwrap();
                one.call("follow", Some(args(json!({ "session": id, "after": word - 1 })))).await.unwrap();
            }
            pilot.send(Method::POST, "/api/sessions/stop", None).await;
        }
        if round % 25 == 0 {
            println!("round {round}: memory {}", resident());
        }
    }
    tokio::time::sleep(Duration::from_secs(70)).await; // past the MCP library's 60 s cache of finished replies
    println!("after a quiet minute: memory {}", resident());
}
