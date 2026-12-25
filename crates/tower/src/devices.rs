//! The devices Tower can reach now, and what each declared. A linked one is held for as long as its link is open: the device is the authority,
//! and a dropped link takes its declarations with it. One that sleeps between links (a phone) stays, with what it last declared and offered, and is
//! woken when something is asked of it. Requests to a device go over its link.
//!
//! ponytail: one Tower replica, since links are held in this process. Lift it by having replicas share who holds which link.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::body::Body;
use common::link::{self, Declaration, Offers, WAKE_TIMEOUT};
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
    /// Fires when a device links, unlinks, declares, or says something agents see changed.
    changed: broadcast::Sender<()>,
    http: reqwest::Client,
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
        Self { held: Mutex::default(), changed: broadcast::channel(16).0, http: reqwest::Client::new() }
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

    /// Takes a device's declaration. A name another device already serves stays with that device, and is logged; the rest is kept, and given.
    pub fn declare(&self, id: &str, mut declared: Declaration) -> Declaration {
        let mut held = self.held.lock().unwrap();
        for (other, holder) in held.iter().filter(|(other, _)| *other != id) {
            let claimed = |names: &mut Vec<String>, theirs: &[String], what: &str| {
                names.retain(|n| {
                    let taken = theirs.contains(n);
                    if taken {
                        tracing::error!(device = id, holder = %other, name = %n, "{what} is already served by another device; ignored");
                    }
                    !taken
                });
            };
            claimed(&mut declared.connections, &holder.declared.connections, "connection");
            claimed(&mut declared.apps, &holder.declared.apps, "app");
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

    pub fn notify(&self) {
        let _ = self.changed.send(()); // nobody listening is fine
    }

    pub fn subscribe(&self) -> broadcast::Receiver<()> {
        self.changed.subscribe()
    }

    /// The device that serves a connection now.
    pub fn serving_connection(&self, name: &str) -> Option<String> {
        self.find(|d| d.connections.iter().any(|c| c == name))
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
    async fn a_name_stays_with_the_first_device_and_an_id_with_its_link() {
        let devices = Devices::default();
        devices.attach("pi", 1, control(), false, None).unwrap();
        devices.declare("pi", serving(&["broker"]));
        assert!(devices.attach("pi", 2, control(), false, None).is_err());
        devices.attach("home", 3, control(), false, None).unwrap();
        devices.declare("home", serving(&["broker", "life"]));
        assert_eq!(devices.serving_connection("broker").as_deref(), Some("pi"));
        assert_eq!(devices.serving_connection("life").as_deref(), Some("home"));
    }
}
