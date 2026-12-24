//! The devices linked now, and what each declared. Held in memory only, for as long as each link is open: the device is the authority,
//! and a dropped link takes its declarations with it. Requests to a device go over its link.
//!
//! ponytail: one Tower replica, since links are held in this process. Lift it by having replicas share who holds which link.

use std::{collections::HashMap, sync::Mutex};

use axum::body::Body;
use common::link::{self, Declaration};
use http::{Request, Response};
use tokio::sync::broadcast;
use tokio_yamux::Control;

pub struct Devices {
    live: Mutex<HashMap<String, Live>>,
    /// Fires when a device links, unlinks, declares, or says something agents see changed.
    changed: broadcast::Sender<()>,
}

struct Live {
    /// Which link holds the device, so a late close of an old link does not remove a newer one.
    link: u64,
    /// Opens streams on the link, one per request.
    control: Control,
    declared: Declaration,
}

#[derive(Debug, thiserror::Error)]
pub enum RequestError {
    #[error("device {0:?} is not linked")]
    NotLinked(String),
    #[error("the link to {device:?} failed: {error:#}")]
    Link { device: String, error: anyhow::Error },
}

impl Default for Devices {
    fn default() -> Self {
        Self { live: Mutex::default(), changed: broadcast::channel(16).0 }
    }
}

impl Devices {
    /// Admits a device's link, unless another link holds the same id. One `proven` to be the same device's takes the place of its last, which may
    /// be dead without anybody having noticed: the device changed networks, say.
    pub fn attach(&self, id: &str, link: u64, control: Control, proven: bool) -> Result<(), String> {
        let mut live = self.live.lock().unwrap();
        if live.contains_key(id) && !proven {
            return Err(format!("device {id:?} is already linked"));
        }
        let last = live.insert(id.to_owned(), Live { link, control, declared: Declaration::default() });
        drop(live);
        if let Some(mut last) = last {
            tokio::spawn(async move { last.control.close().await });
        }
        self.notify();
        Ok(())
    }

    /// Takes a device's declaration. A name another device already serves stays with that device, and is logged; the rest is kept.
    pub fn declare(&self, id: &str, mut declared: Declaration) {
        let mut live = self.live.lock().unwrap();
        for (other, holder) in live.iter().filter(|(other, _)| *other != id) {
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
        if let Some(entry) = live.get_mut(id) {
            entry.declared = declared;
        }
        drop(live);
        self.notify();
    }

    pub fn detach(&self, id: &str, link: u64) {
        let removed = {
            let mut live = self.live.lock().unwrap();
            live.get(id).is_some_and(|l| l.link == link) && live.remove(id).is_some()
        };
        if removed {
            self.notify();
        }
    }

    /// Ends a device's link, if it has one.
    pub async fn close(&self, id: &str) {
        let control = self.live.lock().unwrap().get(id).map(|l| l.control.clone());
        if let Some(mut control) = control {
            control.close().await;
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

    /// Every device linked now, with what it declared, by id.
    pub fn declarations(&self) -> Vec<(String, Declaration)> {
        let mut all: Vec<_> = self.live.lock().unwrap().iter().map(|(id, l)| (id.clone(), l.declared.clone())).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    /// Every device linked now, by id.
    pub fn linked(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.live.lock().unwrap().keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Sends a request to a device over its link.
    pub async fn request(&self, id: &str, request: Request<Body>) -> Result<Response<Body>, RequestError> {
        let control = self.live.lock().unwrap().get(id).map(|l| l.control.clone());
        let mut control = control.ok_or_else(|| RequestError::NotLinked(id.to_owned()))?;
        link::request(&mut control, request).await.map_err(|error| RequestError::Link { device: id.to_owned(), error })
    }

    fn find(&self, serves: impl Fn(&Declaration) -> bool) -> Option<String> {
        self.live.lock().unwrap().iter().find(|(_, l)| serves(&l.declared)).map(|(id, _)| id.clone())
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
        devices.attach("pi", 1, control(), false).unwrap();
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
        devices.attach("pi", 1, control(), false).unwrap();
        devices.declare("pi", serving(&["broker"]));
        assert!(devices.attach("pi", 2, control(), false).is_err());
        devices.attach("home", 3, control(), false).unwrap();
        devices.declare("home", serving(&["broker", "life"]));
        assert_eq!(devices.serving_connection("broker").as_deref(), Some("pi"));
        assert_eq!(devices.serving_connection("life").as_deref(), Some("home"));
    }
}
