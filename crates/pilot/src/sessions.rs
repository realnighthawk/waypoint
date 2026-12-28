//! A session a device follows for someone (ADR 0006): one at a time, for a bounded time, ended by the person's Stop. The device reads what it
//! follows on every change of it and says when it changed; Tower holds what it last said, so an agent waits for the next word instead of asking
//! again and again.

use std::{
    future::Future,
    sync::Arc,
    time::{Duration, SystemTime},
};

use axum::{Json, extract::State, http::StatusCode};
use common::{
    contract::ToolName,
    link::{FollowRequest, FollowState, Following, Up},
};
use rmcp::model::ContentBlock;
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, mpsc};

/// Says a word of a session to Tower, on the link's own control stream.
pub type Say = mpsc::UnboundedSender<Up>;

/// What a session's reading gives back.
type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

use crate::{
    api::{ApiResult, AppState},
    person, tools,
};

/// How long a session may run at most, whatever was asked.
pub const MAX_SECONDS: u32 = 3600;
/// The least it may run for.
pub const MIN_SECONDS: u32 = 5;
/// What one update says at most.
const TEXT_LIMIT: usize = 4000;
/// How long a session's last words are kept after it ends, for a reader that arrives as it does.
const KEPT: Duration = Duration::from_secs(60);
/// How often what is followed is read again.
const POLL: Duration = Duration::from_millis(500);
/// How long the person has to answer an ask before it ends without them (ADR 0006).
const ASK_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("{0} is not available")]
    Unavailable(String),
}

/// A session running now, for the app to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub id: String,
    pub tool: String,
    /// What it was asked for, in words for the log. Never what was typed.
    pub detail: Option<String>,
    pub seconds: u32,
}

/// What an agent asked to do on a device (ADR 0006): follow something as it changes, or report progress on something it is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskMode {
    Follow,
    Progress,
}

/// An ask waiting for the person to accept it, for the app to show (ADR 0006 decision 2).
#[derive(Debug, Clone, PartialEq)]
pub struct Asking {
    pub id: String,
    pub mode: AskMode,
    /// For `Follow`: `<connection>__<tool>`. Empty for `Progress`.
    pub tool: String,
    /// What it was asked for, in words. Never what was typed.
    pub detail: Option<String>,
    pub seconds: u32,
    /// Which agent asked, so the person sees who asks. None when it is unknown.
    pub agent: Option<String>,
}

/// What a session has said since it began.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Updates {
    /// Its number, from 1; `0` is the session itself beginning or ending.
    pub seq: u64,
    /// The last word, in words for the agent to read.
    pub text: String,
    /// Whether it has ended, and why.
    pub ended: Option<String>,
    /// The last change's images and recordings, kept here until Tower fetches them for the agent (ADR 0012 decision 7).
    pub media: Vec<ContentBlock>,
}

/// One device's sessions: those running and showing, the asks waiting for the person, and what each has said. Any number at once, each its
/// own; none ends another (ADR 0011).
pub struct Sessions {
    /// The follows running now, in the order they began.
    running: Mutex<Vec<Arc<Running>>>,
    /// The progress sessions showing now, in the order they began (ADR 0006).
    progress: Mutex<Vec<Progressing>>,
    /// The asks waiting for the person, in the order they came: each is answered, or not, within its own time.
    pending: Mutex<std::collections::VecDeque<Pending>>,
    /// Every session's words by its id.
    said: Mutex<std::collections::HashMap<String, Updates>>,
    /// Fires whenever a session or ask began, changed or ended.
    changed: broadcast::Sender<()>,
    /// The sessions that ended lately, as they were said to have: said again on each link that connects (`endings`), as a link that drops
    /// may have lost the first saying. Kept as long as the session could still have run; after that Tower ends it by its time itself.
    ended: std::sync::Mutex<std::collections::HashMap<String, (Up, tokio::time::Instant)>>,
    /// How to reach the person with each session's steps while this device sleeps, as this device said it (`carry`): said again on each
    /// link, as an end is, until its session ends here or could no longer be running.
    carried: std::sync::Mutex<std::collections::HashMap<String, (Up, tokio::time::Instant)>>,
    /// Where this device says what its sessions say to Tower, for as long as it runs; its link takes `saying` once and sends what comes.
    say: Say,
    saying: Arc<Mutex<mpsc::UnboundedReceiver<Up>>>,
}

struct Running {
    id: String,
    tool: String,
    detail: Option<String>,
    seconds: u32,
    /// Which agent asked for it.
    agent: Option<String>,
    /// When it ends by itself.
    ends_at: SystemTime,
    /// Ends it; the person's Stop ends it too.
    stop: mpsc::Sender<()>,
}

/// A progress session showing on the device now: the agent's steps arrive and are read here (ADR 0006).
struct Progressing {
    id: String,
    seconds: u32,
    /// Which agent asked for it.
    agent: Option<String>,
    /// When it ends by itself.
    ends_at: SystemTime,
    /// The latest step shown, for the app to read. None until the first arrives.
    text: Option<String>,
    /// Routes the agent's steps to the session's task.
    words: mpsc::UnboundedSender<Option<String>>,
    /// Ends it; the person's Stop ends it too.
    stop: mpsc::Sender<()>,
}

/// A progress session showing now, for the app to read (ADR 0006).
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub id: String,
    /// The latest step shown. None until the first arrives.
    pub text: Option<String>,
    /// How long it may run at most.
    pub seconds: u32,
}

/// What the person is shown of one session, or of an ask for one (ADR 0013): everything its sign says, the same on every device.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Sign {
    pub id: String,
    pub mode: AskMode,
    /// For a follow, what it follows: its connection and tool. Empty for progress.
    pub connection: String,
    pub tool: String,
    /// Which agent asked, by the id Tower verified; and its name for the person.
    pub agent: Option<String>,
    pub agent_name: String,
    /// What it is, in a sentence: "claude wants to follow location: where", "claude is reporting progress".
    pub headline: String,
    /// How long it may run at most.
    pub seconds: u32,
    /// When it ends by itself, in seconds since 1970; none while it waits for the person.
    pub ends_at: Option<u64>,
    /// For progress, the agent's latest step; none until the first.
    pub step: Option<String>,
}

/// Every ask waiting for the person and every session running, in the order they came (ADR 0011, 0013).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Signs {
    /// Counts up with each change said, so whatever hears them out of order keeps the latest.
    pub seq: u64,
    pub asks: Vec<Sign>,
    pub running: Vec<Sign>,
}

#[cfg(test)]
impl Signs {
    fn numbered(self, seq: u64) -> Self {
        Self { seq, ..self }
    }
}

impl Sign {
    fn new(id: &str, mode: AskMode, tool: &str, detail: Option<&str>, agent: Option<&str>, asking: bool, seconds: u32) -> Self {
        let (connection, name) = tool.split_once("__").unwrap_or_default();
        let by = person::by(agent);
        let what = person::tool_words(tool, detail);
        let headline = match (mode, asking) {
            (AskMode::Follow, true) => format!("{by} wants to follow {what}"),
            (AskMode::Follow, false) => format!("{by} is following {what}"),
            (AskMode::Progress, true) => format!("{by} wants to report progress"),
            (AskMode::Progress, false) => format!("{by} is reporting progress"),
        };
        Self {
            id: id.to_owned(),
            mode,
            connection: connection.to_owned(),
            tool: name.to_owned(),
            agent: agent.map(str::to_owned),
            agent_name: by,
            headline,
            seconds,
            ends_at: None,
            step: None,
        }
    }

    fn ending(mut self, at: SystemTime) -> Self {
        self.ends_at = at.duration_since(SystemTime::UNIX_EPOCH).ok().map(|since| since.as_secs());
        self
    }
}

/// An ask held while the person decides whether to accept it (ADR 0006 decision 2).
struct Pending {
    id: String,
    mode: AskMode,
    /// For `Follow`: `<connection>__<tool>`. Empty for `Progress`.
    tool: String,
    detail: Option<String>,
    seconds: u32,
    /// Which agent asked, so the person sees who asks.
    agent: Option<String>,
    /// Carries the decision: `true` accepts and the session runs, `false` declines.
    decide: mpsc::Sender<bool>,
    /// Accepted, and held until its session is listed as running, so there is never a moment it is neither.
    accepted: bool,
}

impl Default for Sessions {
    fn default() -> Self {
        let (changed, _) = broadcast::channel(16);
        let (say, saying) = mpsc::unbounded_channel();
        Self {
            running: Mutex::default(),
            progress: Mutex::default(),
            pending: Mutex::default(),
            said: Mutex::new(std::collections::HashMap::new()),
            changed,
            ended: std::sync::Mutex::default(),
            carried: std::sync::Mutex::default(),
            say,
            saying: Arc::new(Mutex::new(saying)),
        }
    }
}

impl Sessions {
    /// Hears every session that begins, changes or ends.
    pub fn subscribe(&self) -> broadcast::Receiver<()> {
        self.changed.subscribe()
    }

    /// What it is following now, in the order they began.
    pub async fn running(&self) -> Vec<Session> {
        let running = self.running.lock().await;
        running
            .iter()
            .map(|now| Session { id: now.id.clone(), tool: now.tool.clone(), detail: now.detail.clone(), seconds: now.seconds })
            .collect()
    }

    /// The asks waiting for the person, in the order they came.
    pub async fn asking(&self) -> Vec<Asking> {
        let pending = self.pending.lock().await;
        pending
            .iter()
            .map(|ask| Asking {
                id: ask.id.clone(),
                mode: ask.mode,
                tool: ask.tool.clone(),
                detail: ask.detail.clone(),
                seconds: ask.seconds,
                agent: ask.agent.clone(),
            })
            .collect()
    }

    /// The progress sessions showing now: each one's id and latest step (ADR 0006).
    pub async fn progressing(&self) -> Vec<Progress> {
        let progress = self.progress.lock().await;
        progress.iter().map(|now| Progress { id: now.id.clone(), text: now.text.clone(), seconds: now.seconds }).collect()
    }

    /// What a session has said since it began, whether it runs or ended lately.
    pub async fn updates(&self, id: &str) -> Option<Updates> {
        self.said.lock().await.get(id).cloned()
    }

    /// How a session stands now, for Tower to tell an agent that waits on it.
    pub async fn state(&self, id: &str) -> (FollowState, Updates) {
        match self.updates(id).await {
            Some(said) if said.ended.is_some() => (FollowState::Ended, said),
            Some(said) => (if said.seq == 0 { FollowState::Started } else { FollowState::Changed }, said),
            None => (FollowState::Ended, Updates { ended: Some("there is no such session".to_owned()), ..Default::default() }),
        }
    }

    /// Every ask and session, as the person is shown them.
    pub async fn signs(&self) -> Signs {
        let asks = {
            let pending = self.pending.lock().await;
            let asks = pending.iter();
            asks.map(|ask| Sign::new(&ask.id, ask.mode, &ask.tool, ask.detail.as_deref(), ask.agent.as_deref(), true, ask.seconds))
                .collect()
        };
        let mut running: Vec<Sign> = self
            .running
            .lock()
            .await
            .iter()
            .map(|now| {
                Sign::new(&now.id, AskMode::Follow, &now.tool, now.detail.as_deref(), now.agent.as_deref(), false, now.seconds)
                    .ending(now.ends_at)
            })
            .collect();
        running.extend(self.progress.lock().await.iter().map(|now| Sign {
            step: now.text.clone(),
            ..Sign::new(&now.id, AskMode::Progress, "", None, now.agent.as_deref(), false, now.seconds).ending(now.ends_at)
        }));
        Signs { seq: 0, asks, running }
    }

    /// What it is following, for the Hub to show.
    pub async fn following(&self) -> Vec<Following> {
        self.running().await.into_iter().map(|now| Following { id: now.id, tool: now.tool, seconds: now.seconds }).collect()
    }

    /// Ends everything followed or shown here, and declines every ask waiting for the person: the app's Stop for all.
    pub async fn stop(self: &Arc<Self>) {
        for now in self.running.lock().await.drain(..) {
            let _ = now.stop.try_send(());
        }
        for prog in self.progress.lock().await.drain(..) {
            let _ = prog.stop.try_send(());
        }
        let asks: Vec<Pending> = self.pending.lock().await.drain(..).collect();
        for ask in asks {
            let _ = ask.decide.try_send(false);
        }
        self.changed.send(()).ok();
    }

    /// Where this device's sessions say what they say to Tower.
    pub fn say(&self) -> Say {
        self.say.clone()
    }

    /// What they say, for the link to send. Shared by every link task of this device, locked only to take the next: should two ever run
    /// at once, each word still goes out once, on one of them.
    pub fn saying(&self) -> Arc<Mutex<mpsc::UnboundedReceiver<Up>>> {
        self.saying.clone()
    }

    /// The person stops a session by its id, from whichever of this device's processes they used (ADR 0007 decision 3): this one may never
    /// have run it, having started after it began, as an app does that iOS stopped. If it runs here it stops as Stop stops it; if not,
    /// Tower is told it was stopped, now or when this device next links.
    pub async fn stop_one(self: &Arc<Self>, id: &str) {
        // Here: that one alone ends, as its own Stop ends it.
        if let Some(now) = self.running.lock().await.iter().find(|now| now.id == id) {
            let _ = now.stop.try_send(());
            self.changed.send(()).ok();
            return;
        }
        if let Some(prog) = self.progress.lock().await.iter().find(|now| now.id == id) {
            let _ = prog.stop.try_send(());
            self.changed.send(()).ok();
            return;
        }
        let asked = {
            let mut pending = self.pending.lock().await;
            pending.iter().position(|ask| ask.id == id).and_then(|at| pending.remove(at))
        };
        if let Some(ask) = asked {
            let _ = ask.decide.try_send(false);
            self.changed.send(()).ok();
            return;
        }
        self.say_end(&self.say, id.to_owned(), 0, "stopped".to_owned(), KEPT);
        self.changed.send(()).ok();
    }

    /// Says that a session ended and why, and keeps it to say again on each link that connects, for `keep` (ADR 0007 decision 3).
    pub fn say_end(&self, say: &Say, id: String, seq: u64, why: String, keep: Duration) {
        let end = Up::Follow { id: id.clone(), state: FollowState::Ended, seq, text: Some(why), media: 0 };
        let mut ended = self.ended.lock().unwrap();
        let now = tokio::time::Instant::now();
        ended.retain(|_, (_, until)| *until > now);
        ended.insert(id.clone(), (end.clone(), now + keep.max(KEPT)));
        drop(ended);
        self.carried.lock().unwrap().remove(&id);
        let _ = say.send(end);
    }

    /// Says how to reach the person with a session's steps while this device sleeps (ADR 0007 decision 2): an address from whoever fronts
    /// Tower, and a key this device made. The process saying it may not be the one running the session (iOS gives a Live Activity's new
    /// address to whichever runs), so it is said whether or not the session runs here; Tower takes it only for one open on this device.
    pub fn carry(&self, id: String, address: String, key: String) {
        let up = Up::Carry { id: id.clone(), address, key };
        if !self.ended.lock().unwrap().contains_key(&id) {
            let now = tokio::time::Instant::now();
            let mut carried = self.carried.lock().unwrap();
            carried.retain(|_, (_, until)| *until > now);
            carried.insert(id, (up.clone(), now + Duration::from_secs(MAX_SECONDS.into())));
        }
        let _ = self.say.send(up);
    }

    /// What to say again on a link that has just connected: how each session that ended lately ended, and how to carry each that has not.
    /// Tower takes a session's end once and its carrying as the latest said, so saying either again changes nothing there, and makes sure
    /// one a dropped link lost is heard.
    pub fn again(&self) -> Vec<Up> {
        let now = tokio::time::Instant::now();
        let mut said = Vec::new();
        for kept in [&self.ended, &self.carried] {
            let mut kept = kept.lock().unwrap();
            kept.retain(|_, (_, until)| *until > now);
            said.extend(kept.values().map(|(up, _)| up.clone()));
        }
        said
    }

    /// Holds an ask for the person, unless it is one this device has already: Tower offers an ask to each link that connects until it hears
    /// the answer, and a session outlives its link (ADR 0007), so the same ask may come again while it waits for the person or after it was
    /// accepted. That is not a new ask, and must not replace the one held, nor ask again for one running. False: it was already here.
    async fn hold(&self, ask: Pending) -> bool {
        {
            let already = self.running.lock().await.iter().any(|now| now.id == ask.id)
                || self.progress.lock().await.iter().any(|now| now.id == ask.id);
            let mut pending = self.pending.lock().await;
            if already || pending.iter().any(|held| held.id == ask.id) {
                return false;
            }
            // After those already waiting: an ask takes no other's place (ADR 0011).
            pending.push_back(ask);
        }
        self.changed.send(()).ok();
        true
    }

    /// The person accepts an ask, so its session runs: the one with this id, or with none the first waiting.
    pub async fn accept(self: &Arc<Self>, id: Option<&str>) {
        let mut pending = self.pending.lock().await;
        let asked = pending.iter_mut().filter(|ask| !ask.accepted).find(|ask| id.is_none_or(|id| ask.id == id));
        if let Some(ask) = asked {
            ask.accepted = true;
            let _ = ask.decide.try_send(true);
        }
    }

    /// Lets go of an ask once it was answered or its time ran out.
    async fn unhold(&self, id: &str) {
        self.pending.lock().await.retain(|held| held.id != id);
    }

    /// Runs `work` as a session of at most `seconds`, saying its first word, every change after it, and why it ended. Beside any other.
    pub async fn run(
        self: Arc<Self>,
        state: AppState,
        id: String,
        request: FollowRequest,
        say: Say,
        work: impl Fn() -> BoxFuture<'static, Result<Vec<ContentBlock>, String>> + Send + Sync,
    ) -> Result<(), SessionError> {
        let seconds = request.seconds.clamp(MIN_SECONDS, MAX_SECONDS);
        let name = ToolName::parse(&request.tool).map_err(|e| SessionError::Unavailable(e.to_string()))?;
        let arguments = request.arguments.as_ref().and_then(Value::as_object).cloned();
        let detail = state.links.about(&name.connection, &name.tool, arguments.as_ref());
        let (stop, mut stopped) = mpsc::channel(1);
        let ends_at = SystemTime::now() + Duration::from_secs(seconds.into());
        let now = Arc::new(Running { id, tool: name.to_string(), detail, seconds, agent: request.agent.clone(), ends_at, stop });
        self.running.lock().await.push(now.clone());
        self.unhold(&now.id).await;
        self.said.lock().await.insert(now.id.clone(), Updates::default());
        let _ = say.send(Up::Follow { id: now.id.clone(), state: FollowState::Started, seq: 0, text: None, media: 0 });
        self.changed.send(()).ok();

        // One deadline for the whole session: changing words do not start the time over.
        let deadline = tokio::time::sleep(Duration::from_secs(seconds.into()));
        tokio::pin!(deadline);
        let words = async {
            let mut said = 0u64;
            let mut last: Vec<ContentBlock> = Vec::new();
            loop {
                // Biased: the stop signal is checked first. An answer that comes at once is ready as soon as it is polled, and an
                // unbiased select could keep picking it over a stop already waiting, so Stop would seem ignored for a while.
                tokio::select! {
                    biased;
                    heard = stopped.recv() => match heard {
                        Some(()) => return "stopped".to_owned(),
                        // The sender went with the session ending: nothing more to say.
                        None => return String::new(),
                    },
                    () = &mut deadline => return format!("it ran for {seconds} seconds"),
                    word = (work)() => match word {
                        Ok(content) if words(&content).chars().count() > TEXT_LIMIT => {
                            return format!("what it had to say was longer than {TEXT_LIMIT} characters");
                        }
                        // Said only when there is something new: the first word, and each change after it. Its words go on the control
                        // stream; its images and recordings wait here for Tower to fetch (ADR 0012 decision 7).
                        Ok(content) if said == 0 || content != last => {
                            let (text, media) = (words(&content), content.iter().filter(|c| c.as_text().is_none()).cloned().collect::<Vec<_>>());
                            let count = u32::try_from(media.len()).unwrap_or(u32::MAX);
                            (last, said) = (content, said + 1);
                            self.said.lock().await.insert(now.id.clone(), Updates { seq: said, text: text.clone(), ended: None, media });
                            let _ = say.send(Up::Follow {
                                id: now.id.clone(),
                                state: FollowState::Changed,
                                seq: said,
                                text: Some(text),
                                media: count,
                            });
                            self.changed.send(()).ok();
                        }
                        // Nothing new: wait before reading again, or an answer that comes at once would be read over and over.
                        Ok(_) => tokio::time::sleep(POLL).await,
                        Err(why) => return why,
                    },
                }
            }
        };
        let why = state.activity.until_stopped(words).await.unwrap_or_else(|| "this device was stopped".to_owned());
        let seq = {
            let mut held = self.said.lock().await;
            match held.get_mut(&now.id) {
                Some(said) => {
                    said.seq += 1;
                    said.text = why.clone();
                    said.ended = Some(why.clone());
                    said.seq
                }
                None => 0,
            }
        };
        self.changed.send(()).ok();
        self.say_end(&say, now.id.clone(), seq, why, Duration::from_secs(seconds.into()));
        self.running.lock().await.retain(|other| other.id != now.id);
        // Its words are kept a little, for a reader that arrives as it ends.
        let (kept, id) = (self.clone(), now.id.clone());
        tokio::spawn(async move {
            tokio::time::sleep(KEPT).await;
            kept.said.lock().await.remove(&id);
        });
        Ok(())
    }
}

/// Holds one ask Tower sent while the person decides whether to accept it (ADR 0006 decision 2): the session does not start until they do.
/// Accepting runs it; declining, or no answer within `ASK_TIMEOUT`, ends it with a reason. Asks wait their turn; none replaces another.
pub async fn ask(state: AppState, id: String, mut request: FollowRequest, say: Say) {
    // Named as this device names it for Tower (ADR 0008), or as before: from here on it is `<connection>__<tool>`, as everything on this
    // device reads it, the apps included.
    let found = crate::tools::Names::read(&state.db).await.ok().and_then(|names| names.find(&request.tool).ok());
    let Some(tool) = found else {
        state.sessions.say_end(&say, id, 0, "that is not a tool of this device".to_owned(), KEPT);
        return;
    };
    request.tool = tool.to_string();
    let sessions = state.sessions.clone();
    let detail = state.links.about(&tool.connection, &tool.tool, request.arguments.as_ref().and_then(Value::as_object));
    let (decide, mut waiting) = mpsc::channel(1);
    let ask = Pending {
        id: id.clone(),
        mode: AskMode::Follow,
        tool: tool.to_string(),
        detail,
        seconds: request.seconds,
        agent: request.agent.clone(),
        decide,
        accepted: false,
    };
    if !sessions.hold(ask).await {
        return;
    }

    // Wait for the person's answer, up to ASK_TIMEOUT. A dropped sender means it was taken back, as by the app's Stop.
    let decision = tokio::time::timeout(ASK_TIMEOUT, waiting.recv()).await.unwrap_or(None);
    // Accepted, it is let go of once its session runs (`Sessions::run`, `show`); otherwise now.
    if decision != Some(true) {
        sessions.unhold(&id).await;
        sessions.changed.send(()).ok();
    }

    match decision {
        Some(true) => {
            run(state, id.clone(), request, say).await;
            // Should it not have run at all.
            sessions.unhold(&id).await;
            sessions.changed.send(()).ok();
        }
        Some(false) => {
            sessions.say_end(&say, id, 0, "the person said no".to_owned(), KEPT);
        }
        None => {
            sessions.say_end(&say, id, 0, "the person did not answer".to_owned(), KEPT);
        }
    }
}

/// Holds one progress ask Tower sent while the person decides (ADR 0006 decision 2): the agent's steps are shown once they accept.
/// Accepting shows them until the agent is done, the person stops it, or the time runs out; declining, or no answer within `ASK_TIMEOUT`, ends
/// it with a reason. Asks wait their turn; none replaces another.
pub async fn progress(state: AppState, id: String, seconds: u32, agent: Option<String>, say: Say) {
    let seconds = seconds.clamp(MIN_SECONDS, MAX_SECONDS);
    let sessions = state.sessions.clone();
    let (decide, mut waiting) = mpsc::channel(1);
    let ask = Pending {
        id: id.clone(),
        mode: AskMode::Progress,
        tool: String::new(),
        detail: None,
        seconds,
        agent: agent.clone(),
        decide,
        accepted: false,
    };
    if !sessions.hold(ask).await {
        return;
    }

    // Wait for the person's answer, up to ASK_TIMEOUT. A dropped sender means it was taken back, as by the app's Stop.
    let decision = tokio::time::timeout(ASK_TIMEOUT, waiting.recv()).await.unwrap_or(None);
    // Accepted, it is let go of once its session runs (`Sessions::run`, `show`); otherwise now.
    if decision != Some(true) {
        sessions.unhold(&id).await;
        sessions.changed.send(()).ok();
    }

    match decision {
        Some(true) => show(sessions, id, seconds, agent, say).await,
        Some(false) => {
            sessions.say_end(&say, id, 0, "the person said no".to_owned(), KEPT);
        }
        None => {
            sessions.say_end(&say, id, 0, "the person did not answer".to_owned(), KEPT);
        }
    }
}

/// Shows one accepted progress session (ADR 0006): the agent's steps as they arrive, until it is done, stopped, or out of time. Steps that
/// arrive before this is shown are not kept; the person accepted to see the agent go on, not to read what passed before them.
async fn show(sessions: Arc<Sessions>, id: String, seconds: u32, agent: Option<String>, say: Say) {
    let (stop, mut stopped) = mpsc::channel(1);
    let (words, mut steps) = mpsc::unbounded_channel();
    // Beside whatever else runs or shows (ADR 0011).
    let ends_at = SystemTime::now() + Duration::from_secs(seconds.into());
    sessions.progress.lock().await.push(Progressing { id: id.clone(), seconds, agent, ends_at, text: None, words, stop });
    sessions.unhold(&id).await;
    sessions.changed.send(()).ok();
    // Tower holds the ask until it hears the answer, and offers it again to each link that connects; a follow's first word is
    // that answer, and this is progress's.
    let _ = say.send(Up::Follow { id: id.clone(), state: FollowState::Started, seq: 0, text: None, media: 0 });

    // One deadline for the whole session; the steps do not start the time over.
    let deadline = tokio::time::sleep(Duration::from_secs(u64::from(seconds)));
    tokio::pin!(deadline);
    let mut why = None;
    loop {
        // Biased: a Stop and the steps are looked for before the deadline, so neither is missed for the timer.
        tokio::select! {
            biased;
            heard = stopped.recv() => {
                // `None`: this was dropped for another, and Tower knows; `Some`: the person's Stop, and the agent hears it.
                why = Some(match heard { Some(()) => "stopped".to_owned(), None => String::new() });
                break;
            }
            step = steps.recv() => match step {
                // The agent is done with it: nothing more to show, and Tower already knows.
                Some(None) | None => break,
                // The latest step is what the person reads.
                Some(Some(text)) => {
                    if let Some(now) = sessions.progress.lock().await.iter_mut().find(|now| now.id == id) {
                        now.text = Some(text);
                    }
                    sessions.changed.send(()).ok();
                }
            },
            () = &mut deadline => {
                why = Some(format!("it ran for {seconds} seconds"));
                break;
            }
        }
    }
    sessions.progress.lock().await.retain(|now| now.id != id);
    sessions.changed.send(()).ok();
    if let Some(why) = why.filter(|why| !why.is_empty()) {
        sessions.say_end(&say, id, 0, why, Duration::from_secs(seconds.into()));
    }
}

/// Shows the person the latest step of a progress session, as the agent sends it (ADR 0006). `text` null says the agent is done with it.
/// Steps for a session not showing now are dropped: the person has not accepted it, or it has ended.
pub async fn word(state: &AppState, id: &str, text: Option<String>) {
    if let Some(now) = state.sessions.progress.lock().await.iter().find(|now| now.id == id) {
        let _ = now.words.send(text);
    }
}

/// Runs one session Tower asked of this device (ADR 0006): it says what it follows on every change of it, and why it ended.
pub async fn run(state: AppState, id: String, request: FollowRequest, say: Say) {
    let Ok(tool) = ToolName::parse(&request.tool) else {
        state.sessions.say_end(&say, id, 0, "that is not a tool of this device".to_owned(), KEPT);
        return;
    };
    let arguments = request.arguments.as_ref().and_then(Value::as_object).cloned();
    let links = state.links.clone();
    let db = state.db.clone();
    let running = state.sessions.clone();
    // A source that knows its own changes says them; any other is read again and again (ADR 0006).
    let watched = links.watch(&tool.connection, &tool.tool, arguments.as_ref()).map(|w| Arc::new(Mutex::new(w)));
    // Read what is followed again on every change of it, and say it when it changed.
    // For the agent that asked for it, as a call of its own would be.
    let agent = request.agent.clone();
    let read = move || -> BoxFuture<'static, Result<Vec<ContentBlock>, String>> {
        let (links, db, tool, arguments, watched) = (links.clone(), db.clone(), tool.clone(), arguments.clone(), watched.clone());
        let agent = agent.clone();
        Box::pin(async move {
            // Whether it is switched on is asked of the device each time: a switch changes what may be followed.
            let on = tools::enabled(&db, &tool.connection, &tool.tool).await.map_err(|e| e.to_string())?;
            if !on.unwrap_or(false) {
                return Err(format!("{tool} is not available"));
            }
            if let Some(watched) = watched {
                return watched.lock().await.recv().await.unwrap_or_else(|| Err(format!("{tool} stopped saying what changed")));
            }
            // What it gives, as it gives it; the session says it only if it changed, and reads it again a moment later if not.
            links
                .call(&tool.connection, &tool.tool, arguments.clone(), None, agent.as_deref())
                .await
                .map(|answer| answer.content)
                .map_err(|e| e.to_string())
        })
    };
    let _ = running.run(state.clone(), id, request, say, read).await;
}

/// A change's words: its text, a block a line.
fn words(content: &[ContentBlock]) -> String {
    content.iter().filter_map(|c| c.as_text()).map(|t| t.text.as_str()).collect::<Vec<_>>().join("\n")
}

/// `GET /api/sessions/{id}/media/{seq}`: a change's images and recordings, for Tower to give the agent with its words (ADR 0012 decision 7).
/// Only the latest change's are kept: one a newer change took the place of is gone.
pub async fn media(
    State(state): State<AppState>,
    axum::extract::Path((id, seq)): axum::extract::Path<(String, u64)>,
) -> ApiResult<Json<Value>> {
    let said = state.sessions.said.lock().await.get(&id).cloned();
    match said {
        Some(said) if said.seq == seq => Ok(Json(json!({ "content": said.media }))),
        Some(_) => Err(crate::api::ApiError::NotFound(format!("change {seq} of {id} was followed by a newer one"))),
        None => Err(crate::api::ApiError::NotFound(format!("no session {id}"))),
    }
}

/// `GET /api/sessions`: what this device is following or showing now and what it has said of it, and any ask waiting for the person. For the app
/// to show.
pub async fn list(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let running: Vec<Value> = state
        .sessions
        .running()
        .await
        .into_iter()
        .map(|now| json!({ "id": now.id, "tool": now.tool, "detail": now.detail, "seconds": now.seconds }))
        .collect();
    let asking: Vec<Value> = state.sessions.asking().await.into_iter().map(|ask| {
        json!({ "id": ask.id, "mode": ask.mode, "tool": ask.tool, "detail": ask.detail, "seconds": ask.seconds, "agent": ask.agent })
    }).collect();
    let progress: Vec<Value> = state
        .sessions
        .progressing()
        .await
        .into_iter()
        .map(|now| json!({ "id": now.id, "text": now.text, "seconds": now.seconds }))
        .collect();
    // Every ask and session as the person is shown them (ADR 0013); and the first of each, as an app from before reads them.
    let signs = state.sessions.signs().await;
    Ok(Json(json!({ "session": running.first(), "ask": asking.first(), "progress": progress.first(), "signs": signs })))
}

/// `POST /api/sessions/accept`, optionally `{"id": …}`: the person accepts an ask, so its session runs; with no id, the first waiting.
pub async fn accept(State(state): State<AppState>, body: axum::body::Bytes) -> ApiResult<StatusCode> {
    let which: Option<Which> = if body.is_empty() {
        None
    } else {
        Some(serde_json::from_slice(&body).map_err(|e| crate::api::ApiError::BadRequest(format!("which ask to accept: {e}")))?)
    };
    state.sessions.accept(which.and_then(|w| w.id).as_deref()).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/sessions/stop`, optionally `{"id": …}`: the person ends what is being followed or shown, or declines the ask waiting for
/// them; with an id, that session, whether or not this process runs it.
pub async fn stop(State(state): State<AppState>, body: axum::body::Bytes) -> ApiResult<StatusCode> {
    // No body, as the apps' own Stop sends: whatever runs or waits here. A body names the session.
    let which: Option<Which> = if body.is_empty() {
        None
    } else {
        Some(serde_json::from_slice(&body).map_err(|e| crate::api::ApiError::BadRequest(format!("which session to stop: {e}")))?)
    };
    match which.and_then(|w| w.id) {
        Some(id) => state.sessions.stop_one(&id).await,
        None => state.sessions.stop().await,
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/sessions/carry`, `{"id", "address", "key"}`: how to reach the person with that session's steps while this device sleeps
/// (`Sessions::carry`). The key is 32 bytes, base64; whatever shows the steps keeps it to open them.
pub async fn carry(State(state): State<AppState>, Json(carry): Json<Carry>) -> ApiResult<StatusCode> {
    if common::seal::Sealer::from_base64(&carry.key).is_err() {
        return Err(crate::api::ApiError::BadRequest("the key must be 32 bytes, base64".to_owned()));
    }
    state.sessions.carry(carry.id, carry.address, carry.key);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, serde::Deserialize)]
pub struct Carry {
    id: String,
    address: String,
    key: String,
}

/// Which session Stop is for; none: whatever runs or waits here now.
#[derive(Debug, serde::Deserialize)]
pub struct Which {
    id: Option<String>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A Pilot with nothing connected, for a session to run on.
    /// A device's state with nothing connected, for a test.
    pub(crate) async fn state() -> AppState {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::open(&dir.path().join("pilot.db")).await.unwrap();
        let sealer = crate::secrets::Sealer::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").unwrap();
        let sign_in = Arc::new(crate::oauth::SignIn::new(db.clone(), sealer.clone(), None));
        let options = crate::api::Options {
            adapter: Arc::new(Nothing),
            events_poll: Duration::from_secs(1),
            icons: Arc::new(object_store::memory::InMemory::new()),
        };
        std::mem::forget(dir); // the database lives as long as the test
        AppState::new(db, sealer, sign_in, options)
    }

    /// An adapter with nothing to open.
    #[derive(Debug)]
    struct Nothing;

    #[async_trait::async_trait]
    impl crate::adapter::Adapter for Nothing {
        async fn open(
            &self,
            _: &str,
            _: &crate::connections::Target,
        ) -> Result<Arc<dyn crate::adapter::Session>, crate::adapter::AdapterError> {
            Err(crate::adapter::AdapterError::Failed(anyhow::anyhow!("nothing is connected")))
        }
    }

    fn asked() -> FollowRequest {
        FollowRequest { tool: "chrome__read_page".into(), arguments: None, seconds: 30, agent: None }
    }

    /// A session's id in a test.
    fn new_id() -> String {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        format!("test-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    /// A session that says `word` on every reading, until the person stops it.
    fn said(sessions: Arc<Sessions>, state: AppState, word: String) -> impl Future<Output = Result<(), SessionError>> + use<> {
        let word = std::sync::Arc::new(word);
        let (say, _) = mpsc::unbounded_channel();
        let id = new_id();
        sessions.run(state, id, asked(), say, move || {
            let word = word.clone();
            Box::pin(async move { Ok(vec![ContentBlock::text((*word).clone())]) })
        })
    }

    /// Every word a session says, as the app would see them: it waits for one to begin, then hears it until it ends.
    async fn heard(sessions: Arc<Sessions>) -> Vec<Updates> {
        let mut heard: Vec<Updates> = Vec::new();
        loop {
            let latest = sessions.said.lock().await.values().next().cloned();
            match latest {
                Some(said) if !heard.contains(&said) => {
                    let ended = said.ended.is_some();
                    heard.push(said);
                    if ended {
                        return heard;
                    }
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn each_word_and_the_end_are_said_to_tower() {
        let sessions: Arc<Sessions> = Default::default();
        let state = state().await;
        let (say, mut frames) = mpsc::unbounded_channel();
        let id = "s".to_owned();
        let said = id.clone();
        let running = tokio::spawn(sessions.clone().run(state.clone(), id, asked(), say, move || {
            let said = said.clone();
            Box::pin(async move { Ok(vec![ContentBlock::text(said)]) })
        }));
        let started = tokio::time::timeout(Duration::from_secs(1), frames.recv()).await.unwrap().unwrap();
        assert!(matches!(started, Up::Follow { state: FollowState::Started, seq: 0, .. }), "{started:?}");
        let changed = tokio::time::timeout(Duration::from_secs(1), frames.recv()).await.unwrap().unwrap();
        assert!(matches!(&changed, Up::Follow { state: FollowState::Changed, seq: 1, text: Some(text), .. } if text == "s"), "{changed:?}");
        sessions.stop().await;
        let ended = tokio::time::timeout(Duration::from_secs(2), frames.recv()).await.unwrap().unwrap();
        assert!(matches!(&ended, Up::Follow { state: FollowState::Ended, text: Some(text), .. } if text == "stopped"), "{ended:?}");
        running.await.unwrap().expect("it ran");
    }

    #[tokio::test]
    async fn what_it_says_is_kept_while_it_runs_and_a_little_after() {
        let sessions: Arc<Sessions> = Default::default();
        let state = state().await;
        let listener = tokio::spawn(heard(sessions.clone()));
        let running = tokio::spawn(said(sessions.clone(), state.clone(), "the page changed".into()));
        tokio::time::sleep(Duration::from_millis(50)).await;
        sessions.stop().await;
        running.await.unwrap().expect("it ran");
        // Its first word, the changes, and why it ended.
        let heard = listener.await.unwrap();
        let words: Vec<(u64, String)> = heard.into_iter().map(|s| (s.seq, s.text)).collect();
        assert!(words.contains(&(1, "the page changed".to_owned())), "{words:?}");
        assert_eq!(words.last().map(|(_, why)| why.as_str()), Some("stopped"));
        assert!(sessions.running().await.is_empty());

        // Asking another ends the one running.
        let first = tokio::spawn(said(sessions.clone(), state.clone(), "first".into()));
        tokio::time::sleep(Duration::from_millis(30)).await;
        let second = tokio::spawn(said(sessions.clone(), state.clone(), "second".into()));
        tokio::time::sleep(Duration::from_millis(30)).await;
        first.await.unwrap().expect("the first ended");
        sessions.stop().await;
        second.await.unwrap().expect("the second ran");
    }

    #[tokio::test]
    async fn the_persons_stop_ends_it() {
        let sessions: Arc<Sessions> = Default::default();
        let state = state().await;
        state.activity.set_stopped(true);
        let running = tokio::spawn(said(sessions.clone(), state.clone(), String::new()));
        tokio::time::sleep(Duration::from_millis(20)).await;
        state.activity.set_stopped(false);
        running.await.unwrap().expect("it ran");
        let said = sessions.said.lock().await.values().next().cloned().expect("it said why");
        assert_eq!(said.ended.as_deref(), Some("this device was stopped"));
        assert!(sessions.running().await.is_empty());
    }

    #[tokio::test]
    async fn a_tool_that_is_not_there_ends_it_saying_so() {
        let state = state().await;
        let (say, mut heard) = mpsc::unbounded_channel();
        run(state.clone(), "s".into(), asked(), say).await;
        let mut frames = Vec::new();
        while let Ok(frame) = heard.try_recv() {
            frames.push(frame);
        }
        let ended = frames
            .iter()
            .filter_map(|frame| match frame {
                Up::Follow { state: FollowState::Ended, text, .. } => text.clone(),
                _ => None,
            })
            .next_back();
        assert_eq!(ended.as_deref(), Some("chrome__read_page is not available"));
        assert!(state.sessions.running().await.is_empty());
    }

    /// The ask is shown to the person, and nothing runs until they accept it (ADR 0006 decision 2).
    #[tokio::test]
    async fn nothing_runs_until_the_person_accepts() {
        let state = state().await;
        let (say, mut frames) = mpsc::unbounded_channel();
        let request = FollowRequest { tool: "chrome__read_page".into(), arguments: None, seconds: 30, agent: Some("Claude".into()) };
        let asking = tokio::spawn(ask(state.clone(), "s".into(), request, say));
        let shown = tokio::time::timeout(Duration::from_secs(1), async {
            while state.sessions.asking().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            state.sessions.asking().await.into_iter().next().unwrap()
        })
        .await
        .expect("the ask is shown");
        assert_eq!((shown.id.as_str(), shown.tool.as_str(), shown.agent.as_deref()), ("s", "chrome__read_page", Some("Claude")));
        assert!(frames.try_recv().is_err(), "nothing is said before the person answers");
        assert!(state.sessions.running().await.is_empty());

        // Accepting runs it. Nothing is connected here, so it begins and ends at once saying why.
        state.sessions.accept(None).await;
        asking.await.unwrap();
        let mut said = Vec::new();
        while let Some(frame) = tokio::time::timeout(Duration::from_secs(1), frames.recv()).await.unwrap() {
            if let Up::Follow { state, .. } = frame {
                said.push(state);
            }
        }
        assert_eq!(said, vec![FollowState::Started, FollowState::Ended]);
        assert!(state.sessions.asking().await.is_empty());
    }

    /// The person's Stop declines the ask: it ends saying so, and nothing ran.
    #[tokio::test]
    async fn the_person_can_decline_an_ask() {
        let state = state().await;
        let (say, mut frames) = mpsc::unbounded_channel();
        let asking = tokio::spawn(ask(state.clone(), "s".into(), asked(), say));
        tokio::time::timeout(Duration::from_secs(5), async {
            while state.sessions.asking().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the ask is shown");
        state.sessions.stop().await;
        asking.await.unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(1), frames.recv()).await.unwrap().unwrap();
        assert!(
            matches!(&ended, Up::Follow { state: FollowState::Ended, text: Some(text), .. } if text == "the person said no"),
            "{ended:?}"
        );
        assert!(state.sessions.asking().await.is_empty());
        assert!(state.sessions.running().await.is_empty());
    }

    /// Asks wait their turn, none replacing another, and the sessions they open run together; Stop on one ends only it (ADR 0011).
    #[tokio::test]
    async fn asks_wait_their_turn_and_their_sessions_run_together() {
        let state = state().await;
        let (first, mut first_frames) = mpsc::unbounded_channel();
        let earlier = tokio::spawn(ask(state.clone(), "first".into(), asked(), first));
        let (second, mut second_frames) = mpsc::unbounded_channel();
        let later = tokio::spawn(ask(state.clone(), "second".into(), asked(), second));
        let waiting = async |n: usize| {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let ids: Vec<String> = state.sessions.asking().await.into_iter().map(|ask| ask.id).collect();
                    if ids.len() == n {
                        return ids;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the asks are shown")
        };
        let mut both = waiting(2).await;
        both.sort();
        assert_eq!(both, ["first", "second"], "both wait; neither took the other's place");

        // Accepting one by its id leaves the other waiting; then both begin, neither ending the other.
        state.sessions.accept(Some("second")).await;
        assert_eq!(waiting(1).await, ["first"]);
        state.sessions.accept(None).await;
        for frames in [&mut first_frames, &mut second_frames] {
            let first = tokio::time::timeout(Duration::from_secs(5), frames.recv()).await.unwrap().unwrap();
            assert!(matches!(first, Up::Follow { state: FollowState::Started, .. }), "{first:?}");
        }
        earlier.await.unwrap();
        later.await.unwrap();
    }

    /// The person is told of each ask and session as it comes and goes, with what its sign says (ADR 0013).
    #[tokio::test]
    async fn the_person_is_told_each_ask_and_session_with_its_words() {
        #[derive(Default)]
        struct Seen(std::sync::Mutex<Vec<Signs>>);
        impl person::Person for Seen {
            fn link(&self, _: &crate::link::Linked) {}
            fn in_use(&self, _: &[crate::activity::Running]) {}
            fn sessions(&self, now: &Signs) {
                self.0.lock().unwrap().push(now.clone());
            }
        }
        let state = state().await;
        let seen = Arc::new(Seen::default());
        person::tell(&state, seen.clone());
        let told = async |check: &dyn Fn(&Signs) -> bool| {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let Some(last) = seen.0.lock().unwrap().last().filter(|last| check(last)) {
                        return last.clone();
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the person was told")
        };
        assert_eq!(told(&|_| true).await, Signs::default().numbered(1), "told at once, with nothing");

        let (say, _frames) = mpsc::unbounded_channel();
        let agent = Some("https://claude.ai/oauth/claude-client.json".to_owned());
        let shown = tokio::spawn(progress(state.clone(), "p".into(), 60, agent, say));
        let asked = told(&|now| !now.asks.is_empty()).await;
        let ask = &asked.asks[0];
        assert_eq!((ask.headline.as_str(), ask.agent_name.as_str(), ask.ends_at), ("claude wants to report progress", "claude", None));

        state.sessions.accept(Some("p")).await;
        let running = told(&|now| now.asks.is_empty() && !now.running.is_empty()).await;
        let now = &running.running[0];
        assert_eq!(now.headline, "claude is reporting progress");
        let between =
            seen.0.lock().unwrap().iter().filter(|told| told.seq > asked.seq && told.seq < running.seq).cloned().collect::<Vec<_>>();
        assert!(between.iter().all(|told| told.asks.len() + told.running.len() > 0), "never neither: {between:?}");
        assert!(now.ends_at.is_some_and(|at| at > SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs()));
        word(&state, "p", Some("halfway".into())).await;
        assert_eq!(told(&|now| now.running.first().is_some_and(|p| p.step.is_some())).await.running[0].step.as_deref(), Some("halfway"));
        assert!(running.seq > asked.seq, "numbered as told");

        state.sessions.stop_one("p").await;
        shown.await.unwrap();
        told(&|now| now.running.is_empty()).await;
    }

    /// Sessions that run at once are each their own: Stop on one ends it alone (ADR 0011).
    #[tokio::test]
    async fn sessions_run_together_and_stop_alone() {
        let state = state().await;
        let sessions = state.sessions.clone();
        let (say, _frames) = mpsc::unbounded_channel();
        // Work that says nothing new, ever: each runs until it is stopped.
        let forever = || -> BoxFuture<'static, Result<Vec<ContentBlock>, String>> { Box::pin(std::future::pending()) };
        let one = tokio::spawn(sessions.clone().run(state.clone(), "one".into(), asked(), say.clone(), forever));
        let two = tokio::spawn(sessions.clone().run(state.clone(), "two".into(), asked(), say, forever));
        tokio::time::timeout(Duration::from_secs(5), async {
            while sessions.running().await.len() < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("both run");
        sessions.stop_one("one").await;
        one.await.unwrap().expect("it ran");
        let running: Vec<String> = sessions.running().await.into_iter().map(|now| now.id).collect();
        assert_eq!(running, ["two"], "the other runs on");
        sessions.stop_one("two").await;
        two.await.unwrap().expect("it ran");
    }

    /// A progress ask is shown to the person, and its steps are shown only once they accept it (ADR 0006 decision 2).
    #[tokio::test]
    async fn progress_shows_steps_once_the_person_accepts() {
        let state = state().await;
        let (say, mut frames) = mpsc::unbounded_channel();
        let showing = tokio::spawn(progress(state.clone(), "p".into(), 300, Some("Claude".into()), say));

        // The ask is shown, and nothing is showing yet.
        let shown = tokio::time::timeout(Duration::from_secs(1), async {
            while state.sessions.asking().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            state.sessions.asking().await.into_iter().next().unwrap()
        })
        .await
        .expect("the ask is shown");
        assert_eq!(
            (shown.id.as_str(), shown.mode, shown.tool.as_str(), shown.agent.as_deref()),
            ("p", AskMode::Progress, "", Some("Claude"))
        );
        assert!(state.sessions.progressing().await.is_empty());
        assert!(frames.try_recv().is_err(), "nothing is said before the person answers");

        // Accepting shows it, with no step yet.
        state.sessions.accept(None).await;
        let shown = tokio::time::timeout(Duration::from_secs(1), async {
            while state.sessions.progressing().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            state.sessions.progressing().await.into_iter().next().unwrap()
        })
        .await
        .expect("it is shown");
        assert_eq!((shown.id.as_str(), shown.text), ("p", None));
        // Tower hears it was accepted, so it stops offering the ask to each link that connects.
        let started = tokio::time::timeout(Duration::from_secs(1), frames.recv()).await.unwrap().unwrap();
        assert!(matches!(&started, Up::Follow { id, state: FollowState::Started, .. } if id == "p"), "{started:?}");

        // The steps arrive, and the latest is what is shown.
        word(&state, "p", Some("the first step".into())).await;
        word(&state, "p", Some("the second step".into())).await;
        let shown = tokio::time::timeout(Duration::from_secs(1), async {
            while state.sessions.progressing().await.into_iter().next().and_then(|p| p.text).as_deref() != Some("the second step") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            state.sessions.progressing().await.into_iter().next().unwrap()
        })
        .await
        .expect("the step is shown");
        assert_eq!(shown.text.as_deref(), Some("the second step"));

        // The agent is done: it ends quietly, having said nothing Tower did not already know.
        word(&state, "p", None).await;
        showing.await.unwrap();
        assert!(state.sessions.progressing().await.is_empty());
        assert!(frames.try_recv().is_err(), "the agent is done, and Tower knows: nothing more is said");
    }

    /// The person's Stop declines a progress ask: it ends saying so, and nothing was shown.
    #[tokio::test]
    async fn the_person_can_decline_a_progress_ask() {
        let state = state().await;
        let (say, mut frames) = mpsc::unbounded_channel();
        let showing = tokio::spawn(progress(state.clone(), "p".into(), 300, None, say));
        tokio::time::timeout(Duration::from_secs(1), async {
            while state.sessions.asking().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the ask is shown");
        state.sessions.stop().await;
        showing.await.unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(1), frames.recv()).await.unwrap().unwrap();
        assert!(
            matches!(&ended, Up::Follow { state: FollowState::Ended, text: Some(text), .. } if text == "the person said no"),
            "{ended:?}"
        );
        assert!(state.sessions.progressing().await.is_empty());
    }

    /// The person's Stop ends a progress session that is showing: the agent hears it, and nothing more is shown.
    #[tokio::test]
    async fn the_persons_stop_ends_a_progress_session() {
        let state = state().await;
        let (say, mut frames) = mpsc::unbounded_channel();
        let showing = tokio::spawn(progress(state.clone(), "p".into(), 300, None, say));
        tokio::time::timeout(Duration::from_secs(1), async {
            while state.sessions.asking().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            state.sessions.accept(None).await;
            while state.sessions.progressing().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("it is shown");
        state.sessions.stop().await;
        showing.await.unwrap();
        // First that it began, when accepted; then why it ended.
        let started = tokio::time::timeout(Duration::from_secs(1), frames.recv()).await.unwrap().unwrap();
        assert!(matches!(&started, Up::Follow { state: FollowState::Started, .. }), "{started:?}");
        let ended = tokio::time::timeout(Duration::from_secs(1), frames.recv()).await.unwrap().unwrap();
        assert!(matches!(&ended, Up::Follow { state: FollowState::Ended, text: Some(text), .. } if text == "stopped"), "{ended:?}");
        assert!(state.sessions.progressing().await.is_empty());
    }
}
