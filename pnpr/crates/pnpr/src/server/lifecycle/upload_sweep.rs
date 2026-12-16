use crate::Config;
use pnpr_config::RoutingConfig;
use pnpr_package_name::Ecosystem;
use pnpr_storage::Storage;
use std::sync::Arc;

/// Reclaim blob uploads abandoned before an unclean shutdown. Only image
/// pushes create these, so this is a no-op for a registry serving no hosted
/// image ecosystem. [`spawn_periodic_upload_sweep`] repeats it while the
/// server runs.
pub(super) async fn sweep_abandoned_uploads(config: &Config) -> pnpr_error::Result<()> {
    let namespaces = oci_namespaces(&config.routing);
    if namespaces.is_empty() {
        return Ok(());
    }
    sweep_uploads_in(&Storage::from_config(&config.storage)?, &namespaces).await
}

/// Sweep abandoned blob uploads every hour, in the hosted image namespaces of
/// the graph the server serves at each pass.
pub(super) fn spawn_periodic_upload_sweep(inner: &Arc<crate::server::AppInner>) {
    let inner = Arc::downgrade(inner);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_hours(1));
        interval.tick().await;
        loop {
            interval.tick().await;
            let Some(inner) = inner.upgrade() else { break };
            let namespaces = oci_namespaces(&inner.current_routing());
            if let Err(err) = sweep_uploads_in(&inner.storage, &namespaces).await {
                tracing::warn!(error = %err, "sweeping abandoned blob uploads failed");
            }
        }
    });
}

fn oci_namespaces(routing: &RoutingConfig) -> Vec<String> {
    let mut namespaces: Vec<String> = routing.hosted
        .iter()
        .filter(|(name, _)| routing.registries.ecosystem(name) == Some(Ecosystem::Oci))
        .map(|(_, hosted)| hosted.namespace.clone())
        .collect();
    namespaces.sort_unstable();
    namespaces.dedup();
    namespaces
}

async fn sweep_uploads_in(storage: &Storage, namespaces: &[String]) -> pnpr_error::Result<()> {
    for namespace in namespaces {
        let swept = storage
            .for_hosted(namespace, Ecosystem::Oci)
            .sweep_blob_uploads(pnpr_storage::upload::UPLOAD_MAX_AGE)
            .await?;
        if swept > 0 {
            tracing::info!(swept, namespace, "reclaimed abandoned blob uploads");
        }
    }
    Ok(())
}
