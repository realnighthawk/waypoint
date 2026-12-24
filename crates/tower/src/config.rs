//! Tower's settings, from `TOWER_*` environment variables.

use std::{net::SocketAddr, path::PathBuf};

use figment::{Figment, providers::Env};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Config {
    /// `TOWER_DATABASE_URL`: Tower's own Postgres, for the event log.
    pub database_url: String,
    /// `TOWER_LISTEN`: devices and callers reach Tower here.
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// `TOWER_EVENT_RETENTION_DAYS`: how long the event log keeps a notice.
    #[serde(default = "default_retention_days")]
    pub event_retention_days: u32,
    /// `TOWER_TAILSCALE_SOCKET`: the tailnet sidecar's local API; set, each device id is bound to the tailnet node that first links with it.
    pub tailscale_socket: Option<PathBuf>,
    /// `TOWER_CLERK_ISSUER`: callers are identified by their Clerk tokens. Unset, nobody is asked.
    pub clerk_issuer: Option<String>,
    /// `TOWER_CLERK_ACCEPTS`: the person (`user_…`) or organization (`org_…`) this Tower is for. Required with the issuer.
    pub clerk_accepts: Option<String>,
    /// `TOWER_CLERK_AUDIENCE`: what an agent's access token must be for (the hub's public MCP address). Unset, agents are not accepted.
    pub clerk_audience: Option<String>,
    /// `TOWER_CLERK_DEVICE_AUDIENCE`: what a device's token must be for (the public address of `/device/link`), so that no agent's token adds a
    /// device. Unset, devices are not signed in.
    pub clerk_device_audience: Option<String>,
    /// `TOWER_KUBERNETES_ACCEPTS`: service accounts (`system:serviceaccount:<namespace>:<name>`, comma-separated) whose workloads act for the
    /// person of `TOWER_CLERK_ACCEPTS`. Needs Tower's own service-account token mounted.
    #[serde(default)]
    pub kubernetes_accepts: String,
    /// `TOWER_AUTH_ENFORCE`: refuse callers who are not accepted. Off, they are only logged.
    #[serde(default)]
    pub auth_enforce: bool,
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], 8100))
}

fn default_retention_days() -> u32 {
    30
}

impl Config {
    pub fn from_env() -> Result<Self, Box<figment::Error>> {
        Ok(Figment::from(Env::prefixed("TOWER_")).extract()?)
    }
}
