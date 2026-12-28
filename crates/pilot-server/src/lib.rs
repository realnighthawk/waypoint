//! Pilot's server flavour, as a library: the core served with `adapter-mcp`, and with adapters of your own beside it (ADR 0016). A Pilot of
//! your own is a binary that calls [`serve`] with them: it links to Tower, joins with a code and keeps its connections as this one does,
//! as a device of its own.

pub mod config;

use std::{collections::HashMap, sync::Arc, time::Duration};

use adapter_mcp::McpAdapter;
use anyhow::Context;
use async_trait::async_trait;
use common::contract::check_connection_name;
use config::Config;
use pilot::{
    adapter::{Adapter, AdapterError, Session},
    api::{AppState, Options, router},
    calls,
    connections::Target,
    link,
    oauth::SignIn,
    secrets::Sealer,
    services::{self, OWN, Own},
    store,
};
use tracing_subscriber::EnvFilter;

/// A connection your adapter serves: offered as `<name>`, its tools as `<device>__<tool>`, connected the first time this Pilot runs.
pub struct Offer {
    pub name: String,
    pub title: String,
    pub description: String,
    pub adapter: Arc<dyn Adapter>,
}

/// Runs this device's Pilot, set by its `PILOT_*` settings, with `own` beside the MCP servers the person connects, until it is asked to
/// stop.
pub async fn serve(own: Vec<Offer>) -> anyhow::Result<()> {
    let _ =
        tracing_subscriber::fmt().json().with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).try_init();
    let config = Config::from_env().context("reading PILOT_* settings")?;
    let device_id = config.device_id()?;
    check_connection_name(&device_id).context("this device's name (PILOT_DEVICE_ID, or the hostname)")?;
    let sealer = Sealer::from_base64(&config.secret_key)?;
    let db = store::open(&config.database_path).await.context("PILOT_DATABASE_PATH")?;

    let listener = tokio::net::TcpListener::bind(config.listen).await.with_context(|| format!("listening on {}", config.listen))?;
    let icons = config.icons().context("the icon store (PILOT_ICONS_*)")?;
    let tower = config.tower_client().context("the client for Tower (PILOT_TOWER_PROXY)")?;
    let signs_in = config.signs_in();
    let sign_in = Arc::new(SignIn::new(db.clone(), sealer.clone(), config.base_url));
    let mcp = McpAdapter::new(sign_in.clone(), Duration::from_secs(config.caller_session_idle_secs));
    let offered: Vec<Own> =
        own.iter().map(|o| Own { name: o.name.clone(), title: o.title.clone(), description: o.description.clone() }).collect();
    let mut adapters = HashMap::new();
    for offer in own {
        anyhow::ensure!(adapters.insert(offer.name.clone(), offer.adapter).is_none(), "{:?} is offered twice", offer.name);
    }
    let options = Options {
        adapter: Arc::new(Routed { own: adapters, servers: mcp }),
        events_poll: Duration::from_millis(config.events_poll_millis),
        icons,
    };
    let state = AppState::new(db.clone(), sealer.clone(), sign_in.clone(), options);
    services::offer(&router(state.clone()), &state.db, &offered).await?;
    state.links.start_all().await?;
    // No screen: the person's side is its log and its API (ADR 0013).
    pilot::person::tell(&state, Arc::new(pilot::person::Unseen));
    // A device of its own signs in as its person, and waits to be added in the Hub until it is (ADR 0009, ADR 0010): it returns the browser
    // to whoever fronts Tower, there being no app here. One on Tower's own network is known by that instead.
    let login = signs_in.then(|| {
        let back = format!("{}{}", config.tower_url.trim_end_matches('/'), common::link::SIGNED_IN_PATH);
        Arc::new(pilot::login::Login::new(db, sealer, sign_in, &config.tower_url, back))
    });
    let api = match &login {
        Some(login) => router(state.clone()).merge(pilot::login::routes(login.clone(), state.signals.clone())),
        None => router(state.clone()),
    };
    let kind = login.is_some().then(|| "linux".to_owned());
    link::spawn(state.clone(), api.clone(), tower, link::Device { id: device_id, kind, login, wake: None }, config.tower_url);
    calls::prune_daily(state.db.clone(), config.call_log_days);
    tracing::info!(listen = %config.listen, "pilot serving");
    // Returning drops the runtime, closing the link to Tower at once, so the replacement device links without waiting on this one.
    tokio::select! {
        served = axum::serve(listener, api).into_future() => served?,
        () = common::shutdown::requested() => {}
    }
    Ok(())
}

/// Your adapters for what they offer, and the MCP servers for every other address.
struct Routed<S> {
    own: HashMap<String, Arc<dyn Adapter>>,
    servers: S,
}

#[async_trait]
impl<S: Adapter> Adapter for Routed<S> {
    async fn open(&self, connection: &str, target: &Target) -> Result<Arc<dyn Session>, AdapterError> {
        let Some(name) = target.url.strip_prefix(OWN) else { return self.servers.open(connection, target).await };
        let adapter = self.own.get(name).with_context(|| format!("this Pilot offers no {name:?}"))?;
        adapter.open(connection, target).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// Says which it is, by failing with its name.
    struct Named(&'static str);

    #[async_trait]
    impl Adapter for Named {
        async fn open(&self, _: &str, _: &Target) -> Result<Arc<dyn Session>, AdapterError> {
            Err(AdapterError::Failed(anyhow::anyhow!(self.0)))
        }
    }

    async fn opened(routed: &Routed<Named>, url: &str) -> String {
        let target = Target { url: url.to_owned(), auth: services::Auth::None, headers: BTreeMap::new(), caller_header: None };
        routed.open("any", &target).await.err().expect("they all fail").to_string()
    }

    #[tokio::test]
    async fn an_offer_is_opened_by_its_adapter_and_every_other_address_by_the_servers() {
        let own = HashMap::from([("homelab".to_owned(), Arc::new(Named("homelab")) as Arc<dyn Adapter>)]);
        let routed = Routed { own, servers: Named("servers") };
        assert_eq!(opened(&routed, "device:homelab").await, "homelab");
        assert_eq!(opened(&routed, "http://localhost:3000/mcp").await, "servers");
        assert_eq!(opened(&routed, "device:other").await, "this Pilot offers no \"other\"");
    }
}
