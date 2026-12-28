//! A device woken for a moment (ADR 0005): a phone's notification starts its Pilot to serve what woke it, then sleeps again. How long it
//! stays and what it found are the same on every device that sleeps, so they are the core's (ADR 0013); the device only says them.

use std::time::Duration;

use tokio::time::Instant;

use crate::{api::AppState, link::Linked, person, sessions::Sign};

/// The most a wake may take: iOS gives a notification about 30 seconds.
const AT_MOST: Duration = Duration::from_secs(24);
/// How long it stays, once linked, for the call it was woken for; and after the last call, for another.
const FOR_THE_FIRST: Duration = Duration::from_secs(8);
const FOR_ANOTHER: Duration = Duration::from_secs(3);
/// How often it looks.
const LOOK: Duration = Duration::from_millis(100);
/// Linked this long while stopped, nothing will run.
const OFF_AFTER: Duration = Duration::from_secs(1);
/// How long telling Tower waits for the link, and after it, for what it offers to follow.
const TELLING: Duration = Duration::from_secs(10);
const OFFERED: Duration = Duration::from_millis(700);
/// The most calls a wake says.
const SAID: i64 = 20;

/// What a wake found.
#[derive(Debug, Clone, PartialEq)]
pub enum Woken {
    /// An agent asks the person for a session (ADR 0006): the latest ask, which it was woken for. The app answers it.
    Asked(Sign),
    /// Calls ran: each sentence once, the oldest first, and the latest call's.
    Used { said: Vec<String>, last: String },
    /// Linked, but nothing came.
    NothingUsed,
    /// It never linked, and why.
    CouldNotConnect(String),
    /// The person must sign in again.
    SignedOut,
    /// The person has stopped this device, so nothing ran.
    Off,
}

/// Serves what woke this device: stays while it is linked and used, a little after its last call, and says what was done.
pub async fn serve(state: &AppState) -> Woken {
    serve_after(state, newest(state).await).await
}

/// `serve`, saying the calls after the one with id `before`.
async fn serve_after(state: &AppState, before: i64) -> Woken {
    let (began, mut linked_at, mut last_use) = (Instant::now(), None::<Instant>, None::<Instant>);
    let (mut link, mut activity) = (state.signals.linked.subscribe(), state.activity.subscribe());
    while began.elapsed() < AT_MOST {
        tokio::time::sleep(LOOK).await;
        let now = Instant::now();
        match &*link.borrow_and_update() {
            Linked::SignedOut | Linked::Waiting(_) => return Woken::SignedOut,
            Linked::Yes => _ = linked_at.get_or_insert(now),
            _ => {}
        }
        // A call began or ended.
        if activity.has_changed().unwrap_or(false) {
            last_use = Some(now);
        }
        let busy = !activity.borrow_and_update().calls.is_empty();
        let Some(linked_at) = linked_at.filter(|_| !busy) else { continue };
        if let Some(ask) = state.sessions.signs().await.asks.pop() {
            return Woken::Asked(ask);
        }
        if state.activity.stopped() && now - linked_at > OFF_AFTER {
            return Woken::Off;
        }
        let quiet = now - last_use.map_or(linked_at, |used| used.max(linked_at));
        if quiet > if last_use.is_none() { FOR_THE_FIRST } else { FOR_ANOTHER } {
            break;
        }
    }
    let new = since(state, before).await;
    let Some(last) = new.first().cloned() else {
        if let Linked::No(reason) = &*state.signals.linked.borrow() {
            return Woken::CouldNotConnect(reason.clone());
        }
        return Woken::NothingUsed;
    };
    let mut said: Vec<String> = Vec::new();
    for sentence in new.into_iter().rev() {
        if !said.contains(&sentence) {
            said.push(sentence);
        }
    }
    Woken::Used { said, last }
}

/// Links for a moment, so Tower hears how this device stands: whether it can be woken, what it offers. False if it did not link.
pub async fn tell_tower(state: &AppState) -> bool {
    let mut link = state.signals.linked.subscribe();
    let linked = tokio::time::timeout(TELLING, link.wait_for(|now| *now != Linked::Connecting)).await;
    let linked = linked.is_ok_and(|now| now.is_ok_and(|now| *now == Linked::Yes));
    if linked {
        tokio::time::sleep(OFFERED).await;
    }
    linked
}

async fn newest(state: &AppState) -> i64 {
    sqlx::query_scalar("SELECT coalesce(max(id), 0) FROM tool_calls").fetch_one(&state.db).await.unwrap_or(0)
}

/// The calls after `before`, newest first, in sentences.
async fn since(state: &AppState, before: i64) -> Vec<String> {
    type Row = (String, String, Option<String>, bool, bool, Option<String>, Option<String>);
    let rows: Vec<Row> =
        sqlx::query_as("SELECT connection, tool, agent, ok, denied, error, detail FROM tool_calls WHERE id > $1 ORDER BY id DESC LIMIT $2")
            .bind(before)
            .bind(SAID)
            .fetch_all(&state.db)
            .await
            .unwrap_or_default();
    rows.into_iter()
        .map(|(connection, tool, agent, ok, denied, error, detail)| {
            person::call_words(&connection, &tool, agent.as_deref(), ok, denied, error.as_deref(), detail.as_deref()).sentence
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calls::{Outcome, record};

    #[tokio::test]
    async fn a_wake_says_what_was_done_or_why_nothing_was() {
        // Their databases opened with the clock running; then the clock is the test's, so a wake's seconds pass at once.
        let mut states = Vec::new();
        for _ in 0..4 {
            let state = crate::sessions::tests::state().await;
            newest(&state).await;
            states.push(state);
        }
        tokio::time::pause();
        let mut states = states.into_iter();
        let mut next = || states.next().unwrap();

        // Never linked: why not.
        let state = next();
        state.signals.linked.send_replace(Linked::No("no network".into()));
        assert_eq!(serve(&state).await, Woken::CouldNotConnect("no network".into()));

        // Linked, and calls came: each once, oldest first, and the latest.
        let state = next();
        state.signals.linked.send_replace(Linked::Yes);
        let before = newest(&state).await;
        let agent = Some("https://claude.ai/oauth/claude-client.json");
        for (tool, detail) in [("where", "where this phone is"), ("steps", "your steps"), ("where", "where this phone is")] {
            record(&state.db, "location", tool, None, agent, Some(detail), Outcome::Ok).await;
        }
        let said = vec!["claude checked where this phone is.".to_owned(), "claude checked your steps.".to_owned()];
        assert_eq!(serve_after(&state, before).await, Woken::Used { said, last: "claude checked where this phone is.".into() });

        // Linked while stopped: nothing ran.
        let state = next();
        state.activity.set_stopped(true);
        state.signals.linked.send_replace(Linked::Yes);
        assert_eq!(serve(&state).await, Woken::Off);

        // Signed out.
        let state = next();
        state.signals.linked.send_replace(Linked::SignedOut);
        assert_eq!(serve(&state).await, Woken::SignedOut);
        assert!(!tell_tower(&state).await);
    }
}
