//! Services and connections through Pilot's HTTP API, on a real database.

mod support;

use axum::http::{Method, StatusCode};
use pilot::connections;
use serde_json::{Value, json};
use support::Pilot;

fn github() -> Value {
    json!({ "display_name": "GitHub", "url": "https://api.githubcopilot.com/mcp/", "auth": { "kind": "header", "header": "Authorization" } })
}

#[tokio::test]
async fn services_and_connections() {
    let pilot = Pilot::start().await;

    // A service is registered, listed, and refused when it is malformed.
    assert_eq!(pilot.send(Method::PUT, "/api/services/github", Some(github())).await.0, StatusCode::OK);
    assert_eq!(pilot.names("/api/services").await, ["github"]);
    assert_eq!(pilot.send(Method::PUT, "/api/services/Git_Hub", Some(github())).await.0, StatusCode::BAD_REQUEST);
    let (status, body) = pilot.send(Method::POST, "/api/connections", Some(json!({ "name": "github", "token": "ghp_secret" }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, listed) = pilot.send(Method::GET, "/api/connections", None).await;
    assert_eq!(listed["items"][0]["display_name"], "GitHub");
    assert!(!listed.to_string().contains("ghp_secret"), "a secret must never be listed");
    let raw: Vec<u8> =
        sqlx::query_scalar("SELECT secrets FROM connections WHERE name = 'github'").fetch_one(&pilot.state.db).await.unwrap();
    assert!(!raw.windows(10).any(|w| w == b"ghp_secret"), "a secret must be sealed at rest");

    // Saving again without the token keeps the one stored.
    let (status, _) = pilot.send(Method::POST, "/api/connections", Some(json!({ "name": "github" }))).await;
    assert_eq!(status, StatusCode::OK);
    let secrets = connections::secrets(&pilot.state.db, &pilot.state.sealer, "github").await.unwrap().unwrap();
    assert_eq!(secrets.headers["Authorization"], "Bearer ghp_secret");

    // A connection with no service gives its own url and auth; a machine client needs its client id and secret.
    let (status, _) = pilot.send(Method::POST, "/api/connections", Some(json!({ "name": "mystery" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let machine = json!({ "name": "robot", "url": "https://r/mcp", "auth": { "kind": "oauth", "grant": "client_credentials" } });
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(machine.clone())).await.0, StatusCode::BAD_REQUEST);
    let mut with_client = machine;
    with_client["client_id"] = json!("id");
    with_client["client_secret"] = json!("secret");
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(with_client)).await.0, StatusCode::OK);

    // A connection carries the icon a client draws for it: kept when saved again without one, cleared by an empty one, refused when malformed.
    async fn icon(pilot: &Pilot) -> Value {
        pilot.send(Method::GET, "/api/connections", None).await.1["items"][1]["icon"].clone()
    }
    let iconed = json!({ "name": "robot", "icon": "grafana" });
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(iconed)).await.0, StatusCode::OK);
    assert_eq!(icon(&pilot).await, "grafana");
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(json!({ "name": "robot" }))).await.0, StatusCode::OK);
    assert_eq!(icon(&pilot).await, "grafana");
    assert_eq!(
        pilot.send(Method::POST, "/api/connections", Some(json!({ "name": "robot", "icon": "../x" }))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(json!({ "name": "robot", "icon": "" }))).await.0, StatusCode::OK);
    assert_eq!(icon(&pilot).await, Value::Null);

    // Disconnecting removes it; a second time there is nothing to remove.
    assert_eq!(pilot.send(Method::DELETE, "/api/connections/robot", None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(pilot.send(Method::DELETE, "/api/connections/robot", None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn registering_a_service_connects_nothing() {
    let pilot = Pilot::start().await;
    let life = json!({ "display_name": "Life", "url": "http://life:8080/mcp", "auth": { "kind": "none" },
                       "caller_header": "X-Verified-User" });

    assert_eq!(pilot.send(Method::PUT, "/api/services/life", Some(life)).await.0, StatusCode::OK);
    assert_eq!(pilot.names("/api/services").await, ["life"]);
    assert!(pilot.names("/api/connections").await.is_empty(), "it waits for the person to connect it");

    // The person connects it; a service that needs no sign-in needs nothing else.
    assert_eq!(pilot.send(Method::POST, "/api/connections", Some(json!({ "name": "life" }))).await.0, StatusCode::OK);
    assert_eq!(pilot.names("/api/connections").await, ["life"]);
}

#[tokio::test]
async fn icons_are_uploaded_listed_and_served() {
    let pilot = Pilot::start().await;
    let http = reqwest::Client::new();
    let upload = |name: &str, content_type: &str, body: Vec<u8>| {
        http.put(format!("{}/api/icons/{name}?mono=true", pilot.base)).header("content-type", content_type.to_owned()).body(body).send()
    };
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#.to_vec();
    assert_eq!(upload("grafana", "image/svg+xml", svg.clone()).await.unwrap().status(), StatusCode::NO_CONTENT);
    let (_, listed) = pilot.send(Method::GET, "/api/icons", None).await;
    assert_eq!(listed["items"], json!([{ "name": "grafana", "content_type": "image/svg+xml", "mono": true }]));

    let served = http.get(format!("{}/api/icons/grafana", pilot.base)).send().await.unwrap();
    assert_eq!(served.headers()["content-type"], "image/svg+xml");
    assert_eq!(served.bytes().await.unwrap().to_vec(), svg, "the image comes back from the store as it went in");
    assert_eq!(pilot.send(Method::GET, "/api/icons/nothing", None).await.0, StatusCode::NOT_FOUND);

    // For a client that cannot draw SVG, the same icon as a PNG of the size it asks for.
    let drawn = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="12"><rect width="24" height="12" fill="red"/></svg>"#;
    assert_eq!(upload("wide", "image/svg+xml", drawn.to_vec()).await.unwrap().status(), StatusCode::NO_CONTENT);
    let png = http.get(format!("{}/api/icons/wide?size=64", pilot.base)).send().await.unwrap();
    assert_eq!(png.headers()["content-type"], "image/png");
    let png = png.bytes().await.unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 64, "drawn 64 pixels wide");
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 64, "and square");

    // Only images, of a sane size, under a name a connection could have.
    assert_eq!(upload("grafana", "text/html", svg.clone()).await.unwrap().status(), StatusCode::BAD_REQUEST);
    assert_eq!(upload("Bad_Name", "image/svg+xml", svg).await.unwrap().status(), StatusCode::BAD_REQUEST);
    let huge = vec![0; pilot::icons::MAX_BYTES + 1];
    assert!(upload("big", "image/png", huge).await.unwrap().status().is_client_error());
}
