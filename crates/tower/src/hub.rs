//! `/hub/*`: what agents, apps and people use. Every request about a connection, a service or an app goes over the link of the device
//! that declared that name; a list is asked of every linked device at that moment. Tower answers only the event log itself.

use std::{collections::VecDeque, convert::Infallible};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, Query, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{any, delete, get, post},
};
use common::{contract::AGENT_HEADER, proxy::strip_hop_by_hop};
use futures_util::{Stream, future::join_all, stream};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Tower, events, records};

/// The largest management request Tower reads to route it (a connection, a tool switch).
const BODY_LIMIT: usize = 1024 * 1024;

pub fn routes() -> Router<Tower> {
    Router::new()
        .route("/hub/events", get(events_after))
        .route("/hub/events/stream", get(events_stream))
        .route("/hub/api/devices", get(devices))
        .route("/hub/api/devices/{id}", axum::routing::put(add_device).delete(forget_device))
        .route("/hub/api/waiting", get(waiting).post(claim))
        .route("/hub/api/waiting/{code}/{*rest}", any(waiting_sign_in))
        .route("/hub/api/tools", get(tools))
        .route("/hub/api/services", get(services))
        .route("/hub/api/connections", get(connections).post(connect))
        .route("/hub/api/connections/{name}", delete(connection).patch(connection))
        .route("/hub/api/tool-switches", post(switch))
        .route("/hub/api/rules", get(rules).post(rule))
        .route("/hub/api/usage", get(usage))
        .route("/hub/api/icons", get(icons))
        .route("/hub/api/icons/{name}", get(icon).put(upload_icon))
        .route("/hub/apps/{app}", any(app_root))
        .route("/hub/apps/{app}/", any(app_root))
        .route("/hub/apps/{app}/{*rest}", any(app))
        .route("/hub/oauth/{connection}/{step}", get(oauth))
}

/// What a sign-in provider fetches, or sends the person's browser back to: neither can carry a token of ours. Pilot takes a callback only
/// with a state it issued.
pub fn open_routes() -> Router<Tower> {
    Router::new()
        .route("/hub/oauth/client-metadata.json", get(client_metadata))
        .route("/hub/oauth/{connection}/callback", get(oauth_callback))
}

/// `GET /hub/api/waiting`: the devices claimed and waiting to be signed in (ADR 0009).
async fn waiting(State(tower): State<Tower>) -> Json<Value> {
    Json(json!({ "items": tower.waiting.claimed() }))
}

#[derive(Deserialize)]
struct Claim {
    code: String,
}

/// `POST /hub/api/waiting`, `{"code"}`: claims the device waiting with that code, and gives it once it says who it is.
async fn claim(State(tower): State<Tower>, Json(claim): Json<Claim>) -> Response {
    match tower.waiting.claim(&common::link::read_code(&claim.code), std::time::Duration::from_secs(10)).await {
        Some(claimed) => Json(claimed).into_response(),
        None => refuse(StatusCode::NOT_FOUND, "no device waits with that code; it may have a new one by now"),
    }
}

/// `/hub/api/waiting/{code}/sign-in[/finish]`: the Hub's calls to a claimed device's own sign-in API, carried as they came, and nothing else.
async fn waiting_sign_in(State(tower): State<Tower>, Path((code, rest)): Path<(String, String)>, request: Request) -> Response {
    let path = format!("/api/{rest}");
    if !crate::waiting::SIGN_IN_PATHS.contains(&path.as_str()) {
        return refuse(StatusCode::NOT_FOUND, "a waiting device is reached only for signing in");
    }
    let (parts, body) = request.into_parts();
    let mut asked = axum::http::Request::builder().method(parts.method).uri(&path);
    if let Some(kind) = parts.headers.get(axum::http::header::CONTENT_TYPE) {
        asked = asked.header(axum::http::header::CONTENT_TYPE, kind);
    }
    let Ok(asked) = asked.body(body) else { return refuse(StatusCode::BAD_REQUEST, "that is not a request") };
    match tower.waiting.request(&common::link::read_code(&code), asked).await {
        None => refuse(StatusCode::NOT_FOUND, "no device is claimed with that code"),
        Some(Err(e)) => refuse(StatusCode::BAD_GATEWAY, format!("the device did not answer: {e:#}")),
        Some(Ok(answer)) => answer.into_response(),
    }
}

fn refuse(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

fn not_served(what: &str, name: &str) -> Response {
    refuse(StatusCode::SERVICE_UNAVAILABLE, format!("{what} {name:?} is not served by any linked device"))
}

/// Sends `request` to `device` at `path` (the request's query kept), and passes the answer back as it streams.
async fn forward(tower: &Tower, device: &str, mut request: Request, path: &str) -> Response {
    let target = match request.uri().query() {
        Some(query) => format!("{path}?{query}"),
        None => path.to_owned(),
    };
    *request.uri_mut() = match target.parse() {
        Ok(uri) => uri,
        Err(_) => return refuse(StatusCode::BAD_REQUEST, format!("{target:?} is not a path")),
    };
    strip_hop_by_hop(request.headers_mut());
    match tower.devices.request(device, request).await {
        Ok(mut answer) => {
            strip_hop_by_hop(answer.headers_mut());
            answer
        }
        Err(e) => refuse(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

/// Asks every linked device for `path`, as JSON, for the `agent` asking if one is. Devices that fail are reported, not hidden.
async fn each(tower: &Tower, path: &str, agent: Option<&HeaderValue>) -> (Vec<(String, Value)>, Vec<Value>) {
    let asked = tower.devices.linked().into_iter().map(|device| async move {
        let mut request = Request::get(path).body(Body::empty()).expect("a valid request");
        request.headers_mut().extend(agent.map(|agent| (HeaderName::from_static(AGENT_HEADER), agent.clone())));
        let answer = async {
            let answer = tower.devices.request(&device, request).await?;
            anyhow::ensure!(answer.status().is_success(), "answered {}", answer.status());
            Ok(serde_json::from_slice::<Value>(&to_bytes(answer.into_body(), usize::MAX).await?)?)
        };
        let answer = answer.await;
        (device, answer)
    });
    let (mut answered, mut unreachable) = (Vec::new(), Vec::new());
    for (device, answer) in join_all(asked).await {
        match answer {
            Ok(body) => answered.push((device, body)),
            Err(e) => {
                tracing::warn!(device, path, error = %format!("{e:#}"), "a linked device did not answer");
                unreachable.push(json!({ "device": device, "error": format!("{e:#}") }));
            }
        }
    }
    (answered, unreachable)
}

/// Every device's `items` from `path`, each marked with its device, kept only if `keep` says the item belongs to that device.
async fn merged(tower: &Tower, path: &str, agent: Option<&HeaderValue>, keep: impl Fn(&str, &Value) -> bool) -> Json<Value> {
    let (answered, unreachable) = each(tower, path, agent).await;
    let mut items = Vec::new();
    for (device, body) in answered {
        for mut item in body["items"].as_array().cloned().unwrap_or_default() {
            if keep(&device, &item) {
                item["device"] = json!(device);
                items.push(item);
            }
        }
    }
    Json(json!({ "items": items, "unreachable": unreachable }))
}

/// A connection's items, from the device that has it: each device's own, though another has one of the same name (ADR 0008).
fn served_here(tower: &Tower) -> impl Fn(&str, &Value) -> bool + '_ {
    move |device, item| {
        let name = item["connection"].as_str().or_else(|| item["name"].as_str()).unwrap_or_default();
        tower.devices.declares(device, name)
    }
}

/// The device a change to connection `name` is for: the one named by `?device=`, else the only one that has it. Several have it: the caller
/// names one.
fn device_for(tower: &Tower, name: &str, device: Option<String>) -> Result<String, Response> {
    let serving = tower.devices.serving_connections(name);
    match (device, serving.as_slice()) {
        (Some(device), _) if serving.contains(&device) => Ok(device),
        (Some(device), _) => Err(refuse(StatusCode::NOT_FOUND, format!("{device} has no connection {name:?}"))),
        (None, [one]) => Ok(one.clone()),
        (None, []) => Err(not_served("connection", name)),
        (None, several) => {
            Err(refuse(StatusCode::CONFLICT, format!("{} each have a connection {name:?}: name one with ?device=", several.join(", "))))
        }
    }
}

/// Every device the tenant has (`records`), each with its status: `online` while linked, `stopped` if linked with its person's Stop pressed,
/// and `asleep` if it can be woken, with the connections,
/// services and apps it declared; otherwise `offline`, `waiting` or `expired`, with nothing declared, since that lives on the device.
async fn devices(State(tower): State<Tower>) -> Response {
    let mut known = match records::all(&tower.db).await {
        Ok(known) => known,
        Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, format!("reading the devices: {e}")),
    };
    let live = tower.devices.declarations();
    // A device linked a moment before its record is written is still listed.
    for (id, ..) in &live {
        if !known.iter().any(|r| &r.id == id) {
            let kind = records::kind_of(id).to_owned();
            known.push(records::Record { id: id.clone(), kind, status: String::new(), last_seen: None, waits_until: None });
        }
    }
    known.sort_by(|a, b| a.id.cmp(&b.id));
    let items: Vec<Value> = known
        .into_iter()
        .map(|r| {
            let held = live.iter().find(|(id, ..)| *id == r.id);
            let status = match held {
                Some((_, true, d)) if d.stopped => "stopped",
                Some((_, true, _)) => "online",
                Some((_, false, _)) => "asleep",
                None => r.status.as_str(),
            };
            let d = held.map(|(.., d)| d.clone()).unwrap_or_default();
            json!({
                "id": r.id, "kind": r.kind, "status": status, "last_seen": r.last_seen, "waits_until": r.waits_until,
                "connections": d.connections, "services": d.services, "apps": d.apps,
            })
        })
        .collect();
    Json(json!({ "items": items })).into_response()
}

#[derive(Debug, Deserialize)]
struct NewDevice {
    /// `pi` or `cloud`.
    kind: String,
    /// How long it may take to first link: its key's life.
    wait_secs: i64,
}

/// Adds a device that will link later (a Pi being flashed, a cloud device starting): listed as waiting until it does.
async fn add_device(State(tower): State<Tower>, Path(id): Path<String>, Json(new): Json<NewDevice>) -> Response {
    if let Err(e) = common::contract::check_connection_name(&id) {
        return refuse(StatusCode::BAD_REQUEST, format!("device id: {e}"));
    }
    // A cloud device, made in the workspace, is listed as waiting until it links; any other joins from the Hub with its code (ADR 0009).
    if new.kind != "cloud" || !(1..=7 * 24 * 3600).contains(&new.wait_secs) {
        return refuse(StatusCode::BAD_REQUEST, "kind is cloud, and wait_secs at most a week");
    }
    match records::add(&tower.db, &id, &new.kind, new.wait_secs).await {
        Ok(true) => StatusCode::CREATED.into_response(),
        Ok(false) => refuse(StatusCode::CONFLICT, format!("a device {id:?} exists")),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, format!("adding the device: {e}")),
    }
}

/// Forgets a device and ends its link. One that links by its network is listed again if it links again; take it off the network first.
async fn forget_device(State(tower): State<Tower>, Path(id): Path<String>) -> Response {
    if id == "home" {
        return refuse(StatusCode::BAD_REQUEST, "the workspace's own device stays");
    }
    match records::forget(&tower.db, &id).await {
        Ok(true) => {
            tower.devices.remove(&id).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => refuse(StatusCode::NOT_FOUND, format!("no device {id:?}")),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, format!("forgetting the device: {e}")),
    }
}

/// Every tool with its device: for the person all of them, for an agent those it may use.
async fn tools(State(tower): State<Tower>, headers: HeaderMap, uri: axum::http::Uri) -> Json<Value> {
    let path = uri.query().map_or_else(|| "/api/tools".to_owned(), |q| format!("/api/tools?{q}"));
    let agent = headers.get(AGENT_HEADER);
    let mut listed = merged(&tower, &path, agent, served_here(&tower)).await;
    // Sleeping devices are listed as they last were, not woken to be asked.
    let wants = |key: &str, value: &str| uri.query().is_some_and(|q| q.split('&').any(|p| p == format!("{key}={value}")));
    let only = uri.query().and_then(|q| q.split('&').find_map(|p| p.strip_prefix("connection=")));
    for (device, tools) in tower.devices.offered_asleep(agent.and_then(|a| a.to_str().ok())) {
        // Named by the device (ADR 0008): which tool each is, the device said with them.
        for (name, tool) in tools.into_iter().filter_map(|t| Some((tower.devices.tool_asleep(&device, &t.name)?, t))) {
            let mut item = json!({ "connection": name.connection, "tool": name.tool, "enabled": true });
            if !wants("detail", "name") {
                item["title"] = json!(tool.title);
                item["description"] = json!(tool.description);
                item["annotations"] = json!(tool.annotations);
            }
            if wants("detail", "full") {
                item["input_schema"] = json!(tool.input_schema);
                item["output_schema"] = json!(tool.output_schema);
            }
            if only.is_none_or(|c| c == name.connection) && served_here(&tower)(&device, &item) {
                item["device"] = json!(device);
                listed.0["items"].as_array_mut().expect("a list").push(item);
            }
        }
    }
    if agent.is_some() {
        // Devices with nothing for it are not its to know of.
        listed.0.as_object_mut().expect("a list").remove("unreachable");
    }
    listed
}

async fn connections(State(tower): State<Tower>) -> Json<Value> {
    merged(&tower, "/api/connections", None, served_here(&tower)).await
}

async fn services(State(tower): State<Tower>) -> Json<Value> {
    // Each device's own, as its connections are (ADR 0008).
    merged(&tower, "/api/services", None, |device, item| tower.devices.offers(device, item["name"].as_str().unwrap_or_default())).await
}

#[derive(Debug, Deserialize)]
struct OnDevice {
    /// The device a connection is on, or for one no device offers as a service, the device to make it on.
    device: Option<String>,
}

/// Reads a small JSON body to route by, and rebuilds the request around it.
async fn routed_by(request: Request, field: &str) -> Result<(Request, String), Response> {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, BODY_LIMIT).await.map_err(|e| refuse(StatusCode::BAD_REQUEST, e.to_string()))?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| refuse(StatusCode::BAD_REQUEST, format!("not JSON: {e}")))?;
    let name = value[field].as_str().ok_or_else(|| refuse(StatusCode::BAD_REQUEST, format!("{field} is required")))?.to_owned();
    Ok((Request::from_parts(parts, Body::from(bytes)), name))
}

async fn connect(State(tower): State<Tower>, Query(on): Query<OnDevice>, request: Request) -> Response {
    let (request, name) = match routed_by(request, "name").await {
        Ok(routed) => routed,
        Err(refused) => return refused,
    };
    let device = on.device.or_else(|| tower.devices.serving_connection(&name)).or_else(|| tower.devices.offering_service(&name));
    match device {
        Some(device) => forward(&tower, &device, request, "/api/connections").await,
        None => refuse(StatusCode::NOT_FOUND, format!("no linked device offers {name:?}; name one with ?device=")),
    }
}

/// Disconnects one, or switches it off or on: its device does either, named by `?device=` when several have one of that name.
async fn connection(State(tower): State<Tower>, Path(name): Path<String>, Query(on): Query<OnDevice>, request: Request) -> Response {
    match device_for(&tower, &name, on.device) {
        Ok(device) => forward(&tower, &device, request, &format!("/api/connections/{name}")).await,
        Err(refused) => refused,
    }
}

async fn switch(tower: State<Tower>, on: Query<OnDevice>, request: Request) -> Response {
    to_connection(tower, on, request, "/api/tool-switches").await
}

/// Who has used each connection, from its device's call log: how the Hub knows which agents there are.
async fn usage(State(tower): State<Tower>) -> Json<Value> {
    merged(&tower, "/api/usage", None, served_here(&tower)).await
}

/// Every device's rules for its own connections.
async fn rules(State(tower): State<Tower>) -> Json<Value> {
    merged(&tower, "/api/rules", None, served_here(&tower)).await
}

async fn rule(tower: State<Tower>, on: Query<OnDevice>, request: Request) -> Response {
    to_connection(tower, on, request, "/api/rules").await
}

/// Sends a change about one connection, named in its body, to the device that has it: named by `?device=` when several do.
async fn to_connection(State(tower): State<Tower>, Query(on): Query<OnDevice>, request: Request, path: &str) -> Response {
    let (request, connection) = match routed_by(request, "connection").await {
        Ok(routed) => routed,
        Err(refused) => return refused,
    };
    match device_for(&tower, &connection, on.device) {
        Ok(device) => forward(&tower, &device, request, path).await,
        Err(refused) => refused,
    }
}

/// Every device's icons, each marked with its device.
async fn icons(State(tower): State<Tower>) -> Json<Value> {
    merged(&tower, "/api/icons", None, |_, _| true).await
}

/// An icon from the device named by `?device=`, else from the first linked device that has it.
async fn icon(State(tower): State<Tower>, Path(name): Path<String>, Query(on): Query<OnDevice>) -> Response {
    let path = format!("/api/icons/{name}");
    let devices = on.device.map_or_else(|| tower.devices.linked(), |device| vec![device]);
    for device in devices {
        let request = Request::get(&path).body(Body::empty()).expect("a valid request");
        let answer = forward(&tower, &device, request, &path).await;
        if answer.status() != StatusCode::NOT_FOUND {
            return answer;
        }
    }
    refuse(StatusCode::NOT_FOUND, format!("no linked device has the icon {name:?}"))
}

/// An icon uploaded to the device named by `?device=`, or to the only linked one.
async fn upload_icon(State(tower): State<Tower>, Path(name): Path<String>, Query(on): Query<OnDevice>, request: Request) -> Response {
    let device = match (on.device, tower.devices.linked().as_slice()) {
        (Some(device), _) => device,
        (None, [only]) => only.clone(),
        (None, _) => return refuse(StatusCode::BAD_REQUEST, "name the device to keep the icon with ?device="),
    };
    forward(&tower, &device, request, &format!("/api/icons/{name}")).await
}

async fn app_root(State(tower): State<Tower>, Path(app): Path<String>, request: Request) -> Response {
    to_app(&tower, &app, "", request).await
}

async fn app(State(tower): State<Tower>, Path((app, rest)): Path<(String, String)>, request: Request) -> Response {
    to_app(&tower, &app, &rest, request).await
}

async fn to_app(tower: &Tower, app: &str, rest: &str, request: Request) -> Response {
    match tower.devices.serving_app(app) {
        Some(device) => forward(tower, &device, request, &format!("/apps/{app}/{rest}")).await,
        None => not_served("app", app),
    }
}

async fn oauth(State(tower): State<Tower>, Path((connection, step)): Path<(String, String)>, request: Request) -> Response {
    if !["start", "complete"].contains(&step.as_str()) {
        return refuse(StatusCode::NOT_FOUND, format!("no sign-in step {step:?}"));
    }
    sign_in(tower, connection, &step, request).await
}

async fn oauth_callback(State(tower): State<Tower>, Path(connection): Path<String>, request: Request) -> Response {
    sign_in(tower, connection, "callback", request).await
}

async fn sign_in(tower: Tower, connection: String, step: &str, request: Request) -> Response {
    match tower.devices.serving_connection(&connection) {
        Some(device) => forward(&tower, &device, request, &format!("/oauth/{connection}/{step}")).await,
        None => not_served("connection", &connection),
    }
}

/// One client metadata document for every device: they share Tower's address, so their callbacks are listed together.
async fn client_metadata(State(tower): State<Tower>) -> Response {
    let (answered, _) = each(&tower, "/oauth/client-metadata.json", None).await;
    let mut documents = answered.into_iter().map(|(_, document)| document);
    let Some(mut merged) = documents.next() else { return refuse(StatusCode::SERVICE_UNAVAILABLE, "no device is linked") };
    for document in documents {
        let uris = document["redirect_uris"].as_array().cloned().unwrap_or_default();
        merged["redirect_uris"].as_array_mut().expect("a client metadata document lists redirects").extend(uris);
    }
    Json(merged).into_response()
}

#[derive(Debug, Deserialize)]
struct After {
    #[serde(default)]
    after: i64,
    limit: Option<i64>,
}

/// `GET /hub/events?after=<seq>&limit=`: the notices after a cursor, and the cursor to ask with next.
async fn events_after(State(tower): State<Tower>, Query(q): Query<After>) -> Response {
    match events::after(&tower.db, q.after, q.limit.unwrap_or(100).clamp(1, 1000)).await {
        Ok(items) => {
            let next = items.last().map_or(q.after, |e| e.seq);
            Json(json!({ "items": items, "next": next })).into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "reading the event log");
            refuse(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// `GET /hub/events/stream`: every notice after the cursor (`Last-Event-ID`, else `?after=`), then each as it is committed. Each event's
/// id is its `seq`, so a consumer that reconnects resumes where it left off.
async fn events_stream(
    State(tower): State<Tower>,
    headers: HeaderMap,
    Query(q): Query<After>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let resume = headers.get("last-event-id").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(q.after);
    let state = (tower.clone(), resume, tower.committed.subscribe(), VecDeque::<events::Logged>::new());
    let notices = stream::unfold(state, |(tower, cursor, mut woken, mut waiting)| async move {
        loop {
            if let Some(notice) = waiting.pop_front() {
                let event = Event::default().id(notice.seq.to_string()).event("notice").json_data(&notice).expect("notices serialize");
                let seq = notice.seq;
                return Some((Ok(event), (tower, seq, woken, waiting)));
            }
            woken.borrow_and_update(); // seen before reading, so a commit after the read still wakes us
            match events::after(&tower.db, cursor, 100).await {
                Ok(read) if !read.is_empty() => waiting.extend(read),
                Ok(_) => woken.changed().await.ok()?,
                Err(e) => {
                    tracing::error!(error = %e, "reading the event log for a stream");
                    return None;
                }
            }
        }
    });
    Sse::new(notices).keep_alive(KeepAlive::default())
}
