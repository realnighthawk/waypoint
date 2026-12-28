//! What an app gets: its capability is a connection with tools, a missing permission takes the tools away and says why, and what the
//! person disconnected stays so.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{Router, body::Body, http::Request};
use pilot_native::{
    AppControls, CallOutcome, Caller, Capability, CapabilityError, Changes, ContentBlock, Endpoint, EndpointKind, Hardware, Heard, InUse,
    InterfaceAdapter, InterfaceApp, LinkState, Observer, Offer, Pilot, RecordingFormat, Saying, SessionSigns, Settings, Showing,
};
use serde_json::{Value, json};
use tower::ServiceExt;

#[derive(Default)]
struct Clock {
    denied: AtomicBool,
}

#[async_trait::async_trait]
impl Capability for Clock {
    fn tools(&self) -> Result<String, CapabilityError> {
        if self.denied.load(Ordering::SeqCst) {
            return Err(CapabilityError::Unavailable { reason: "the clock is not allowed".into() });
        }
        Ok(json!([{ "name": "now", "description": "The time.", "inputSchema": { "type": "object" }, "annotations": { "readOnlyHint": true } }]).to_string())
    }

    fn about(&self, _: String, arguments: String) -> Result<Option<String>, CapabilityError> {
        Ok(arguments.contains("Goa").then(|| "the time in Goa".into()))
    }

    async fn call(&self, tool: String, arguments: String, caller: Caller) -> Result<Vec<ContentBlock>, CapabilityError> {
        if arguments.contains("who") {
            return Ok(vec![ContentBlock::Text { text: caller.by }]);
        }
        // A picture of the clock face, and the time in words beside it (ADR 0012).
        if arguments.contains("face") {
            return Ok(vec![
                ContentBlock::Image { data: vec![0xff, 0xd8, 0xff], mime_type: "image/jpeg".into() },
                ContentBlock::Text { text: "noon".into() },
            ]);
        }
        if arguments.contains("mars") {
            return Err(CapabilityError::Failed { reason: "no clock there".into() });
        }
        if arguments.contains("forever") {
            std::future::pending::<()>().await;
        }
        Ok(vec![ContentBlock::Text { text: format!("{tool} {arguments}") }])
    }

    fn watch(&self, _: String, _: String, _: Arc<Changes>) -> Result<bool, CapabilityError> {
        Ok(false)
    }
}

#[derive(Default)]
struct Seen(Mutex<Vec<LinkState>>, Mutex<Vec<InUse>>, Mutex<Option<SessionSigns>>);

impl Observer for Seen {
    fn link_changed(&self, state: LinkState) -> Result<(), CapabilityError> {
        self.0.lock().unwrap().push(state);
        Ok(())
    }
    fn in_use(&self, calls: Vec<InUse>) -> Result<(), CapabilityError> {
        *self.1.lock().unwrap() = calls;
        Ok(())
    }
    fn sessions_changed(&self, now: SessionSigns) -> Result<(), CapabilityError> {
        *self.2.lock().unwrap() = Some(now);
        Ok(())
    }
}

fn start(dir: &std::path::Path, clock: Arc<Clock>, seen: Arc<Seen>) -> Arc<Pilot> {
    let settings = Settings {
        data_dir: dir.to_str().unwrap().into(),
        secret_key: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=".into(),
        device_id: "mac".into(),
        kind: "mac".into(),
        tower_url: "http://127.0.0.1:9".into(),
        sign_in_redirect: "waypoint:/signed-in".into(),
        wake_url: None,
        stopped: false,
    };
    let offer = Offer { name: "clock".into(), display_name: "Clock".into(), description: "Tells the time.".into(), capability: clock };
    Pilot::start(settings, vec![offer], None, seen).unwrap()
}

/// A device whose only hardware is a speaker with a voice of its own, which says what it said.
#[derive(Default)]
struct Speaker(Mutex<Vec<String>>);

#[async_trait::async_trait]
impl InterfaceAdapter for Speaker {
    fn hardware(&self) -> Hardware {
        let speaker = Endpoint { kind: EndpointKind::Speaker, name: None, only_while_open: false };
        Hardware {
            sees: vec![],
            hears: vec![],
            speaks: vec![speaker],
            shows: vec![],
            speech_to_words: false,
            words_to_speech: true,
            formats: vec![],
            controls: false,
            apps: vec![],
        }
    }
    async fn read(&self, _: InterfaceApp, _: Option<String>, _: Option<String>) -> Result<AppControls, CapabilityError> {
        unreachable!("it has no controls")
    }
    async fn press(&self, _: String) -> Result<AppControls, CapabilityError> {
        unreachable!("it has no controls")
    }
    async fn type_into(&self, _: String, _: String, _: bool, _: bool) -> Result<AppControls, CapabilityError> {
        unreachable!("it has no controls")
    }
    fn control(&self, _: String) -> Option<String> {
        None
    }
    async fn see(&self, _: Endpoint, _: Option<InterfaceApp>, _: u32) -> Result<Vec<u8>, CapabilityError> {
        unreachable!("it sees nothing")
    }
    async fn hear(
        &self,
        _: Endpoint,
        _: Option<InterfaceApp>,
        _: f64,
        _: Option<RecordingFormat>,
        _: bool,
    ) -> Result<Heard, CapabilityError> {
        unreachable!("it hears nothing")
    }
    async fn speak(&self, _: Endpoint, what: Saying) -> Result<(), CapabilityError> {
        let Saying::Words { words } = what else { unreachable!("asked for words") };
        self.0.lock().unwrap().push(words);
        Ok(())
    }
    async fn show(&self, _: Endpoint, _: Showing) -> Result<(), CapabilityError> {
        unreachable!("it shows nothing")
    }
    fn listen(&self, _: Endpoint, _: Option<InterfaceApp>, _: Arc<Changes>) -> Result<(), CapabilityError> {
        unreachable!("it hears nothing")
    }
}

/// The interface is the core's, made from what the device says it has (ADR 0015): a speaker, here, and so `speak` alone.
#[test]
fn the_interface_is_made_from_what_the_device_has() {
    let dir = tempfile::tempdir().unwrap();
    let settings = Settings {
        data_dir: dir.path().to_str().unwrap().into(),
        secret_key: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=".into(),
        device_id: "kitchen".into(),
        kind: "linux".into(),
        tower_url: "http://127.0.0.1:9".into(),
        sign_in_redirect: "waypoint:/signed-in".into(),
        wake_url: None,
        stopped: false,
    };
    let speaker = Arc::new(Speaker::default());
    let pilot = Pilot::start(settings, vec![], Some(speaker.clone()), Arc::new(Seen::default())).unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let offered = until(&pilot.app, "/api/tools/offered", |b| b["tools"].as_array().is_some_and(|t| !t.is_empty())).await;
        let names: Vec<_> = offered["tools"].as_array().unwrap().iter().map(|t| t["name"].clone()).collect();
        assert_eq!(names, [json!("speak")]);
        let (_, services) = send(&pilot.app, "GET", "/api/services", Value::Null).await;
        assert!(services["items"][0]["description"].as_str().unwrap().ends_with("On kitchen."), "{services}");
        let (code, said) =
            send(&pilot.app, "POST", "/api/tools/call", json!({ "name": "interface__speak", "arguments": { "words": "Dinner" } })).await;
        assert_eq!((code, &said["content"][0]["text"]), (200, &json!("Said.")), "{said}");
        assert_eq!(*speaker.0.lock().unwrap(), ["Dinner"]);
    });
}

async fn send(app: &Router, method: &str, path: &str, body: Value) -> (u16, Value) {
    let request = Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body.to_string()));
    let answer = app.clone().oneshot(request.unwrap()).await.unwrap();
    let status = answer.status().as_u16();
    let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn until(app: &Router, path: &str, check: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..100 {
        let (_, body) = send(app, "GET", path, Value::Null).await;
        if check(&body) {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("{path} never became as expected: {}", send(app, "GET", path, Value::Null).await.1);
}

#[test]
fn an_apps_capability_is_a_connection_like_any_other() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, seen) = (Arc::new(Clock::default()), Arc::new(Seen::default()));
    let pilot = start(dir.path(), clock.clone(), seen.clone());
    let test = tokio::runtime::Runtime::new().unwrap();
    test.block_on(async {
        let status = |want: &'static str| move |b: &Value| b["items"][0]["status"] == want;
        until(&pilot.app, "/api/connections", status("available")).await;
        // Named as the device names it for Tower (ADR 0008).
        until(&pilot.app, "/api/tools/offered", |b| b["tools"][0]["name"] == "now").await;

        let (code, answer) =
            send(&pilot.app, "POST", "/api/tools/call", json!({ "name": "clock__now", "arguments": { "in": "Goa" } })).await;
        assert_eq!((code, &answer["content"][0]["text"]), (200, &json!(r#"now {"in":"Goa"}"#)), "{answer}");
        let (code, answer) =
            send(&pilot.app, "POST", "/api/tools/call", json!({ "name": "clock__now", "arguments": { "in": "mars" } })).await;
        assert_eq!((code, &answer["isError"], &answer["content"][0]["text"]), (200, &json!(true), &json!("no clock there")), "{answer}");

        // The app reads the same log, a page at a time, and is told in words what it asked wrongly.
        let page = |path: &str| pilot.request("GET".into(), path.to_owned(), None);
        let calls: Value = serde_json::from_str(&page("/api/calls").await.unwrap()).unwrap();
        let oks: Vec<_> = calls["items"].as_array().unwrap().iter().map(|c| c["ok"].as_bool().unwrap()).collect();
        assert_eq!(oks, [false, true], "newest first: {calls}");
        assert_eq!((&calls["items"][0]["detail"], &calls["items"][1]["detail"]), (&Value::Null, &json!("the time in Goa")));
        assert_eq!((&calls["items"][0]["error"], &calls["items"][1]["error"]), (&json!("no clock there"), &Value::Null));
        let older = page(&format!("/api/calls?before={}", calls["items"][0]["id"])).await.unwrap();
        assert_eq!(serde_json::from_str::<Value>(&older).unwrap()["items"].as_array().unwrap().len(), 1);
        let off = json!({ "connection": "clock", "tools": { "now": false } }).to_string();
        assert_eq!(pilot.request("POST".into(), "/api/tool-switches".into(), Some(off.clone())).await.unwrap(), "");
        until(&pilot.app, "/api/tools/offered", |b| b["tools"] == json!([])).await;
        pilot.request("POST".into(), "/api/tool-switches".into(), Some(off.replace("false", "true"))).await.unwrap();
        let wrong = json!({ "connection": "clock", "tools": { "later": false } }).to_string();
        let said = pilot.request("POST".into(), "/api/tool-switches".into(), Some(wrong)).await.unwrap_err().to_string();
        assert_eq!(said, r#""clock" has no tool "later""#);

        // Switched off whole, it offers and runs nothing; on again, it is as it was.
        let switch = |on: bool| pilot.request("PATCH".into(), "/api/connections/clock".into(), Some(json!({ "enabled": on }).to_string()));
        switch(false).await.unwrap();
        assert_eq!(send(&pilot.app, "GET", "/api/tools/offered", Value::Null).await.1["tools"], json!([]));
        assert_eq!(send(&pilot.app, "POST", "/api/tools/call", json!({ "name": "clock__now" })).await.0, 400);
        assert_eq!(send(&pilot.app, "GET", "/api/connections", Value::Null).await.1["items"][0]["enabled"], false);
        switch(true).await.unwrap();
        assert_eq!(send(&pilot.app, "POST", "/api/tools/call", json!({ "name": "clock__now" })).await.0, 200);

        // A call is for the agent Tower named: the capability is told, by its name for the person, and the person themselves are "You".
        let asked = |agent: Option<&'static str>| {
            let app = pilot.app.clone();
            async move {
                let mut request = Request::builder().method("POST").uri("/api/tools/call").header("content-type", "application/json");
                if let Some(agent) = agent {
                    request = request.header("x-waypoint-agent", agent);
                }
                let body = json!({ "name": "clock__now", "arguments": { "who": true } }).to_string();
                let answer = app.oneshot(request.body(Body::from(body)).unwrap()).await.unwrap();
                let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX).await.unwrap();
                serde_json::from_slice::<Value>(&bytes).unwrap()["content"][0]["text"].clone()
            }
        };
        assert_eq!(asked(Some("https://claude.ai/oauth/claude-client.json")).await, json!("claude"));
        assert_eq!(asked(None).await, json!("You"));

        // An answer may be an image beside words, as MCP carries them.
        let (code, face) =
            send(&pilot.app, "POST", "/api/tools/call", json!({ "name": "clock__now", "arguments": { "face": true } })).await;
        assert_eq!(code, 200);
        assert_eq!(
            face["content"],
            json!([{ "type": "image", "data": "/9j/", "mimeType": "image/jpeg" }, { "type": "text", "text": "noon" }])
        );

        // The sessions are told as soon as it starts: none yet.
        let told = seen.2.lock().unwrap().clone().expect("the sessions were told");
        assert_eq!((told.seq, told.asks.len(), told.running.len()), (1, 0, 0));

        // A call shows while it runs. Stopped, it ends there and nothing runs, until the person resumes.
        let in_use = async |want: &[InUse]| {
            for _ in 0..100 {
                if *seen.1.lock().unwrap() == want {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            panic!("never in use: {want:?}");
        };
        let app = pilot.app.clone();
        let endless = tokio::spawn(async move {
            send(&app, "POST", "/api/tools/call", json!({ "name": "clock__now", "arguments": { "in": "Goa forever" } })).await
        });
        // By what it is about, which no call before it has: one that is just ending may still be listed.
        in_use(&[InUse {
            connection: "clock".into(),
            tool: "now".into(),
            agent: None,
            detail: Some("the time in Goa".into()),
            sentence: "You: the time in Goa".into(),
        }])
        .await;
        pilot.set_stopped(true);
        let (code, answer) = tokio::time::timeout(Duration::from_secs(5), endless).await.unwrap().unwrap();
        assert_eq!((code, &answer["error"]), (502, &json!("clock__now was stopped before it finished")));
        in_use(&[]).await;
        let (code, answer) = send(&pilot.app, "POST", "/api/tools/call", json!({ "name": "clock__now" })).await;
        assert_eq!((code, &answer["error"]), (400, &json!("clock__now is not available")));
        let (_, log) = send(&pilot.app, "GET", "/api/calls?limit=2", Value::Null).await;
        let said: Vec<_> = log["items"].as_array().unwrap().iter().map(|c| (&c["denied"], &c["error"])).collect();
        assert_eq!(said, [(&json!(true), &json!("this device was stopped")), (&json!(false), &json!("stopped while it ran"))]);
        pilot.set_stopped(false);
        assert_eq!(send(&pilot.app, "POST", "/api/tools/call", json!({ "name": "clock__now" })).await.0, 200);
        // The same log in the app's own types, with its words (ADR 0013).
        let typed = pilot.calls(3, None).await.unwrap();
        let said: Vec<_> = typed.iter().map(|c| (c.outcome, c.sentence.as_str())).collect();
        assert_eq!(said[..2], [(CallOutcome::Ran, "You checked clock, now."), (CallOutcome::Denied, "You were refused clock.")]);
        assert_eq!(typed[1].why, "this device was stopped");
        assert!(typed[0].at > std::time::SystemTime::now() - Duration::from_secs(60));
        let older = pilot.calls(3, Some(typed[0].id)).await.unwrap();
        assert_eq!(older[0].id, typed[1].id, "a page before it");

        clock.denied.store(true, Ordering::SeqCst);
        pilot.reopen("clock".into());
        let gone = until(&pilot.app, "/api/connections", status("unavailable")).await;
        assert_eq!(gone["items"][0]["last_error"], "the clock is not allowed");
        let (_, offered) = send(&pilot.app, "GET", "/api/tools/offered", Value::Null).await;
        assert_eq!(offered["tools"], json!([]));
        clock.denied.store(false, Ordering::SeqCst);
        pilot.reopen("clock".into());
        until(&pilot.app, "/api/connections", status("available")).await;

        for _ in 0..100 {
            if matches!(seen.0.lock().unwrap().last(), Some(LinkState::Down { .. })) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let states = seen.0.lock().unwrap().clone();
        assert!(matches!(states.last(), Some(LinkState::Down { reason }) if reason.contains("127.0.0.1:9")), "{states:?}");

        // Asked to, it dials at once and not when the next retry is due.
        let tries = || seen.0.lock().unwrap().iter().filter(|s| matches!(s, LinkState::Down { .. })).count();
        tokio::time::sleep(Duration::from_millis(3500)).await; // three tries in, the next is four seconds away
        let before = tries();
        pilot.dial();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(tries() > before, "dialed on demand");

        assert_eq!(send(&pilot.app, "DELETE", "/api/connections/clock", Value::Null).await.0, 204);
    });
    drop(pilot);
    let pilot = start(dir.path(), clock, seen);
    test.block_on(async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(send(&pilot.app, "GET", "/api/connections", Value::Null).await.1["items"], json!([]), "disconnected stays disconnected");
        assert_eq!(
            send(&pilot.app, "GET", "/api/services", Value::Null).await.1["items"][0]["name"],
            "clock",
            "and can be connected again"
        );
    });
}
