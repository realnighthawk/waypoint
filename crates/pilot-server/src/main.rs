//! Pilot's server flavour: the core with the MCP upstream adapter, set up from `PILOT_*` environment variables.

mod config;

use std::{sync::Arc, time::Duration};

use adapter_mcp::McpAdapter;
use anyhow::Context;
use common::contract::check_connection_name;
use config::Config;
use pilot::{
    api::{AppState, Options, router},
    calls, link,
    oauth::SignIn,
    secrets::Sealer,
    store,
};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().json().with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let config = Config::from_env().context("reading PILOT_* settings")?;
    check_connection_name(&config.device_id).context("PILOT_DEVICE_ID")?;
    let sealer = Sealer::from_base64(&config.secret_key)?;
    let db = store::open(&config.database_path).await.context("PILOT_DATABASE_PATH")?;

    let listener = tokio::net::TcpListener::bind(config.listen).await.with_context(|| format!("listening on {}", config.listen))?;
    let icons = config.icons().context("the icon store (PILOT_ICONS_*)")?;
    let tower = config.tower_client().context("the client for Tower (PILOT_TOWER_PROXY)")?;
    let sign_in = Arc::new(SignIn::new(db.clone(), sealer.clone(), config.base_url));
    let mcp = McpAdapter::new(sign_in.clone(), Duration::from_secs(config.caller_session_idle_secs));
    let options = Options { adapter: Arc::new(mcp), events_poll: Duration::from_millis(config.events_poll_millis), icons };
    let state = AppState::new(db, sealer, sign_in, options);
    state.links.start_all().await?;
    link::spawn(
        state.clone(),
        router(state.clone()),
        tower,
        link::Device { id: config.device_id, kind: None, login: None, wake: None },
        config.tower_url,
    );
    calls::prune_daily(state.db.clone(), config.call_log_days);
    tracing::info!(listen = %config.listen, "pilot serving");
    // Returning drops the runtime, closing the link to Tower at once, so the replacement device links without waiting on this one.
    tokio::select! {
        served = axum::serve(listener, router(state)).into_future() => served?,
        () = common::shutdown::requested() => {}
    }
    Ok(())
}
