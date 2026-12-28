//! A device woken for a moment, as the core serves it (ADR 0005, 0013), in the app's own types: the app only says what was found.

use pilot::wake;

use crate::{Pilot, SessionSign, person::sign};

/// What a wake found.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum Woken {
    /// An agent asks the person for a session: the latest ask, which it was woken for. The app answers it.
    Asked { ask: SessionSign },
    /// Calls ran: each sentence once, the oldest first, and the latest call's.
    Used { said: Vec<String>, last: String },
    /// Linked, but nothing came.
    NothingUsed,
    /// It never linked, and why.
    CouldNotConnect { reason: String },
    /// The person must sign in again.
    SignedOut,
    /// The person has stopped this device, so nothing ran.
    Off,
}

#[uniffi::export]
impl Pilot {
    /// Serves what woke this device: stays while it is linked and used, a little after its last call, and says what was done.
    pub async fn serve_wake(&self) -> Woken {
        let state = self.state.clone();
        let woken = self.run(async move { anyhow::Ok(wake::serve(&state).await) }).await;
        match woken {
            Ok(wake::Woken::Asked(ask)) => Woken::Asked { ask: sign(&ask) },
            Ok(wake::Woken::Used { said, last }) => Woken::Used { said, last },
            Ok(wake::Woken::NothingUsed) => Woken::NothingUsed,
            Ok(wake::Woken::CouldNotConnect(reason)) => Woken::CouldNotConnect { reason },
            Ok(wake::Woken::SignedOut) => Woken::SignedOut,
            Ok(wake::Woken::Off) => Woken::Off,
            Err(e) => Woken::CouldNotConnect { reason: e.to_string() },
        }
    }

    /// Links for a moment, so Tower hears how this device stands: whether it can be woken, what it offers. False if it did not link.
    pub async fn tell_tower(&self) -> bool {
        let state = self.state.clone();
        self.run(async move { anyhow::Ok(wake::tell_tower(&state).await) }).await.unwrap_or(false)
    }
}
