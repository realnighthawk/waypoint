//! Tower: a tenant's front door to every device's capabilities (ADR 0001). Devices link to it and declare what they serve; Tower
//! sends each request over the link of the device that declared the name, and keeps the event log.

pub mod auth;
pub mod carry;
pub mod clerk;
pub mod config;
pub mod devices;
pub mod events;
pub mod hub;
pub mod jwt;
pub mod kept;
pub mod key;
pub mod kubernetes;
pub mod link;
pub mod mcp;
pub mod peer;
pub mod records;
mod skill;
pub mod waiting;

use std::sync::Arc;

use axum::{Router, middleware, routing::get};
use common::link::FollowState;
use sqlx::PgPool;
use tokio::sync::watch;

#[derive(Clone)]
pub struct Tower {
    pub db: PgPool,
    pub devices: Arc<devices::Devices>,
    /// Ticks whenever notices are committed, to wake event streams.
    pub committed: Arc<watch::Sender<()>>,
    /// Names the node behind each link, to bind device ids to. Without one, any peer that reaches Tower may link as any device.
    pub peers: Option<Arc<dyn peer::PeerIdentity>>,
    /// Proves to devices that this is their Tower.
    pub key: common::tls::TowerKey,
    /// Names each caller. Without one, whoever reaches Tower is served.
    pub auth: Option<auth::Auth>,
    /// Names the person a device's link is signed in as, for devices on no network that `peers` knows. Without one, no device signs in.
    pub logins: Option<Arc<dyn auth::CallerIdentity>>,
    /// The tools each caller sees, as last made: made once for every change of them, not for every list asked for.
    pub listed: Arc<mcp::Listed>,
    /// The devices waiting to be claimed and signed in from the Hub (ADR 0009).
    pub waiting: Arc<waiting::Waiting>,
}

/// How long Tower holds a session that ended, for an agent that waits on it to hear how: its record keeps it after.
const ENDED_KEPT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

impl Tower {
    /// Ends the sessions whose time ran out and whose device did not say so, as `kept::ran_out` finds them. Run now and then.
    pub async fn end_ran_out(&self) -> sqlx::Result<()> {
        for id in kept::ran_out(&self.db).await? {
            self.devices.end(&id, kept::RAN_OUT);
        }
        // And lets go of those that ended a while ago (ADR 0011): an agent that waits on one has long heard how it ended.
        self.devices.prune(ENDED_KEPT);
        Ok(())
    }

    /// Takes what a device said of a session over its link (`Up::Follow`): that the person accepted it, a change, or how it ended. Only of
    /// a session on that device: the link says which device speaks, and another's session is not its to accept or end. False: it was not.
    pub async fn session_said(&self, device: &str, session: &str, state: FollowState, seq: u64, text: Option<String>, media: u32) -> bool {
        if !self.devices.holds(device, session) {
            // One another took the place of, which a device says the end of again on each link, is simply over; another device's is not
            // this one's to speak of.
            if self.devices.holder(session).is_some() {
                tracing::warn!(device, session, "a device spoke of another device's session");
            }
            return false;
        }
        // The device's own word of it, kept (ADR 0007 decision 6): that the person accepted it, or how it ended. A session's first word
        // is that it began, for a follow and for progress alike; its changes are not kept.
        let kept = match state {
            FollowState::Started => kept::accepted(&self.db, session).await,
            FollowState::Ended => kept::ended(&self.db, session, text.as_deref().unwrap_or("")).await,
            FollowState::Changed => Ok(()),
        };
        if let Err(e) = kept {
            tracing::error!(session, error = %e, "keeping what a device said of a session");
        }
        self.devices.say(session, state, seq, text, media);
        // Said to whoever waits on it: an agent's `follow` call, and the Hub's own view of the device.
        self.committed.send_replace(());
        true
    }

    /// Holds the devices that can be woken, as they were when Tower last ran.
    pub async fn remember(&self) -> sqlx::Result<()> {
        for (id, wake, declared, offers) in records::sleeping(&self.db).await? {
            self.devices.asleep(id, wake, declared, offers);
        }
        // And the sessions that were open (ADR 0007 decision 6).
        for open in kept::open(&self.db).await? {
            self.devices.restore(open);
        }
        Ok(())
    }

    pub fn new(db: PgPool, key: common::tls::TowerKey) -> Self {
        Self {
            db,
            key,
            devices: Arc::default(),
            committed: Arc::new(watch::channel(()).0),
            peers: None,
            auth: None,
            logins: None,
            listed: Arc::default(),
            waiting: Arc::default(),
        }
    }
}

/// Tower's schema.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!();

pub fn router(tower: Tower) -> Router {
    Router::new()
        .merge(hub::routes())
        .merge(auth::routes())
        .route_service("/hub/mcp", mcp::service(tower.clone()))
        .route_layer(middleware::from_fn_with_state(tower.clone(), auth::check))
        // Below here nobody is asked who they are: devices are known by their node (`peer`) or their person's sign-in (`logins`), which `link` asks for, and the open routes carry no token by design.
        .merge(hub::open_routes())
        .route("/healthz", get(|| async { "ok" }))
        .route(common::link::LINK_PATH, get(link::accept))
        .route(common::link::WAIT_PATH, get(waiting::accept))
        .with_state(tower)
}
