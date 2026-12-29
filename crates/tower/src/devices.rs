//! The devices Tower can reach now, and what each declared. A linked one is held for as long as its link is open: the device is the authority,
//! and a dropped link takes its declarations with it. One that sleeps between links (a phone) stays, with what it last declared and offered, and is
//! woken when something is asked of it. Requests to a device go over its link.
//!
//! ponytail: one Tower replica, since links are held in this process. Lift it by having replicas share who holds which link.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use axum::body::Body;
use common::link::{self, Declaration, Down, FollowRequest, FollowState, Offers, WAKE_TIMEOUT};
use http::{Request, Response};
use rmcp::model::Tool;
use tokio::sync::broadcast;
use tokio_yamux::Control;

/// A device just called is not called again: it is on its way.
const CALLED: Duration = Duration::from_secs(5);
/// How long to give a call before making it again: a notification can be lost.
const AGAIN: Duration = Duration::from_secs(7);
const HTTP: Duration = Duration::from_secs(10);

pub struct Devices {
    held: Mutex<HashMap<String, Held>>,
    /// Fires on anything a wait here may be for: a device linking or unlinking, an ask or step to send, a session's word.
    changed: broadcast::Sender<()>,
    /// Fires only when the tools agents see may have changed: a device links, unlinks, declares, or says something changed. Agents
    /// that hear it list the tools again, a list as long as every device's tools, so a session's words must not fire it.
    tools: broadcast::Sender<()>,
    /// How many times the tools agents see may have changed, so a list made before the last change is known to be old.
    generation: AtomicU64,
    /// The sessions devices are following or reporting progress on, by the session's id, and what each has last said (ADR 0006). A device runs
    /// any number at once (ADR 0011); one that ended is kept a while for whoever waits on it to hear how (`prune`).
    sessions: Mutex<HashMap<String, Session>>,
    http: reqwest::Client,
}

/// How a session ends when its agent says it is done with it.
pub const AGENT_DONE: &str = "the agent is done";
/// A session a device is following or reporting progress on for someone, among any others it runs (ADR 0011).
#[derive(Clone)]
struct Session {
    id: String,
    /// The device it runs on.
    device: String,
    /// When it was opened, in the order sessions were: its device's link is told what each has to say in that order.
    opened: u64,
    /// When it ended, to be let go of a while after (`prune`).
    ended_at: Option<Instant>,
    /// Who asked for it, so only they may wait on it or send to it.
    owner: String,
    /// The ask to hold, until the person answers it. Kept apart from the steps because a link that does not last —
    /// a phone's waking extension, say — must not consume it from the app that will show it: it is offered again to
    /// each link that connects, until `say` hears the answer. None once answered.
    ask: Option<Down>,
    /// Whether the ask has been sent to the link connected now, so it is not offered to that link twice.
    ask_sent: bool,
    /// Progress steps, each told to its link once, in order.
    pending: VecDeque<Down>,
    /// What it has said since it began.
    said: Updates,
    /// Where its steps go while its device sleeps, if the device said (ADR 0007 decision 4).
    carrier: Option<crate::carry::Carrier>,
    /// Its latest step, in memory only: posted when the device says where to, as a step sent before that would show nowhere.
    last_step: Option<String>,
}

impl Session {
    fn new(id: String, device: String, owner: String, ask: Option<Down>) -> Self {
        static OPENED: AtomicU64 = AtomicU64::new(0);
        let opened = OPENED.fetch_add(1, Ordering::Relaxed);
        Self {
            id,
            device,
            opened,
            ended_at: None,
            owner,
            ask,
            ask_sent: false,
            pending: VecDeque::new(),
            said: Updates::default(),
            carrier: None,
            last_step: None,
        }
    }

    /// It ended, and why, unless it had: its first end is the one, as a device says its end again on each link, and the agent or the time
    /// may have ended it before. Whatever shows its steps while the device sleeps hears it ended. False: it had already.
    fn finish(&mut self, why: String) -> bool {
        if self.said.ended.is_some() {
            return false;
        }
        self.said.ended = Some(why);
        self.ended_at = Some(Instant::now());
        if let Some(carrier) = self.carrier.take() {
            carrier.end();
        }
        true
    }
}

/// What a session has said that an agent asking for its next word should hear.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// It changed, and this is the latest word.
    Update(Updates),
    /// It ended, and why, with its last word.
    Ended { why: String, text: String },
    /// Nothing new within the time given.
    NoChange,
    /// There is no such session, or it is not this caller's.
    Gone,
}

/// What happened when an agent sent a step of a progress session to its device.
#[derive(Debug, Clone, PartialEq)]
pub enum Word {
    /// The step is on its way to the device.
    Sent,
    /// The session ended, and why: the agent should not send more steps.
    Ended(String),
    /// There is no such session, or it is not this caller's.
    Gone,
}

/// What a session has said since it began.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Updates {
    /// Its number, from 1; `0` is the session itself beginning or ending.
    pub seq: u64,
    /// Its last word.
    pub text: String,
    /// Whether it has ended, and why.
    pub ended: Option<String>,
    /// How many images or recordings the last change has besides its words, kept on the device for Tower to fetch (ADR 0012 decision 7).
    pub media: u32,
}

struct Held {
    /// None: asleep.
    link: Option<Link>,
    declared: Declaration,
    /// How to wake it, if it sleeps between links.
    wake: Option<String>,
    offers: Offers,
    called: Option<Instant>,
}

struct Link {
    /// Which link holds the device, so a late close of an old link does not remove a newer one.
    id: u64,
    /// Opens streams on the link, one per request.
    control: Control,
}

#[derive(Debug, thiserror::Error)]
pub enum RequestError {
    #[error("device {0:?} is not linked")]
    NotLinked(String),
    #[error("device {device:?} is asleep and did not wake: {why}")]
    Asleep { device: String, why: String },
    #[error("the link to {device:?} failed: {error:#}")]
    Link { device: String, error: anyhow::Error },
}

impl Default for Devices {
    fn default() -> Self {
        Self {
            held: Mutex::default(),
            changed: broadcast::channel(16).0,
            tools: broadcast::channel(16).0,
            generation: AtomicU64::new(0),
            sessions: Mutex::default(),
            http: reqwest::Client::new(),
        }
    }
}

/// Whether Tower may post there to wake a device: a public address, or for a test this machine.
pub fn wakes(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| u.scheme() == "https" || u.host_str() == Some("127.0.0.1"))
}

impl Devices {
    /// Admits a device's link, unless another link holds the same id. One `proven` to be the same device's takes the place of its last, which may
    /// be dead without anybody having noticed: the device changed networks, say. One that can be woken keeps what it offered until it says anew.
    pub fn attach(&self, id: &str, link: u64, control: Control, proven: bool, wake: Option<String>) -> Result<(), String> {
        let mut held = self.held.lock().unwrap();
        let last = held.remove(id);
        if !proven && last.as_ref().is_some_and(|h| h.link.is_some()) {
            held.insert(id.to_owned(), last.expect("checked"));
            return Err(format!("device {id:?} is already linked"));
        }
        let (last, declared, offers) = match last {
            Some(h) if wake.is_some() => (h.link, h.declared, h.offers),
            Some(h) => (h.link, Declaration::default(), Offers::default()),
            None => (None, Declaration::default(), Offers::default()),
        };
        held.insert(id.to_owned(), Held { link: Some(Link { id: link, control }), declared, wake, offers, called: None });
        drop(held);
        if let Some(mut last) = last {
            tokio::spawn(async move { last.control.close().await });
        }
        self.notify();
        Ok(())
    }

    /// Holds a device that sleeps, as it was when Tower last ran.
    pub fn asleep(&self, id: String, wake: String, declared: Declaration, offers: Offers) {
        self.held.lock().unwrap().insert(id, Held { link: None, declared, wake: Some(wake), offers, called: None });
    }

    /// Takes a device's declaration. Its connections are its own, whatever another device calls its own (ADR 0008); an app API is reached by
    /// its name alone, so one another device already serves stays with that device, and is logged. The rest is kept, and given.
    pub fn declare(&self, id: &str, mut declared: Declaration) -> Declaration {
        let mut held = self.held.lock().unwrap();
        for (other, holder) in held.iter().filter(|(other, _)| *other != id) {
            declared.apps.retain(|app| {
                let taken = holder.declared.apps.contains(app);
                if taken {
                    tracing::error!(device = id, holder = %other, name = %app, "app is already served by another device; ignored");
                }
                !taken
            });
        }
        if let Some(entry) = held.get_mut(id) {
            entry.declared = declared.clone();
        }
        drop(held);
        self.notify();
        declared
    }

    /// Takes what a device that can be woken offers, for while it sleeps.
    pub fn offered(&self, id: &str, offers: Offers) {
        if let Some(entry) = self.held.lock().unwrap().get_mut(id) {
            entry.offers = offers;
        }
        self.notify();
    }

    /// Its person signed it out: it is no more woken, and once its link ends it is not held, nor anything it offered listed. Its link may
    /// have ended already, as the device lets go of it at once: then it is let go of now.
    pub fn signed_out(&self, id: &str) {
        let mut held = self.held.lock().unwrap();
        if let Some(entry) = held.get_mut(id) {
            (entry.wake, entry.offers) = (None, Offers::default());
            if entry.link.is_none() {
                held.remove(id);
            }
        }
        drop(held);
        self.notify();
    }

    pub fn detach(&self, id: &str, link: u64) {
        let mut held = self.held.lock().unwrap();
        let Some(entry) = held.get_mut(id).filter(|h| h.link.as_ref().is_some_and(|l| l.id == link)) else { return };
        if entry.wake.is_some() {
            entry.link = None; // asleep, which changes nothing agents see
            return;
        }
        held.remove(id);
        drop(held);
        self.notify();
    }

    /// Lets go of a device, and ends its link if it has one.
    pub async fn remove(&self, id: &str) {
        let gone = self.held.lock().unwrap().remove(id);
        if let Some(gone) = gone {
            if let Some(mut link) = gone.link {
                link.control.close().await;
            }
            self.notify();
        }
    }

    /// The devices or what they offer may have changed: agents list their tools again, and whatever waits here looks again.
    pub fn notify(&self) {
        // Counted before agents hear of it, so a list they ask for after hearing is never taken for current.
        self.generation.fetch_add(1, Ordering::SeqCst);
        let _ = self.tools.send(()); // nobody listening is fine
        self.stir();
    }

    /// Something a wait here may be for happened, and the tools did not change: a session's ask, step or word.
    fn stir(&self) {
        let _ = self.changed.send(());
    }

    /// Which change of the tools agents see is the latest (`notify`).
    pub fn tools_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Hears each time the tools agents see may have changed.
    pub fn subscribe(&self) -> broadcast::Receiver<()> {
        self.tools.subscribe()
    }

    /// A device that has a connection of this name now: the first, by id, when several do.
    pub fn serving_connection(&self, name: &str) -> Option<String> {
        self.serving_connections(name).into_iter().next()
    }

    /// Every device that has a connection of this name now, by id: each names its own (ADR 0008).
    pub fn serving_connections(&self, name: &str) -> Vec<String> {
        let mut serving: Vec<String> = self
            .held
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, h)| h.declared.connections.iter().any(|c| c == name))
            .map(|(id, _)| id.clone())
            .collect();
        serving.sort();
        serving
    }

    /// Whether `device` offers a service of this name for connecting now.
    pub fn offers(&self, device: &str, service: &str) -> bool {
        self.held.lock().unwrap().get(device).is_some_and(|h| h.declared.services.iter().any(|s| s == service))
    }

    /// Whether `device` has a connection of this name now.
    pub fn declares(&self, device: &str, name: &str) -> bool {
        self.held.lock().unwrap().get(device).is_some_and(|h| h.declared.connections.iter().any(|c| c == name))
    }

    /// The device that offers a service for connecting now.
    pub fn offering_service(&self, name: &str) -> Option<String> {
        self.find(|d| d.services.iter().any(|s| s == name))
    }

    /// The device that serves an app API now.
    pub fn serving_app(&self, name: &str) -> Option<String> {
        self.find(|d| d.apps.iter().any(|a| a == name))
    }

    /// Every device held now, by id: whether it is linked (it is asleep otherwise), and what it declared.
    pub fn declarations(&self) -> Vec<(String, bool, Declaration)> {
        let mut all: Vec<_> = self.held.lock().unwrap().iter().map(|(id, h)| (id.clone(), h.link.is_some(), h.declared.clone())).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    /// Every device linked now, by id.
    pub fn linked(&self) -> Vec<String> {
        self.declarations().into_iter().filter(|(_, linked, _)| *linked).map(|(id, ..)| id).collect()
    }

    /// What each sleeping device offers `agent`, or the person if None, by the device's id.
    pub fn offered_asleep(&self, agent: Option<&str>) -> Vec<(String, Vec<Tool>)> {
        let held = self.held.lock().unwrap();
        let offers = |o: &Offers| match agent {
            None => o.person.clone(),
            Some(agent) => o.agents.get(agent).unwrap_or(&o.anyone).clone(),
        };
        let mut all: Vec<_> = held.iter().filter(|(_, h)| h.link.is_none()).map(|(id, h)| (id.clone(), offers(&h.offers))).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    /// Which tool of a sleeping device's a name is, by the name the device gave it, for the person's view of the device.
    pub fn tool_asleep(&self, device: &str, name: &str) -> Option<common::contract::ToolName> {
        self.held.lock().unwrap().get(device).and_then(|h| h.offers.tool_of(name))
    }

    /// Whether Tower holds this device, linked or asleep: what a tool's name says to route to.
    pub fn knows(&self, device: &str) -> bool {
        self.held.lock().unwrap().contains_key(device)
    }

    /// The device whose published name this is, as its tools' names begin: `abisheks_macbook_pro` is `abisheks-macbook-pro`.
    pub fn named(&self, published: &str) -> Option<String> {
        self.held.lock().unwrap().keys().find(|id| common::contract::published(id) == published).cloned()
    }

    /// Asks a device to follow something for a bounded time (ADR 0006), and gives the session's id. Its own words come back as `Up::Follow`.
    /// The ask waits on the device's own link, which is the only stream it reads frames from; one that sleeps is woken first, as for any request.
    pub async fn begin(&self, device: &str, owner: &str, request: FollowRequest) -> Result<String, RequestError> {
        let id = Self::new_id();
        self.open(device, owner, Down::Follow { id: id.clone(), request }).await.map(|()| id)
    }

    /// Asks a device to show the person an agent's progress on something it is doing, for a bounded time (ADR 0006), and gives the session's id.
    /// The agent's steps go to the device as `word`; the ask and the steps wait on the device's own link, as for `begin`.
    pub async fn begin_progress(&self, device: &str, owner: &str, seconds: u32, agent: Option<String>) -> Result<String, RequestError> {
        let id = Self::new_id();
        self.open(device, owner, Down::Progress { id: id.clone(), seconds, agent }).await.map(|()| id)
    }

    /// An id for a new session, unique to this Tower.
    pub fn new_id() -> String {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|s| s.as_nanos()).unwrap_or_default();
        format!("{nanos:x}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// Lets go of the sessions that ended more than `after` ago: whoever waited on one has heard how it ended, and Tower's record keeps it.
    pub fn prune(&self, after: Duration) {
        self.sessions.lock().unwrap().retain(|_, s| s.ended_at.is_none_or(|at| at.elapsed() < after));
    }

    /// Ends a session its device did not say ended, as Tower's record has it ended: its ask goes, and whoever waits on it hears why.
    pub fn end(&self, id: &str, why: &str) {
        let mut held = self.sessions.lock().unwrap();
        let Some(session) = held.get_mut(id) else { return };
        session.finish(why.to_owned());
        session.ask = None;
        drop(held);
        self.stir();
    }

    /// Holds a session again as Tower kept it, when Tower starts: its ask, if not answered, is offered to the device's next link.
    pub fn restore(&self, open: crate::kept::Open) {
        let mut session = Session::new(open.id, open.device, open.owner, open.ask);
        session.carrier = open.carry.and_then(|carry| crate::carry::Carrier::start(self.http.clone(), session.id.clone(), &carry));
        self.sessions.lock().unwrap().insert(session.id.clone(), session);
    }

    /// Opens one session with its ask, whose id is the session's (`new_id`): held before the link is woken, so an ask made while it links is
    /// not lost.
    pub async fn open(&self, device: &str, owner: &str, ask: Down) -> Result<(), RequestError> {
        let id = match &ask {
            Down::Follow { id, .. } | Down::Progress { id, .. } => id.clone(),
            other => unreachable!("not an ask: {other:?}"),
        };
        // Beside whatever else runs on the device: no session ends another (ADR 0011).
        self.sessions.lock().unwrap().insert(id.clone(), Session::new(id.clone(), device.to_owned(), owner.to_owned(), Some(ask)));
        self.stir(); // its link has something to say
        // Waking a sleeping device is the same as for any request; the ask itself waits on its link's own stream (`take`).
        if let Err(e) = self.reach(device).await {
            self.sessions.lock().unwrap().remove(&id);
            return Err(e);
        }
        Ok(())
    }

    /// Sends one step of a progress session to its device, for the person to read (ADR 0006). `text` null says the agent is done with it.
    pub fn word(&self, id: &str, owner: &str, text: Option<String>) -> Word {
        let mut held = self.sessions.lock().unwrap();
        let Some(session) = held.get_mut(id) else {
            return Word::Gone;
        };
        if session.owner != owner {
            return Word::Gone;
        }
        if let Some(why) = &session.said.ended {
            return Word::Ended(why.clone());
        }
        session.pending.push_back(Down::Words { id: id.to_owned(), text: text.clone() });
        match text {
            Some(step) => {
                if let Some(carrier) = &session.carrier {
                    carrier.step(&step);
                }
                session.last_step = Some(step);
            }
            // The agent is done with it: remember that, so a step sent after this hears the session ended rather than going nowhere.
            None => {
                session.finish(AGENT_DONE.to_owned());
            }
        }
        drop(held);
        self.stir(); // its link has something to say
        Word::Sent
    }

    /// Waits for the next word of a session: the one after `after`, or why it ended.
    pub async fn followed(&self, id: &str, owner: &str, after: u64, limit: Duration) -> Heard {
        self.wait_on(id, owner, limit, |session| {
            if let Some(why) = &session.said.ended {
                Some(Heard::Ended { why: why.clone(), text: session.said.text.clone() })
            } else if session.said.seq > after {
                Some(Heard::Update(session.said.clone()))
            } else {
                None
            }
        })
        .await
    }

    async fn wait_on(&self, id: &str, owner: &str, limit: Duration, seen: impl Fn(&Session) -> Option<Heard>) -> Heard {
        let mut changed = self.changed.subscribe(); // before looking, so a word said meanwhile is not missed
        let deadline = Instant::now() + limit;
        loop {
            let heard = {
                let held = self.sessions.lock().unwrap();
                match held.get(id).filter(|s| s.owner == owner) {
                    Some(session) => seen(session),
                    None => Some(Heard::Gone),
                }
            };
            if let Some(heard) = heard {
                return heard;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Heard::NoChange;
            }
            if tokio::time::timeout(left, changed.recv()).await.is_err() {
                return Heard::NoChange;
            }
        }
    }

    /// Waits until a device has something for its link to say. The link then calls `take`.
    pub async fn asked(&self, device: &str) {
        let mut changed = self.changed.subscribe(); // before looking, so one made meanwhile is not missed
        loop {
            if self.waiting(device) {
                return;
            }
            let _ = changed.recv().await;
        }
    }

    /// Whether a device's link has something yet to be told: a step, or an ask not yet sent to the link connected now.
    fn waiting(&self, device: &str) -> bool {
        self.sessions.lock().unwrap().values().any(|s| s.device == device && (!s.pending.is_empty() || (s.ask.is_some() && !s.ask_sent)))
    }

    /// A link has connected: offer it the ask again if it stands. It may not be the link the ask was first sent to, and one
    /// that does not last must not have consumed it; the ask stands until the person answers it.
    pub fn reoffer(&self, device: &str) {
        for session in self.sessions.lock().unwrap().values_mut().filter(|s| s.device == device) {
            session.ask_sent = false;
        }
    }

    /// What a device's link should say next, if anything: of its sessions, in the order they were opened, an ask not yet sent to this link,
    /// else a session's next step. Each session's steps go in order. Called by that link, on its own stream.
    pub fn take(&self, device: &str) -> Option<Down> {
        let mut held = self.sessions.lock().unwrap();
        let mut mine: Vec<&mut Session> = held.values_mut().filter(|s| s.device == device).collect();
        mine.sort_by_key(|s| s.opened);
        if let Some(session) = mine.iter_mut().find(|s| s.ask.is_some() && !s.ask_sent) {
            session.ask_sent = true;
            return session.ask.clone();
        }
        mine.into_iter().find_map(|s| s.pending.pop_front())
    }

    /// What a session has said since it began, whether it runs or ended lately.
    pub fn updates(&self, id: &str) -> Option<Updates> {
        self.sessions.lock().unwrap().get(id).map(|s| s.said.clone())
    }

    /// How a session stands now, for an agent that waits on it.
    pub fn state(&self, id: &str) -> (FollowState, Updates) {
        match self.updates(id) {
            Some(said) if said.ended.is_some() => (FollowState::Ended, said),
            Some(said) => (if said.seq == 0 { FollowState::Started } else { FollowState::Changed }, said),
            None => (FollowState::Ended, Updates { ended: Some("there is no such session".to_owned()), ..Default::default() }),
        }
    }

    /// Whether a session is the one on that device, open or ended lately: only its device may say what became of it.
    pub fn holds(&self, device: &str, id: &str) -> bool {
        self.sessions.lock().unwrap().get(id).is_some_and(|s| s.device == device)
    }

    /// The device a session is on, if Tower holds it.
    pub fn holder(&self, id: &str) -> Option<String> {
        self.sessions.lock().unwrap().get(id).map(|s| s.device.clone())
    }

    /// Takes how a device says to reach the person with a session's steps while it sleeps (ADR 0007 decision 2): from now its steps are
    /// posted there too, sealed, the latest one first. Only for a session open on that device; one that has ended has nothing to carry.
    pub fn carry(&self, device: &str, id: &str, carry: &crate::kept::Carry) {
        let mut held = self.sessions.lock().unwrap();
        let Some(session) = held.get_mut(id).filter(|s| s.device == device && s.said.ended.is_none()) else { return };
        let Some(carrier) = crate::carry::Carrier::start(self.http.clone(), id.to_owned(), carry) else {
            tracing::warn!(device, session = id, "a session's key that is not one: its steps are not carried");
            return;
        };
        if let Some(step) = &session.last_step {
            carrier.step(step);
        }
        session.carrier = Some(carrier);
    }

    /// Takes what a device says of a session: its number and word, or why it ended. Whether the word is new is for the caller to see.
    pub fn say(&self, id: &str, state: FollowState, seq: u64, text: Option<String>, media: u32) {
        let mut held = self.sessions.lock().unwrap();
        let Some(session) = held.get_mut(id) else { return };
        match state {
            FollowState::Started => {
                session.said.seq = seq;
                if let Some(text) = text {
                    session.said.text = text;
                }
            }
            FollowState::Changed => {
                session.said.text = text.unwrap_or_default();
                session.said.seq = seq;
                session.said.media = media;
            }
            FollowState::Ended => {
                if session.finish(text.unwrap_or_default()) {
                    session.said.seq = seq;
                }
            }
        }
        // The device has answered the ask — by running it or ending it — so it is not offered to any link again.
        session.ask = None;
        drop(held);
        self.stir(); // an agent waiting for its next word hears of it
    }

    /// Sends a request to a device over its link, waking it first if it sleeps.
    pub async fn request(&self, id: &str, request: Request<Body>) -> Result<Response<Body>, RequestError> {
        let mut control = self.reach(id).await?;
        link::request(&mut control, request).await.map_err(|error| RequestError::Link { device: id.to_owned(), error })
    }

    async fn reach(&self, id: &str) -> Result<Control, RequestError> {
        let mut changed = self.changed.subscribe(); // before looking, so a link made meanwhile is heard of
        let linked = || match self.held.lock().unwrap().get(id) {
            Some(Held { link: Some(link), .. }) => Ok(Some(link.control.clone())),
            Some(_) => Ok(None),
            None => Err(RequestError::NotLinked(id.to_owned())),
        };
        if let Some(control) = linked()? {
            return Ok(control);
        }
        let asleep = |why: String| RequestError::Asleep { device: id.to_owned(), why };
        let links = async {
            loop {
                self.wake(id).await.map_err(|e| asleep(format!("{e:#}")))?;
                let again = tokio::time::sleep(AGAIN);
                tokio::pin!(again);
                loop {
                    if let Some(control) = linked()? {
                        return Ok(control);
                    }
                    tokio::select! {
                        _ = changed.recv() => {} // lagging is as good a reason to look again
                        () = &mut again => break,
                    }
                }
            }
        };
        tokio::time::timeout(WAKE_TIMEOUT, links).await.map_err(|_| asleep("it was called and did not link".into()))?
    }

    /// Calls a sleeping device, unless it was a moment ago.
    async fn wake(&self, id: &str) -> anyhow::Result<()> {
        let url = {
            let mut held = self.held.lock().unwrap();
            let Some(entry) = held.get_mut(id).filter(|h| h.link.is_none()) else { return Ok(()) };
            if entry.called.is_some_and(|at| at.elapsed() < CALLED) {
                return Ok(());
            }
            entry.called = Some(Instant::now());
            entry.wake.clone()
        };
        let Some(url) = url else { return Ok(()) };
        let answer = self.http.post(url).timeout(HTTP).send().await.map_err(reqwest::Error::without_url)?;
        anyhow::ensure!(answer.status().is_success(), "its wake address answered {}", answer.status());
        Ok(())
    }

    fn find(&self, serves: impl Fn(&Declaration) -> bool) -> Option<String> {
        self.held.lock().unwrap().iter().find(|(_, h)| serves(&h.declared)).map(|(id, _)| id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link handle with nothing behind it: these tests send no requests.
    fn control() -> Control {
        tokio_yamux::Session::new_client(tokio::io::duplex(64).0, link::config()).control()
    }

    fn serving(connections: &[&str]) -> Declaration {
        Declaration { connections: connections.iter().map(|c| c.to_string()).collect(), ..Default::default() }
    }

    #[tokio::test]
    async fn routes_by_declaration_and_forgets_on_detach() {
        let devices = Devices::default();
        devices.attach("pi", 1, control(), false, None).unwrap();
        devices.declare("pi", serving(&["broker"]));
        assert_eq!(devices.serving_connection("broker").as_deref(), Some("pi"));
        devices.detach("pi", 2); // an older link's close
        assert!(devices.serving_connection("broker").is_some());
        devices.detach("pi", 1);
        assert!(devices.serving_connection("broker").is_none());
    }

    #[tokio::test]
    async fn a_connection_s_name_is_each_device_s_own_and_an_app_s_the_first_s() {
        let devices = Devices::default();
        devices.attach("pi", 1, control(), false, None).unwrap();
        devices.declare("pi", Declaration { apps: vec!["life".into()], ..serving(&["interface"]) });
        assert!(devices.attach("pi", 2, control(), false, None).is_err(), "an id stays with its link");
        devices.attach("home", 3, control(), false, None).unwrap();
        let kept = devices.declare("home", Declaration { apps: vec!["life".into()], ..serving(&["interface", "broker"]) });
        assert_eq!(kept.connections, ["interface", "broker"], "both have an interface (ADR 0008)");
        assert!(kept.apps.is_empty(), "an app API is reached by its name alone: it stays with the first");
        assert_eq!(devices.serving_connections("interface"), ["home", "pi"]);
        assert!(devices.declares("pi", "interface") && !devices.declares("pi", "broker"));
        assert_eq!(devices.serving_app("life").as_deref(), Some("pi"));
    }

    #[tokio::test]
    async fn an_ask_waits_for_the_device_s_own_link_and_is_said_once() {
        let devices = Devices::default();
        let request = FollowRequest { tool: "chrome__read_page".into(), arguments: None, seconds: 30, agent: None };
        // Nothing linked yet: the ask is held, and its link is told of it as soon as there is one.
        let asked = devices.begin("pi", "alice", request.clone());
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(devices.updates("").is_none());
        devices.attach("pi", 1, control(), false, None).unwrap();
        let id = asked.await.expect("it was asked");
        let frame = devices.take("pi").expect("its link has something to say");
        assert!(matches!(&frame, Down::Follow { id: said, request } if said == &id && request.tool == "chrome__read_page"), "{frame:?}");
        assert!(devices.take("pi").is_none(), "said once");

        // Another owner hears nothing of it.
        assert_eq!(devices.followed(&id, "bob", 0, Duration::from_millis(5)).await, Heard::Gone);

        // Changes come in order, one at a time, until it ends and says why.
        devices.say(&id, FollowState::Changed, 1, Some("the page changed".into()), 0);
        assert_eq!(
            devices.followed(&id, "alice", 0, Duration::from_millis(5)).await,
            Heard::Update(Updates { seq: 1, text: "the page changed".into(), ended: None, media: 0 })
        );
        assert_eq!(devices.followed(&id, "alice", 1, Duration::from_millis(5)).await, Heard::NoChange);
        devices.say(&id, FollowState::Ended, 2, Some("stopped".into()), 0);
        assert_eq!(
            devices.followed(&id, "alice", 1, Duration::from_millis(5)).await,
            Heard::Ended { why: "stopped".into(), text: "the page changed".into() }
        );

        // Another of the same device is beside it, and the asks are told in the order they were made (ADR 0011).
        let other = devices.begin("pi", "alice", request.clone()).await.expect("asked again");
        let third = devices.begin("pi", "alice", request).await.expect("and again");
        assert!(devices.updates(&id).is_some_and(|said| said.ended.is_some()), "the ended one is still heard of");
        let order: Vec<String> = std::iter::from_fn(|| devices.take("pi"))
            .map(|frame| match frame {
                Down::Follow { id, .. } => id,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(order, [other.clone(), third.clone()]);
        assert_eq!(devices.updates(&other).and_then(|said| said.ended), None, "neither ends the other");

        // Ended a while ago, a session is let go of; one running is not.
        devices.prune(Duration::ZERO);
        assert!(devices.updates(&id).is_none());
        assert!(devices.updates(&other).is_some());
    }

    #[tokio::test]
    async fn an_ask_survives_a_link_that_does_not_answer_it() {
        let devices = Devices::default();
        let request = FollowRequest { tool: "location__current_location".into(), arguments: None, seconds: 120, agent: None };

        // A link that does not last — a phone's waking extension — is connected, as the ask that woke it would find.
        devices.attach("pi", 1, control(), false, None).unwrap();
        let id = devices.begin("pi", "alice", request).await.expect("it was asked");
        // That link is offered the ask and takes it, then drops without answering.
        assert!(matches!(devices.take("pi"), Some(Down::Follow { id: said, .. }) if said == id), "the first link is offered it");
        devices.detach("pi", 1);

        // The app's link connects. The ask stands until the person answers it, so it is offered again: this is the fix that
        // lets a locked phone's ask reach the app the extension could not answer for.
        devices.attach("pi", 2, control(), false, None).unwrap();
        devices.reoffer("pi");
        assert!(matches!(devices.take("pi"), Some(Down::Follow { id: said, .. }) if said == id), "offered again to the next link");

        // Answered, it is offered to no link again.
        devices.say(&id, FollowState::Started, 0, None, 0);
        devices.detach("pi", 2);
        devices.attach("pi", 3, control(), false, None).unwrap();
        devices.reoffer("pi");
        assert!(devices.take("pi").is_none(), "answered, so nothing more to say");
    }

    #[tokio::test]
    async fn a_sessions_first_end_is_the_one_kept() {
        let devices = Devices::default();
        devices.attach("pi", 1, control(), false, None).unwrap();
        let id = devices.begin_progress("pi", "alice", 30, None).await.unwrap();
        devices.say(&id, FollowState::Ended, 0, Some("stopped".into()), 0);
        // A device says its end again on each link, and the time may end it too: neither changes how it ended.
        devices.say(&id, FollowState::Ended, 0, Some("stopped".into()), 0);
        devices.say(&id, FollowState::Ended, 0, Some("something else".into()), 0);
        devices.end(&id, crate::kept::RAN_OUT);
        assert_eq!(
            devices.followed(&id, "alice", 0, Duration::from_millis(5)).await,
            Heard::Ended { why: "stopped".into(), text: String::new() }
        );
    }

    #[tokio::test]
    async fn progress_steps_go_to_their_device_in_order_and_stop_when_it_ends() {
        let devices = Devices::default();
        devices.attach("pi", 1, control(), false, None).unwrap();
        let id = devices.begin_progress("pi", "alice", 300, Some("claude".into())).await.expect("it was asked");

        // The first thing its link hears is the ask.
        let frame = devices.take("pi").expect("its link has something to say");
        assert!(
            matches!(&frame, Down::Progress { id: asked, seconds, agent } if asked == &id && *seconds == 300 && agent.as_deref() == Some("claude")),
            "{frame:?}"
        );

        // Steps are queued in order until the link takes them.
        assert_eq!(devices.word(&id, "alice", Some("the first step".into())), Word::Sent);
        assert_eq!(devices.word(&id, "alice", None), Word::Sent);
        let (first, second) = (devices.take("pi").expect("the first"), devices.take("pi").expect("the second"));
        assert!(matches!(&first, Down::Words { id: said, text } if said == &id && text.as_deref() == Some("the first step")), "{first:?}");
        assert!(matches!(&second, Down::Words { id: said, text } if said == &id && text.is_none()), "{second:?}");
        assert!(devices.take("pi").is_none());

        // Another's step is not sent, and neither is one after the session ended. The agent ended it first, so that is how it ended,
        // whatever the device says after.
        assert_eq!(devices.word(&id, "bob", Some("not yours".into())), Word::Gone);
        devices.say(&id, FollowState::Ended, 0, Some("stopped".into()), 0);
        assert_eq!(devices.word(&id, "alice", Some("one too many".into())), Word::Ended(AGENT_DONE.into()));
        assert!(devices.take("pi").is_none(), "nothing more is queued");
    }
}
