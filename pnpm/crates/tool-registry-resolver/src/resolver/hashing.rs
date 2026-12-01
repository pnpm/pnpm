//! Hashing a download that the release reports no digest for.

use std::{
    collections::BTreeMap,
    sync::Arc,
};

use pnpm_network::ThrottledClient;
use ssri::{
    Algorithm,
    Integrity,
    IntegrityOpts,
};

use crate::{
    error::ToolResolverError,
    variants::Download,
};

/// Hash each distinct download that has no published digest.
pub(super) async fn hash_downloads(
    http_client: &ThrottledClient,
    downloads: &mut [Download],
) -> Result<(), ToolResolverError> {
    let mut urls = BTreeMap::new();
    for download in downloads.iter().filter(|download| download.integrity.is_none()) {
        let optional_url = matches!(download.asset.source, crate::asset::Source::Url(_));
        *urls.entry(download.url.clone()).or_insert(true) &= optional_url;
    }
    let results = futures_util::future::try_join_all(
        urls.into_iter()
            .map(|(url, optional)| async move {
                let digest = match hash(http_client, &url).await {
                    Err(ToolResolverError::Download { error, .. })
                        if optional && error.status() == Some(reqwest::StatusCode::NOT_FOUND) =>
                    {
                        None
                    }
                    result => Some(result?),
                };
                Ok::<_, ToolResolverError>((url, digest))
            }),
    )
    .await?;
    let digests: BTreeMap<_, _> = results.into_iter().collect();
    for download in downloads.iter_mut().filter(|download| download.integrity.is_none()) {
        download.integrity = digests
            .get(&download.url)
            .cloned()
            .flatten();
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
