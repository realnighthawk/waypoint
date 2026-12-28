//! A device woken for a moment (ADR 0005): a phone's notification starts its Pilot to serve what woke it, then sleeps again. How long it
//! stays and what it found are the same on every device that sleeps, so they are the core's (ADR 0013); the device only says them.

use std::time::Duration;

use tokio::time::Instant;

use crate::{api::AppState, link::Linked, person, sessions::Sign};

/// How long a wake waits for each thing.
struct Pace {
    /// The most it may take: iOS gives a notification about 30 seconds.
    at_most: Duration,
    /// How long it stays, once linked, for the call it was woken for; and after the last call, for another.
    for_the_first: Duration,
    for_another: Duration,
    /// How often it looks.
    look: Duration,
    /// Linked this long while stopped, nothing will run.
    off_after: Duration,
}

const DEVICE: Pace = Pace {
    at_most: Duration::from_secs(24),
    for_the_first: Duration::from_secs(8),
    for_another: Duration::from_secs(3),
    look: Duration::from_millis(100),
    off_after: Duration::from_secs(1),
};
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
    serve_after(state, newest(state).await, &DEVICE).await
}

/// `serve`, saying the calls after the one with id `before`, at `pace`.
async fn serve_after(state: &AppState, before: i64, pace: &Pace) -> Woken {
    let (began, mut linked_at, mut last_use) = (Instant::now(), None::<Instant>, None::<Instant>);
    let (mut link, mut activity) = (state.signals.linked.subscribe(), state.activity.subscribe());
    while began.elapsed() < pace.at_most {
        tokio::time::sleep(pace.look).await;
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
        if state.activity.stopped() && now - linked_at > pace.off_after {
            return Woken::Off;
        }
        let quiet = now - last_use.map_or(linked_at, |used| used.max(linked_at));
        if quiet > if last_use.is_none() { pace.for_the_first } else { pace.for_another } {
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

    /// A wake's pace, quicker.
    const QUICK: Pace = Pace {
        at_most: Duration::from_millis(1500),
        for_the_first: Duration::from_millis(300),
        for_another: Duration::from_millis(100),
        look: Duration::from_millis(10),
        off_after: Duration::from_millis(100),
    };

    #[tokio::test]
    async fn a_wake_says_what_was_done_or_why_nothing_was() {
        let fresh = crate::sessions::tests::state;
        let serve = async |state: &AppState| serve_after(state, newest(state).await, &QUICK).await;

        // Never linked: why not.
        let state = fresh().await;
        state.signals.linked.send_replace(Linked::No("no network".into()));
        assert_eq!(serve(&state).await, Woken::CouldNotConnect("no network".into()));

        // Linked, and calls came: each once, oldest first, and the latest.
        let state = fresh().await;
        state.signals.linked.send_replace(Linked::Yes);
        let before = newest(&state).await;
        let agent = Some("https://claude.ai/oauth/claude-client.json");
        for (tool, detail) in [("where", "where this phone is"), ("steps", "your steps"), ("where", "where this phone is")] {
            record(&state.db, "location", tool, None, agent, Some(detail), Outcome::Ok).await;
        }
        let said = vec!["claude checked where this phone is.".to_owned(), "claude checked your steps.".to_owned()];
        assert_eq!(serve_after(&state, before, &QUICK).await, Woken::Used { said, last: "claude checked where this phone is.".into() });

        // Linked while stopped: nothing ran.
        let state = fresh().await;
        state.activity.set_stopped(true);
        state.signals.linked.send_replace(Linked::Yes);
        assert_eq!(serve(&state).await, Woken::Off);

        // Signed out.
        let state = fresh().await;
        state.signals.linked.send_replace(Linked::SignedOut);
        assert_eq!(serve(&state).await, Woken::SignedOut);
        assert!(!tell_tower(&state).await);
    }
}
