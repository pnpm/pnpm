//! Hashing a download that the release reports no digest for.

use std::{
    collections::BTreeMap,
    sync::Arc,
};

use pnpm_github_releases::GithubMirror;
use pnpm_network::{
    ThrottledClient,
    ThrottledClientGuard,
};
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

/// The client downloads go through, and the mirror a release download is
/// read from instead of github.com.
#[derive(Clone, Copy)]
pub(super) struct Downloader<'a> {
    pub(super) client: &'a ThrottledClient,
    pub(super) mirror: Option<&'a GithubMirror>,
}

impl<'a> Downloader<'a> {
    /// Where `url` is read from, which is also the key a retained download is
    /// cached under, since the installer reads the same address.
    pub(super) fn source_url<'url>(&self, url: &'url str) -> std::borrow::Cow<'url, str> {
        match self.mirror {
            Some(mirror) => mirror.download_url(url),
            None => std::borrow::Cow::Borrowed(url),
        }
    }

    /// A successful response for `url`, sent the mirror's credential, with
    /// the guard to hold until its body is read.
    async fn get(
        &self,
        url: &str,
    ) -> Result<(ThrottledClientGuard<'a>, reqwest::Response), reqwest::Error> {
        let client = self.client.acquire_for_url(url).await?;
        let mut request = client.get(url);
        if let Some(authorization) = self.mirror.and_then(|mirror| mirror.authorization(url)) {
            request = request.header("authorization", authorization);
        }
        let response = request.send().await?.error_for_status()?;
        Ok((client, response))
    }
}

#[derive(Clone, Copy)]
struct DistinctDownload {
    optional: bool,
    is_host: bool,
}

/// Hash each distinct download that has no published digest.
pub(super) async fn hash_downloads(
    downloader: Downloader<'_>,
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
        entry.is_host |= download.is_for(&host);
    }
    let results = futures_util::future::try_join_all(
        urls.into_iter()
            .map(|(url, DistinctDownload { optional, is_host })| {
                hash_distinct_download(
                    downloader,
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
    downloader: Downloader<'_>,
    download_cache: Option<&super::DownloadCacheFn>,
    url: String,
    optional: bool,
) -> Result<(String, Option<Integrity>), ToolResolverError> {
    let digest =
        match hash_with_limit(downloader, download_cache, &url, MAX_CACHED_DOWNLOAD_BYTES).await {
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
    downloader: Downloader<'_>,
    download_cache: Option<&super::DownloadCacheFn>,
    url: &str,
    max_cached_bytes: usize,
) -> Result<Integrity, ToolResolverError> {
    let retention = match download_cache {
        Some(_) => Retention::IfAtMost(max_cached_bytes),
        None => Retention::Nothing,
    };
    let url = downloader.source_url(url);
    let (integrity, bytes) = read_hashed(downloader, &url, retention).await?;
    if let (Some(cache), Some(bytes)) = (download_cache, bytes) {
        cache(&url, &integrity, bytes);
    }
    Ok(integrity)
}

/// The file at `url` and its hash. Reading stops with an error once the file
/// is larger than `max_bytes`.
pub(super) async fn download_with_hash(
    downloader: Downloader<'_>,
    url: &str,
    max_bytes: usize,
) -> Result<(Integrity, Vec<u8>), ToolResolverError> {
    let url = downloader.source_url(url);
    let (integrity, bytes) = read_hashed(downloader, &url, Retention::All(max_bytes)).await?;
    Ok((integrity, bytes.unwrap_or_default()))
}

/// Which bytes of a download [`read_hashed`] keeps.
#[derive(Clone, Copy)]
enum Retention {
    Nothing,
    /// The whole file when it is no larger than the limit. A larger file is
    /// still read to its end and hashed.
    IfAtMost(usize),
    /// The whole file. A file larger than the limit is an error.
    All(usize),
}

/// The hash of the file at `url`, with the bytes `retention` keeps.
async fn read_hashed(
    downloader: Downloader<'_>,
    url: &str,
    retention: Retention,
) -> Result<(Integrity, Option<Vec<u8>>), ToolResolverError> {
    let failed =
        |error| ToolResolverError::Download { url: url.to_string(), error: Arc::new(error) };
    let (_client, mut response) = downloader.get(url).await.map_err(failed)?;
    let mut hasher = IntegrityOpts::new().algorithm(Algorithm::Sha256);
    let mut bytes = (!matches!(retention, Retention::Nothing)).then(Vec::new);
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        hasher.input(&chunk);
        let Some(buffer) = &mut bytes else {
            continue;
        };
        match retention {
            Retention::IfAtMost(max) | Retention::All(max)
                if buffer.len().saturating_add(chunk.len()) <= max =>
            {
                buffer.extend_from_slice(&chunk);
            }
            Retention::All(max_bytes) => {
                return Err(ToolResolverError::ArchiveTooLarge { url: url.to_string(), max_bytes });
            }
            Retention::IfAtMost(_) | Retention::Nothing => bytes = None,
        }
    }
    Ok((hasher.result(), bytes))
}
