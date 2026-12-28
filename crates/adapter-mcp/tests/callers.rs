//! A server told who is calling gets a session per caller, closed once it sits unused.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use adapter_mcp::McpAdapter;
use common::testing::TestEngine;
use pilot::{adapter::Session, connections::Target, oauth::SignIn, secrets::Sealer, services::Auth, store};

const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

#[tokio::test]
async fn an_idle_callers_session_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    let db = store::open(&dir.path().join("pilot.db")).await.unwrap();
    let sign_in = Arc::new(SignIn::new(db, Sealer::from_base64(KEY).unwrap(), None));
    let (_engine, url) = TestEngine::serve(true).await;
    let target = Target { url, auth: Auth::None, headers: BTreeMap::new(), caller_header: Some("x-verified-user".into()) };
    let session = McpAdapter::new(sign_in, Duration::from_millis(300)).session("engine", &target).await.unwrap();

    session.call("headers", None, Some("user_7"), None).await.unwrap();
    assert_eq!(session.caller_sessions(), 1);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(session.caller_sessions(), 0, "an unused session must be closed");

    // The next call opens a new one.
    session.call("headers", None, Some("user_7"), None).await.unwrap();
    assert_eq!(session.caller_sessions(), 1);
}
