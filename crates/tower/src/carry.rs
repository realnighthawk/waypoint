//! Carrying a session's steps to the person while its device sleeps (ADR 0007 decisions 4 and 5). The device gave an address from whoever
//! fronts Tower, and a key of its own; Tower seals each step with the key, under the session's id, and posts it there, then posts that the
//! session ended. Tower knows no notification service: the front turns a post into what the platform has, as it does a wake. What it posts
//! is `{"sealed": base64}` for a step, `{"end": true}` once the session ended; the front and the platform see only sealed bytes.

use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use common::seal::Sealer;
use tokio::sync::mpsc;

use crate::kept::Carry;

const HTTP: Duration = Duration::from_secs(10);

/// Posts one session's steps to its address, in the order they were sent: one task per session, so a later step never lands first.
#[derive(Clone)]
pub struct Carrier(mpsc::UnboundedSender<Post>);

enum Post {
    Step(String),
    End,
}

impl Carrier {
    /// None: the key the device gave is not one.
    pub fn start(http: reqwest::Client, session: String, carry: &Carry) -> Option<Self> {
        let sealer = Sealer::from_base64(&carry.key).ok()?;
        let (posts, mut posting) = mpsc::unbounded_channel();
        let address = carry.address.clone();
        tokio::spawn(async move {
            while let Some(post) = posting.recv().await {
                let end = matches!(post, Post::End);
                let body = match post {
                    Post::Step(text) => serde_json::json!({ "sealed": STANDARD.encode(sealer.seal(&session, text.as_bytes())) }),
                    Post::End => serde_json::json!({ "end": true }),
                };
                let sent = http.post(&address).header(http::header::CONTENT_TYPE, "application/json").body(body.to_string()).timeout(HTTP);
                match sent.send().await {
                    // What showed it is gone (the person dismissed it, say): nothing more goes there.
                    Ok(answer) if answer.status() == http::StatusCode::GONE => break,
                    Ok(answer) if !answer.status().is_success() => {
                        tracing::warn!(session, status = %answer.status(), "posting a session's step")
                    }
                    // A step lost is not sent again: the next one says what is new, and the device's own link has them all.
                    Err(e) => tracing::warn!(session, error = %e.without_url(), "posting a session's step"),
                    Ok(_) => {}
                }
                if end {
                    break;
                }
            }
        });
        Some(Self(posts))
    }

    pub fn step(&self, text: &str) {
        let _ = self.0.send(Post::Step(text.to_owned()));
    }

    /// The session ended: said once, and nothing goes after it.
    pub fn end(&self) {
        let _ = self.0.send(Post::End);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, routing::post};
    use serde_json::Value;

    const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

    /// A front that takes what is posted to it, in order.
    async fn front() -> (String, mpsc::UnboundedReceiver<Value>) {
        let (took, taken) = mpsc::unbounded_channel();
        async fn take(State(took): State<mpsc::UnboundedSender<Value>>, Json(posted): Json<Value>) -> http::StatusCode {
            took.send(posted).ok();
            http::StatusCode::ACCEPTED
        }
        let app = Router::new().route("/a", post(take)).with_state(took);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        (format!("http://{at}/a"), taken)
    }

    #[tokio::test]
    async fn steps_go_sealed_for_the_device_in_order_then_the_end() {
        let (address, mut taken) = front().await;
        let carrier = Carrier::start(reqwest::Client::new(), "s1".into(), &Carry { address, key: KEY.into() }).unwrap();
        carrier.step("the first step");
        carrier.step("the second step");
        carrier.end();
        carrier.step("after its end");

        let sealer = Sealer::from_base64(KEY).unwrap();
        for want in ["the first step", "the second step"] {
            let posted = taken.recv().await.unwrap();
            let sealed = STANDARD.decode(posted["sealed"].as_str().unwrap()).unwrap();
            assert!(!String::from_utf8_lossy(&sealed).contains("step"), "the front sees only sealed bytes");
            assert_eq!(sealer.open("s1", &sealed).unwrap(), want.as_bytes());
            assert!(sealer.open("s2", &sealed).is_err(), "it opens only as this session's");
        }
        assert_eq!(taken.recv().await.unwrap(), serde_json::json!({ "end": true }));
        assert!(tokio::time::timeout(Duration::from_millis(300), taken.recv()).await.is_err(), "nothing after its end");
    }

    #[test]
    fn a_key_that_is_not_one_carries_nothing() {
        assert!(Carrier::start(reqwest::Client::new(), "s1".into(), &Carry { address: "http://x".into(), key: "AAEC".into() }).is_none());
    }
}
