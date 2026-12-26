use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::Context;
use tower_hub::{
    MIGRATOR, Tower,
    auth::{Auth, CallerIdentity},
    clerk::Clerk,
    config::Config,
    events, key,
    kubernetes::Kubernetes,
    peer::Tailscale,
    router,
};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().json().with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let config = Config::from_env().context("reading TOWER_* settings")?;
    let db = sqlx::PgPool::connect(&config.database_url).await.context("connecting to Postgres")?;
    MIGRATOR.run(&db).await.context("migrating")?;

    let key = key::load(&db).await.context("Tower's own key")?;
    let mut tower = Tower::new(db.clone(), key);
    tower.remember().await.context("the devices that sleep")?;
    match config.tailscale_socket {
        Some(socket) => tower.peers = Some(Arc::new(Tailscale { socket })),
        None => tracing::warn!("no peer identity: device ids are not bound to their nodes"),
    }
    match config.clerk_issuer {
        Some(issuer) => {
            let accepts =
                config.clerk_accepts.filter(|a| !a.is_empty()).context("TOWER_CLERK_ACCEPTS is required with TOWER_CLERK_ISSUER")?;
            let mut identities: Vec<Arc<dyn CallerIdentity>> = vec![Arc::new(Clerk::new(&issuer, accepts.clone(), config.clerk_audience)?)];
            if let Some(audience) = config.clerk_device_audience.filter(|a| !a.is_empty()) {
                tower.logins = Some(Arc::new(Clerk::new(&issuer, accepts.clone(), Some(audience))?));
            }
            let workloads: Vec<String> = config.kubernetes_accepts.split(',').filter(|w| !w.is_empty()).map(Into::into).collect();
            if !workloads.is_empty() {
                identities.push(Arc::new(Kubernetes::in_cluster(workloads, accepts)?));
            }
            tower.auth = Some(Auth { identities, enforce: config.auth_enforce });
        }
        None => tracing::warn!("no caller identity: whoever reaches Tower is served"),
    }
    // A session ends when its time is up, also when its device is gone and cannot say so (ADR 0007 decision 3).
    let sweeping = tower.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(30));
        loop {
            every.tick().await;
            if let Err(e) = sweeping.end_ran_out().await {
                tracing::error!(error = %e, "ending the sessions whose time ran out");
            }
        }
    });
    let days = config.event_retention_days;
    tokio::spawn(async move {
        let mut daily = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
        loop {
            daily.tick().await;
            if let Err(e) = events::prune(&db, days).await {
                tracing::error!(error = %e, "pruning the event log");
            }
        }
    });
    let listener = tokio::net::TcpListener::bind(config.listen).await.with_context(|| format!("listening on {}", config.listen))?;
    tracing::info!(listen = %config.listen, "tower serving");
    // Not a graceful shutdown: event streams and MCP sessions never finish by themselves. Returning drops the runtime, which closes every
    // link at once, so devices relink to the replacement without waiting on this one.
    tokio::select! {
        served = axum::serve(listener, router(tower).into_make_service_with_connect_info::<SocketAddr>()).into_future() => served?,
        () = common::shutdown::requested() => {}
    }
    Ok(())
}
