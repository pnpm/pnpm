//! Hashing a download that the release reports no digest for.

use std::{
    collections::BTreeSet,
    sync::Arc,
};

use pnpm_network::ThrottledClient;
use ssri::{
    Algorithm,
    Integrity,
    IntegrityOpts,
};

use super::result::host;
use crate::{
    error::ToolResolverError,
    variants::Download,
};

/// Download and hash what the host installs when it has no hash yet.
/// Another platform's download is left without one, unless it is the same
/// file: hashing it would fetch a file this machine never runs.
pub(super) async fn hash_host_download(
    http_client: &ThrottledClient,
    downloads: &mut [Download],
) -> Result<(), ToolResolverError> {
    let host = host();
    let urls: BTreeSet<String> = downloads
        .iter()
        .filter(|download| download.integrity.is_none())
        .filter(|download| download.is_for(&host))
        .map(|download| download.url.clone())
        .collect();
    for url in urls {
        let integrity = hash(http_client, &url).await?;
        for download in downloads
            .iter_mut()
            .filter(|download| download.url == url)
        {
            download.integrity = Some(integrity.clone());
        }
    }
    Ok(())
}

/// The hash of the file at `url`, read as it arrives.
async fn hash(http_client: &ThrottledClient, url: &str) -> Result<Integrity, ToolResolverError> {
    let failed =
        |error| ToolResolverError::Download { url: url.to_string(), error: Arc::new(error) };
    let client = http_client.acquire_for_url(url).await.map_err(failed)?;
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(failed)?;
    let mut hasher = IntegrityOpts::new().algorithm(Algorithm::Sha256);
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        hasher.input(&chunk);
    }
    Ok(hasher.result())
}
