//! What is being used on this device right now, and the person's stop: it ends every call that is running and refuses new ones until they
//! resume. The flavour keeps whether it is stopped between runs.

use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::watch;

#[derive(Debug, Clone, PartialEq)]
pub struct Running {
    id: u64,
    pub connection: String,
    pub tool: String,
    /// None is the person themselves.
    pub agent: Option<String>,
    /// What it is about, if the capability says.
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Now {
    pub stopped: bool,
    pub calls: Vec<Running>,
}

#[derive(Default)]
pub struct Activity {
    now: watch::Sender<Now>,
    next: AtomicU64,
}

impl Activity {
    /// Hears every call that starts or ends.
    pub fn subscribe(&self) -> watch::Receiver<Now> {
        self.now.subscribe()
    }

    pub fn stopped(&self) -> bool {
        self.now.borrow().stopped
    }

    pub fn set_stopped(&self, stopped: bool) {
        self.now.send_modify(|now| now.stopped = stopped);
    }

    /// Lists a call as running until what this returns is dropped.
    pub fn begin(&self, connection: &str, tool: &str, agent: Option<&str>, detail: Option<&str>) -> Listed<'_> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let call = Running {
            id,
            connection: connection.to_owned(),
            tool: tool.to_owned(),
            agent: agent.map(str::to_owned),
            detail: detail.map(str::to_owned),
        };
        self.now.send_modify(|now| now.calls.push(call));
        Listed { activity: self, id }
    }

    /// Runs `work`, unless the person stops it first: then it is dropped, and this is None.
    pub async fn until_stopped<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut now = self.now.subscribe();
        let stopped = async { drop(now.wait_for(|now| now.stopped).await) };
        tokio::select! {
            biased;
            () = stopped => None,
            done = work => Some(done),
        }
    }
}

pub struct Listed<'a> {
    activity: &'a Activity,
    id: u64,
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        self.activity.now.send_modify(|now| now.calls.retain(|call| call.id != self.id));
    }
}
