//! When a service should stop. In a container it runs as PID 1, which ignores SIGTERM unless it handles it: without this, a pod being
//! replaced keeps its links open until Kubernetes kills it after the grace period, and its replacement waits that long.

/// Resolves on SIGTERM (Kubernetes stopping the pod) or Ctrl-C.
pub async fn requested() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("a SIGTERM handler");
        tokio::select! {
            _ = term.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await.expect("a Ctrl-C handler");
    tracing::info!("stopping");
}
