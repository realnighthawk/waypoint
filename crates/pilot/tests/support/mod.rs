//! A Pilot with the MCP upstream adapter, served on a free port, for the integration tests; and a real Postgres for the Tower it links to.
#![allow(dead_code)] // each test binary uses part of it

use std::{sync::Arc, time::Duration};

use adapter_mcp::McpAdapter;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode},
};
use pilot::{
    api::{AppState, Options, router},
    oauth::SignIn,
    secrets::Sealer,
    store,
};
use serde_json::Value;
use sqlx::PgPool;
use testcontainers::{ContainerAsync, ImageExt, ReuseDirective, runners::AsyncRunner};
use testcontainers_modules::postgres::Postgres;
use tokio::sync::OnceCell;
use tower::ServiceExt;

const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

pub struct Pilot {
    pub app: Router,
    pub state: AppState,
    /// Where Pilot serves, `http://127.0.0.1:<port>`.
    pub base: String,
    /// Holds its database; removed with it.
    _dir: tempfile::TempDir,
}

/// One Postgres for every test, kept between runs (starting one per test made Docker time out now and then). Each test gets a database
/// of its own in it.
static POSTGRES: OnceCell<ContainerAsync<Postgres>> = OnceCell::const_new();

pub async fn fresh_database() -> String {
    // A Postgres named outright, for a run that cannot start containers of its own: inside one, say, under a profiler.
    let server = match std::env::var("WAYPOINT_TEST_POSTGRES") {
        Ok(server) => server,
        Err(_) => {
            let postgres = POSTGRES
                .get_or_init(|| async {
                    Postgres::default()
                        .with_container_name("waypoint-test-postgres")
                        .with_reuse(ReuseDirective::Always)
                        .start()
                        .await
                        .expect("the test postgres container")
                })
                .await;
            format!("postgres://postgres:postgres@127.0.0.1:{}", postgres.get_host_port_ipv4(5432).await.unwrap())
        }
    };
    let name = format!("t{}", uuid_like());
    let admin = PgPool::connect(&format!("{server}/postgres")).await.unwrap();
    // The name is ours (digits and underscores), so it is safe to splice.
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}"))).execute(&admin).await.unwrap();
    format!("{server}/{name}")
}

/// Unique enough for a database name: the process, the time, and a counter.
fn uuid_like() -> String {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!("{}_{nanos}_{n}", std::process::id())
}

impl Pilot {
    pub async fn start() -> Self {
        Self::with(|sign_in| Arc::new(McpAdapter::new(sign_in, Duration::from_secs(900)))).await
    }

    /// With an adapter of the test's own, for what the MCP adapter cannot show.
    pub async fn with(adapter: impl FnOnce(Arc<SignIn>) -> Arc<dyn pilot::adapter::Adapter>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = store::open(&dir.path().join("pilot.db")).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let sealer = Sealer::from_base64(KEY).unwrap();
        let sign_in = Arc::new(SignIn::new(db.clone(), sealer.clone(), Some(base.clone())));
        let options = Options {
            adapter: adapter(sign_in.clone()),
            events_poll: Duration::from_millis(50),
            icons: Arc::new(object_store::memory::InMemory::new()),
        };
        let state = AppState::new(db, sealer, sign_in, options);
        let app = router(state.clone());
        tokio::spawn(axum::serve(listener, app.clone()).into_future());
        Self { app, state, base, _dir: dir }
    }

    pub async fn send(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder().method(method).uri(path).header("content-type", "application/json");
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let response = self.app.clone().oneshot(request.body(body).unwrap()).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap() })
    }

    pub async fn names(&self, path: &str) -> Vec<String> {
        let (_, body) = self.send(Method::GET, path, None).await;
        body["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap().to_owned()).collect()
    }

    /// Waits until `check` holds for what `path` returns, or fails after five seconds.
    pub async fn until(&self, path: &str, check: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..100 {
            let (_, body) = self.send(Method::GET, path, None).await;
            if check(&body) {
                return body;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{path} never became as expected: {}", self.send(Method::GET, path, None).await.1);
    }
}
