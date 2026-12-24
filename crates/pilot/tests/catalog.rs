//! A connection end to end: its link reads the service's tools, `/mcp` offers them as `<connection>__<tool>` and calls them with the
//! connection's credentials and the caller, switches take tools out, and an announced change is read again.

mod support;

use std::collections::HashMap;

use axum::http::{Method, StatusCode};
use common::{
    contract::CALLER_HEADER,
    testing::TestEngine,
    upstream::{HeaderName, HeaderValue, Upstream},
};
use serde_json::{Value, json};
use support::Pilot;

fn tool_names(body: &Value) -> Vec<String> {
    body["items"].as_array().unwrap().iter().map(|i| i["tool"].as_str().unwrap().to_owned()).collect()
}

async fn agent(pilot: &Pilot, caller: &'static str) -> Upstream {
    let headers = HashMap::from([(HeaderName::from_static(CALLER_HEADER), HeaderValue::from_static(caller))]);
    Upstream::connect(&format!("{}/mcp", pilot.base), headers).await.unwrap()
}

async fn offered(agent: &Upstream) -> Vec<String> {
    let mut names: Vec<_> = agent.tools().await.unwrap().into_iter().map(|t| t.name.to_string()).collect();
    names.sort();
    names
}

fn seen_headers(result: &rmcp::model::CallToolResult) -> HashMap<String, String> {
    serde_json::from_str(&result.content[0].as_text().unwrap().text).unwrap()
}

#[tokio::test]
async fn a_connection_to_a_modern_service() {
    serves_its_tools(true).await;
}

#[tokio::test]
async fn a_connection_to_an_older_service() {
    serves_its_tools(false).await;
}

async fn serves_its_tools(modern: bool) {
    let pilot = Pilot::start().await;
    let (_engine, url) = TestEngine::serve(modern).await;
    let service = json!({ "display_name": "Engine", "url": url, "auth": { "kind": "header", "header": "x-api-key" },
                          "headers": { "x-agent-id": "pilot" }, "caller_header": "x-verified-user" });
    assert_eq!(pilot.send(Method::PUT, "/api/services/engine", Some(service)).await.0, StatusCode::OK);
    let (status, _) = pilot.send(Method::POST, "/api/connections", Some(json!({ "name": "engine", "token": "k-123" }))).await;
    assert_eq!(status, StatusCode::OK);

    pilot.until("/api/connections", |b| b["items"][0]["status"] == "available").await;
    let tools = pilot.until("/api/tools?detail=full", |b| tool_names(b).len() == 2).await;
    assert_eq!(tool_names(&tools), ["change", "headers"]);
    assert_eq!(tools["items"][0]["input_schema"]["type"], "object");
    assert_eq!(tools["items"][0]["definition_hash"].as_str().unwrap().len(), 64);

    // An agent sees them prefixed, and a call carries the stored key, the fixed header and the caller Tower vouched for.
    let agent = agent(&pilot, "user_7").await;
    assert_eq!(offered(&agent).await, ["engine__change", "engine__headers"]);
    let seen = seen_headers(&agent.call("engine__headers", None).await.unwrap());
    assert_eq!((seen["x-api-key"].as_str(), seen["x-agent-id"].as_str(), seen["x-verified-user"].as_str()), ("k-123", "pilot", "user_7"));

    // Switched off, a tool is neither offered nor callable; switched on, it is back.
    let off = json!({ "connection": "engine", "tools": { "headers": false } });
    assert_eq!(pilot.send(Method::POST, "/api/tool-switches", Some(off)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(offered(&agent).await, ["engine__change"]);
    assert!(agent.call("engine__headers", None).await.unwrap_err().to_string().contains("not available"));
    let unknown = json!({ "connection": "engine", "tools": { "nope": true } });
    assert_eq!(pilot.send(Method::POST, "/api/tool-switches", Some(unknown)).await.0, StatusCode::BAD_REQUEST);

    // The service announces a change; the link reads the tools again, and the switch survives it.
    agent.call("engine__change", None).await.unwrap();
    let tools = pilot.until("/api/tools?detail=name", |b| tool_names(b).contains(&"added".to_owned())).await;
    let headers = tools["items"].as_array().unwrap().iter().find(|i| i["tool"] == "headers").unwrap();
    assert_eq!(headers["enabled"], false);
    assert_eq!(offered(&agent).await, ["engine__added", "engine__change"]);

    // Disconnected, nothing of it is offered.
    assert_eq!(pilot.send(Method::DELETE, "/api/connections/engine", None).await.0, StatusCode::NO_CONTENT);
    assert!(offered(&agent).await.is_empty());
}

#[tokio::test]
async fn an_unreachable_service_says_why() {
    let pilot = Pilot::start().await;
    let manual = json!({ "name": "gone", "url": "http://127.0.0.1:9/mcp", "auth": { "kind": "none" } });
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(manual)).await.0, StatusCode::OK);
    let listed = pilot.until("/api/connections", |b| b["items"][0]["status"] == "unavailable").await;
    assert!(listed["items"][0]["last_error"].as_str().unwrap().contains("127.0.0.1:9"));

    let oauth = json!({ "name": "notion", "url": "https://mcp.notion.com/mcp", "auth": { "kind": "oauth" } });
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(oauth)).await.0, StatusCode::OK);
    pilot
        .until("/api/connections", |b| {
            b["items"].as_array().unwrap().iter().any(|i| i["name"] == "notion" && i["status"] == "needs_sign_in")
        })
        .await;
}
