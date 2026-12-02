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

/// Maximum size of a single download retained in memory for store ingestion.
/// Larger downloads still stream through the hasher and fall back to a
/// normal store fetch if needed.
const MAX_CACHED_DOWNLOAD_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
struct DistinctDownload {
    optional: bool,
    is_host: bool,
}

/// Hash each distinct download that has no published digest.
pub(super) async fn hash_downloads(
    http_client: &ThrottledClient,
    download_cache: Option<&super::DownloadCacheFn>,
    downloads: &mut [Download],
) -> Result<(), ToolResolverError> {
    let host = super::result::host();
    let mut urls: BTreeMap<String, DistinctDownload> = BTreeMap::new();
    for download in downloads.iter().filter(|download| download.integrity.is_none()) {
        let entry = urls
            .entry(download.url.clone())
            .or_insert(DistinctDownload { optional: true, is_host: false });
        entry.optional &= matches!(download.asset.source, crate::asset::Source::Url(_));
        entry.is_host |= crate::variants::is_for(&download.target, &host);
    }
    let results = futures_util::future::try_join_all(
        urls.into_iter()
            .map(|(url, DistinctDownload { optional, is_host })| {
                hash_distinct_download(
                    http_client,
                    download_cache.filter(|_| is_host),
                    url,
                    optional,
                )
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

async fn hash_distinct_download(
    http_client: &ThrottledClient,
    download_cache: Option<&super::DownloadCacheFn>,
    url: String,
    optional: bool,
) -> Result<(String, Option<Integrity>), ToolResolverError> {
    let digest =
        match hash_with_limit(http_client, download_cache, &url, MAX_CACHED_DOWNLOAD_BYTES).await {
            Err(ToolResolverError::Download { error, .. })
                if optional && error.status() == Some(reqwest::StatusCode::NOT_FOUND) =>
            {
                None
            }
            result => Some(result?),
        };
    Ok((url, digest))
}

/// The hash of the file at `url`, read as it arrives, retaining up to
/// `max_cached_bytes` for `download_cache`.
pub(super) async fn hash_with_limit(
    http_client: &ThrottledClient,
    download_cache: Option<&super::DownloadCacheFn>,
    url: &str,
    max_cached_bytes: usize,
) -> Result<Integrity, ToolResolverError> {
    let retained = download_cache.map(|_| max_cached_bytes);
    let (integrity, bytes) = read_hashed(http_client, url, retained).await?;
    if let (Some(cache), Some(bytes)) = (download_cache, bytes) {
        cache(url, &integrity, bytes);
    }
    Ok(integrity)
}

/// The file at `url` and its hash. The file may not be larger than
/// `max_bytes`.
pub(super) async fn download_with_hash(
    http_client: &ThrottledClient,
    url: &str,
    max_bytes: usize,
) -> Result<(Integrity, Vec<u8>), ToolResolverError> {
    match read_hashed(http_client, url, Some(max_bytes)).await? {
        (integrity, Some(bytes)) => Ok((integrity, bytes)),
        (_, None) => Err(ToolResolverError::ArchiveTooLarge { url: url.to_string(), max_bytes }),
    }
}

/// The hash of the file at `url`, with its bytes when it is no larger than
/// `max_retained_bytes`.
async fn read_hashed(
    http_client: &ThrottledClient,
    url: &str,
    max_retained_bytes: Option<usize>,
) -> Result<(Integrity, Option<Vec<u8>>), ToolResolverError> {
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
    let mut bytes = max_retained_bytes.map(|_| Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        hasher.input(&chunk);
        if let (Some(buffer), Some(max)) = (&mut bytes, max_retained_bytes) {
            if buffer.len().saturating_add(chunk.len()) <= max {
                buffer.extend_from_slice(&chunk);
            } else {
                bytes = None;
            }
        }
    }
    Ok((hasher.result(), bytes))
}
