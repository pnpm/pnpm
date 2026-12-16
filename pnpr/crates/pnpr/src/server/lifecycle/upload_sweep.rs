use crate::Config;
use pnpr_package_name::Ecosystem;
use pnpr_storage::Storage;

/// Reclaim blob uploads abandoned before an unclean shutdown, and any left
/// by a client that never came back, now and then every hour while the server
/// runs. Only image pushes create these, so this is a no-op for a registry
/// serving no hosted image ecosystem.
pub(super) async fn sweep_abandoned_uploads(config: &Config) -> pnpr_error::Result<()> {
    let mut namespaces: Vec<String> = config.routing.hosted
        .iter()
        .filter(|(name, _)| config.routing.registries.ecosystem(name) == Some(Ecosystem::Oci))
        .map(|(_, hosted)| hosted.namespace.clone())
        .collect();
    if namespaces.is_empty() {
        return Ok(());
    }
    let storage = Storage::from_config(&config.storage)?;
    namespaces.sort_unstable();
    namespaces.dedup();
    sweep_uploads_in(&storage, &namespaces).await?;
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_hours(1));
        interval.tick().await;
        loop {
            interval.tick().await;
            if let Err(err) = sweep_uploads_in(&storage, &namespaces).await {
                tracing::warn!(error = %err, "sweeping abandoned blob uploads failed");
            }
        }
    });
    Ok(())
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
