//! Rules: the most specific one decides what an agent may list and call; a refused call never reaches the service, and is logged as refused.

mod support;

use std::collections::HashMap;

use axum::http::StatusCode;
use common::{
    contract::AGENT_HEADER,
    testing::TestEngine,
    upstream::{HeaderName, HeaderValue, Upstream},
};
use reqwest::Method;
use serde_json::{Value, json};
use support::Pilot;

async fn rule(pilot: &Pilot, agent: &str, tool: &str, effect: Value) {
    let body = json!({ "agent": agent, "connection": "eng", "tool": tool, "effect": effect });
    let (status, answer) = pilot.send(Method::POST, "/api/rules", Some(body)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
}

/// The tools the agent (or, with none, the person) is offered, having checked that exactly those can be called.
async fn may_use(pilot: &Pilot, agent: Option<&'static str>) -> Vec<String> {
    let headers = agent.map(|a| (HeaderName::from_static(AGENT_HEADER), HeaderValue::from_static(a)));
    let session = Upstream::connect(&format!("{}/mcp", pilot.base), HashMap::from_iter(headers)).await.unwrap();
    let mut offered: Vec<String> = session.tools().await.unwrap().iter().map(|t| t.name.to_string()).collect();
    offered.sort();
    let listed = |tool: &str| offered.iter().any(|t| t == tool);
    assert_eq!(session.call("eng__headers", None).await.is_ok(), listed("eng__headers"), "{agent:?}: offered {offered:?}");
    // Called only to be refused: it changes the tool list.
    if !listed("eng__change") {
        assert!(session.call("eng__change", None).await.is_err(), "{agent:?}: offered {offered:?}");
    }
    offered
}

#[tokio::test]
async fn the_most_specific_rule_decides() {
    let pilot = Pilot::start().await;
    let (_engine, url) = TestEngine::serve(false).await;
    let (status, body) =
        pilot.send(Method::POST, "/api/connections", Some(json!({ "name": "eng", "url": url, "auth": { "kind": "none" } }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    pilot.until("/api/connections", |b| b["items"][0]["status"] == "available").await;
    let all = may_use(&pilot, None).await;
    assert_eq!(all, ["eng__change", "eng__headers"]);
    assert_eq!(may_use(&pilot, Some("a")).await, all, "no rule allows");

    rule(&pilot, "*", "*", json!("deny")).await;
    assert!(may_use(&pilot, Some("a")).await.is_empty());
    assert_eq!(may_use(&pilot, None).await, all, "the person is not held to rules");

    rule(&pilot, "*", "headers", json!("allow")).await;
    assert_eq!(may_use(&pilot, Some("a")).await, ["eng__headers"], "a tool before its connection");

    rule(&pilot, "a", "*", json!("allow")).await;
    assert_eq!(may_use(&pilot, Some("a")).await, all, "the agent before any agent");
    assert_eq!(may_use(&pilot, Some("b")).await, ["eng__headers"], "and only that agent");

    rule(&pilot, "a", "headers", json!("deny")).await;
    assert!(!may_use(&pilot, Some("a")).await.contains(&"eng__headers".to_owned()));

    let (_, usage) = pilot.send(Method::GET, "/api/usage", None).await;
    let last = &usage["items"][0]["recent"][0];
    assert_eq!((&last["agent"], &last["tool"], &last["denied"]), (&json!("a"), &json!("headers"), &json!(true)), "{usage}");
    assert!(usage["items"][0]["denied"].as_i64().unwrap() > 0);

    for (agent, tool) in [("a", "*"), ("a", "headers"), ("*", "headers"), ("*", "*")] {
        rule(&pilot, agent, tool, Value::Null).await;
    }
    assert_eq!(pilot.send(Method::GET, "/api/rules", None).await.1, json!({ "items": [] }));
    assert_eq!(may_use(&pilot, Some("b")).await, all, "a removed rule no longer holds");
}

#[tokio::test]
async fn a_rule_must_be_one_that_can_decide() {
    let pilot = Pilot::start().await;
    for bad in [
        json!({ "agent": "a", "connection": "eng", "tool": "*", "effect": "ask" }),
        json!({ "agent": "a", "connection": "*", "tool": "*", "effect": "deny" }),
        json!({ "agent": "", "connection": "eng", "tool": "*", "effect": "deny" }),
    ] {
        let request = reqwest::Client::new().post(format!("{}/api/rules", pilot.base)).header("content-type", "application/json");
        let status = request.body(bad.to_string()).send().await.unwrap().status();
        assert!(status.is_client_error(), "{bad}: {status}");
    }
}
