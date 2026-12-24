//! `Upstream` against a real MCP server over streamable HTTP, on both protocol generations: before 2026-07-28 a server announces a
//! changed tool list unasked; from 2026-07-28 only to a client that subscribed.

use std::{collections::HashMap, time::Duration};

use common::{
    testing::TestEngine,
    upstream::{HeaderName, HeaderValue, Upstream},
};
use tokio::time::timeout;

async fn round_trip(modern: bool) -> anyhow::Result<()> {
    let (engine, url) = TestEngine::serve(modern).await;
    let headers = HashMap::from([(HeaderName::from_static("x-verified-user"), HeaderValue::from_static("user_42"))]);
    let upstream = Upstream::connect(&url, headers).await?;

    let mut names: Vec<_> = upstream.tools().await?.into_iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(names, ["change", "events_ack", "events_pending", "headers"]);

    // The headers given at connect reach the server on every call.
    let seen = upstream.call("headers", None).await?;
    let seen: HashMap<String, String> = serde_json::from_str(&seen.content[0].as_text().unwrap().text)?;
    assert_eq!(seen["x-verified-user"], "user_42");

    assert_eq!(engine.subscribed(), modern, "only a modern server is asked for tools/list_changed");
    upstream.call("change", None).await?;
    timeout(Duration::from_secs(5), upstream.tools_changed()).await.expect("tools/list_changed was not heard");
    assert!(upstream.tools().await?.iter().any(|t| t.name == "added"));

    upstream.close().await;
    Ok(())
}

#[tokio::test]
async fn an_older_server_announces_changes_unasked() -> anyhow::Result<()> {
    round_trip(false).await
}

#[tokio::test]
async fn a_modern_server_is_subscribed_to() -> anyhow::Result<()> {
    round_trip(true).await
}

#[tokio::test]
async fn an_unreachable_server_fails_to_connect() {
    let err = Upstream::connect("http://127.0.0.1:9/mcp", HashMap::new()).await.err().expect("must fail");
    assert!(err.to_string().starts_with("connecting to http://127.0.0.1:9/mcp"), "{err}");
}
