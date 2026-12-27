//! Pilot's settings, from `PILOT_*` environment variables.

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::{Context, bail};
use object_store::{ObjectStore, prefix::PrefixStore};

use figment::{Figment, providers::Env};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Config {
    /// `PILOT_DATABASE_PATH`: Pilot's SQLite file, made if missing.
    pub database_path: PathBuf,
    /// `PILOT_SECRET_KEY`: 32 bytes, base64, that seal connection secrets. Losing it loses every stored credential.
    pub secret_key: String,
    /// `PILOT_LISTEN`: localhost by default. Tower's requests come over the link Pilot dials, so nothing needs to reach this port;
    /// it is for local use.
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// `PILOT_CALLER_SESSION_IDLE_SECS`: a service told who is calling gets a session per caller; one unused this long is closed.
    #[serde(default = "default_caller_session_idle_secs")]
    pub caller_session_idle_secs: u64,
    /// `PILOT_BASE_URL`: where the person's browser reaches Pilot (through Tower), for OAuth redirects. Needed only to sign in.
    pub base_url: Option<String>,
    /// `PILOT_TOWER_URL`: Tower, which Pilot links to.
    pub tower_url: String,
    /// `PILOT_TOWER_PROXY`: a proxy the link to Tower goes through, and nothing else: a VPN sidecar's SOCKS5 port, say
    /// (`socks5h://127.0.0.1:1055`, so that side resolves Tower's name). Unset, the link dials Tower directly.
    pub tower_proxy: Option<String>,
    /// `PILOT_DEVICE_ID`: this device's name to Tower (`[a-z0-9-]`), unique within the tenant. Unset, the machine's hostname, made one as
    /// the Mac's name is (ADR 0008, ADR 0010): `NAS 2` is `nas-2`.
    pub device_id: Option<String>,
    /// `PILOT_SIGN_IN`: whether this device signs in to Tower as its person, waiting to be added in the Hub until it is (ADR 0009). Unset:
    /// when Tower is reached over https, as through whoever fronts it; a device on Tower's own network (`home`) is known by it instead.
    pub sign_in: Option<bool>,
    /// `PILOT_EVENTS_POLL_MILLIS`: how often an engine that raises notices is asked for them.
    #[serde(default = "default_events_poll_millis")]
    pub events_poll_millis: u64,
    /// `PILOT_CALL_LOG_DAYS`: how long the call log keeps a call.
    #[serde(default = "default_call_log_days")]
    pub call_log_days: u32,
    /// `PILOT_ICONS_ENDPOINT`, `PILOT_ICONS_BUCKET`, `PILOT_ICONS_ACCESS_KEY`, `PILOT_ICONS_SECRET_KEY`, `PILOT_ICONS_REGION`: the S3 store
    /// (MinIO, or any other) that keeps icons. Or `PILOT_ICONS_DIR`, a local folder, for a device with no S3 store (a Raspberry Pi).
    /// Exactly one of the two.
    #[serde(default)]
    pub icons_endpoint: String,
    #[serde(default)]
    pub icons_bucket: String,
    #[serde(default)]
    pub icons_access_key: String,
    #[serde(default)]
    pub icons_secret_key: String,
    #[serde(default = "default_icons_region")]
    pub icons_region: String,
    pub icons_dir: Option<PathBuf>,
    /// `PILOT_ICONS_PREFIX`: a folder within the icon store this device keeps to, for devices that share one bucket.
    pub icons_prefix: Option<String>,
}

fn default_icons_region() -> String {
    "us-east-1".to_owned()
}

fn default_events_poll_millis() -> u64 {
    5_000
}

fn default_call_log_days() -> u32 {
    30
}

fn default_caller_session_idle_secs() -> u64 {
    15 * 60
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8000))
}

impl Config {
    pub fn from_env() -> Result<Self, Box<figment::Error>> {
        Ok(Figment::from(Env::prefixed("PILOT_")).extract()?)
    }

    /// This device's id: `PILOT_DEVICE_ID`, or the machine's hostname made one.
    pub fn device_id(&self) -> anyhow::Result<String> {
        if let Some(id) = &self.device_id {
            return Ok(id.clone());
        }
        let host = ["/proc/sys/kernel/hostname", "/etc/hostname"]
            .iter()
            .find_map(|f| std::fs::read_to_string(f).ok())
            .or_else(|| std::env::var("HOSTNAME").ok())
            .context("no hostname to name this device by: set PILOT_DEVICE_ID")?;
        device_name(&host).with_context(|| format!("the hostname {:?} makes no device name: set PILOT_DEVICE_ID", host.trim()))
    }

    /// Whether this device signs in to Tower (`PILOT_SIGN_IN`).
    pub fn signs_in(&self) -> bool {
        self.sign_in.unwrap_or_else(|| self.tower_url.starts_with("https://"))
    }

    /// The client the link dials Tower with.
    pub fn tower_client(&self) -> reqwest::Result<reqwest::Client> {
        let client = reqwest::Client::builder().http1_only();
        match &self.tower_proxy {
            Some(proxy) => client.proxy(reqwest::Proxy::all(proxy)?),
            None => client,
        }
        .build()
    }

    /// The icon store: the local folder, or the S3 store by path-style requests, as MinIO and most S3 servers expect; within
    /// `PILOT_ICONS_PREFIX` if set.
    pub fn icons(&self) -> anyhow::Result<Arc<dyn ObjectStore>> {
        let store = self.icon_store()?;
        Ok(match &self.icons_prefix {
            Some(prefix) => Arc::new(PrefixStore::new(store, prefix.as_str())),
            None => store,
        })
    }

    fn icon_store(&self) -> anyhow::Result<Arc<dyn ObjectStore>> {
        let s3 = !self.icons_endpoint.is_empty() || !self.icons_bucket.is_empty();
        match (&self.icons_dir, s3) {
            (Some(_), true) => bail!("PILOT_ICONS_DIR and PILOT_ICONS_ENDPOINT/BUCKET both set: icons live in one store"),
            // Neither: beside the database, as a device of its own keeps them.
            (None, false) => {
                let dir = self.database_path.parent().unwrap_or(std::path::Path::new(".")).join("icons");
                std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
                Ok(Arc::new(object_store::local::LocalFileSystem::new_with_prefix(dir)?))
            }
            (Some(dir), false) => {
                std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
                Ok(Arc::new(object_store::local::LocalFileSystem::new_with_prefix(dir)?))
            }
            (None, true) => Ok(Arc::new(
                object_store::aws::AmazonS3Builder::new()
                    .with_endpoint(&self.icons_endpoint)
                    .with_bucket_name(&self.icons_bucket)
                    .with_access_key_id(&self.icons_access_key)
                    .with_secret_access_key(&self.icons_secret_key)
                    .with_region(&self.icons_region)
                    .with_allow_http(true)
                    .with_virtual_hosted_style_request(false)
                    .build()?,
            )),
        }
    }
}

/// A device name from the name a person gave their machine, as the apps make one: `Ana's NAS` is `anas-nas`. None if nothing of it can be used.
pub fn device_name(name: &str) -> Option<String> {
    let plain: String = name.trim().chars().filter(|c| *c != '\'' && *c != '\u{2019}').collect::<String>().to_lowercase();
    let words: Vec<&str> = plain.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let joined: String = words.join("-").chars().take(40).collect();
    let joined = joined.trim_matches('-').to_owned();
    (!joined.is_empty() && common::contract::check_connection_name(&joined).is_ok()).then_some(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hostname_makes_a_device_name_as_the_apps_make_one() {
        assert_eq!(device_name("raspberrypi\n").as_deref(), Some("raspberrypi"));
        assert_eq!(device_name("NAS 2").as_deref(), Some("nas-2"));
        assert_eq!(device_name("Ana\u{2019}s Box.local").as_deref(), Some("anas-box-local"));
        assert_eq!(device_name("--"), None);
    }

    #[test]
    #[allow(clippy::result_large_err)] // figment::Error, Jail's own error type
    fn a_device_signs_in_where_tower_is_reached_over_https_unless_told() {
        figment::Jail::expect_with(|jail| {
            for (k, v) in [("PILOT_DATABASE_PATH", "pilot.db"), ("PILOT_SECRET_KEY", "k"), ("PILOT_TOWER_URL", "http://tower:8100")] {
                jail.set_env(k, v);
            }
            assert!(!Config::from_env().unwrap().signs_in(), "on Tower's own network, as home");
            jail.set_env("PILOT_TOWER_URL", "https://api.example.net");
            assert!(Config::from_env().unwrap().signs_in(), "through whoever fronts it");
            jail.set_env("PILOT_SIGN_IN", "false");
            assert!(!Config::from_env().unwrap().signs_in());
            jail.set_env("PILOT_DEVICE_ID", "my-box");
            assert_eq!(Config::from_env().unwrap().device_id().unwrap(), "my-box");
            Ok(())
        });
    }

    #[test]
    #[allow(clippy::result_large_err)] // figment::Error, Jail's own error type
    fn icons_live_in_exactly_one_store() {
        figment::Jail::expect_with(|jail| {
            for (k, v) in
                [("PILOT_DATABASE_PATH", "pilot.db"), ("PILOT_SECRET_KEY", "k"), ("PILOT_TOWER_URL", "http://t"), ("PILOT_DEVICE_ID", "d")]
            {
                jail.set_env(k, v);
            }
            // None named: beside the database, as a device of its own keeps them.
            assert!(Config::from_env().unwrap().icons().is_ok(), "beside the database");
            assert!(jail.directory().join("icons").is_dir());
            jail.set_env("PILOT_ICONS_DIR", jail.directory().join("icons").display());
            assert!(Config::from_env().unwrap().icons().is_ok(), "a folder");
            assert!(jail.directory().join("icons").is_dir());
            jail.set_env("PILOT_ICONS_BUCKET", "b");
            assert!(Config::from_env().unwrap().icons().is_err(), "both");
            jail.clear_env();
            for (k, v) in
                [("PILOT_DATABASE_PATH", "pilot.db"), ("PILOT_SECRET_KEY", "k"), ("PILOT_TOWER_URL", "http://t"), ("PILOT_DEVICE_ID", "d")]
            {
                jail.set_env(k, v);
            }
            jail.set_env("PILOT_ICONS_ENDPOINT", "http://minio:9000");
            jail.set_env("PILOT_ICONS_BUCKET", "b");
            assert!(Config::from_env().unwrap().icons().is_ok(), "S3");
            Ok(())
        });
    }
}
