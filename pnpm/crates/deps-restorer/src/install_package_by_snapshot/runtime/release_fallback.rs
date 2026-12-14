//! Downloading a release file by its storage address when its own address
//! is unavailable.

use super::{
    InstallPackageBySnapshotError,
    archive_filter_for,
    fetch_binary_resolution_to_cas,
};
use pnpm_github_releases::ReleaseDownloadFallback;
use pnpm_lockfile::{
    BinaryResolution,
    PackageKey,
};
use pnpm_network::{
    ThrottledClient,
    redact_url_for_display,
};
use pnpm_reporter::Reporter;
use pnpm_tarball::{
    IngestTarballToStore,
    MemCache,
    TarballError,
};

/// [`fetch_binary_resolution_to_cas`], with a second attempt through
/// `release_fallback` when the address of `binary` is unavailable and
/// `release_fallback` knows another one. The second download is verified
/// against the same integrity. When it fails too, the error is the one of
/// the address the lockfile names.
pub(crate) async fn fetch_binary_with_release_fallback<Reporter: self::Reporter>(
    binary: &BinaryResolution,
    download: &IngestTarballToStore<'_>,
    package_key: &PackageKey,
    mem_cache: Option<&MemCache>,
    release_fallback: impl FnOnce() -> ReleaseDownloadFallback,
) -> Result<pnpm_fs::CasPaths, InstallPackageBySnapshotError> {
    let filter = archive_filter_for(package_key);
    let fetched = fetch_binary_resolution_to_cas::<Reporter>(
        binary,
        download,
        package_key,
        filter.clone(),
        mem_cache,
    )
    .await;
    let error = match fetched {
        Ok(paths) => return Ok(paths),
        Err(error) => error,
    };
    let Some(status) = unavailable_status(&error) else { return Err(error) };
    let http_client = download.fetching.http_client;
    let Some(storage_url) = storage_url(&release_fallback(), http_client, &binary.url).await else {
        return Err(error);
    };
    pnpm_reporter::emit_global_warning::<Reporter>(&format!(
        "{} responded with {status}. Downloading the file through the GitHub API.",
        redact_url_for_display(&binary.url),
    ));
    let from_storage = BinaryResolution { url: storage_url, ..binary.clone() };
    fetch_binary_resolution_to_cas::<Reporter>(&from_storage, download, package_key, filter, None)
        .await
        .map_err(|storage_error| {
            tracing::warn!(
                target: "pnpm::download",
                package_url = %redact_url_for_display(&binary.url),
                %storage_error,
                "The download through the GitHub API failed",
            );
            error
        })
}

/// [`ReleaseDownloadFallback::storage_url`], with a failure logged as no address.
async fn storage_url(
    release_fallback: &ReleaseDownloadFallback,
    http_client: &ThrottledClient,
    url: &str,
) -> Option<String> {
    release_fallback
        .storage_url(http_client, url)
        .await
        .unwrap_or_else(|api_error| {
            tracing::warn!(
                target: "pnpm::download",
                package_url = %redact_url_for_display(url),
                %api_error,
                "The GitHub API gave no other address for the release file",
            );
            None
        })
}

/// The status of a download that failed because its server was unavailable
/// for every attempt, which another address may not be.
fn unavailable_status(error: &InstallPackageBySnapshotError) -> Option<u16> {
    let InstallPackageBySnapshotError::DownloadTarball(TarballError::HttpStatus(http)) = error
    else {
        return None;
    };
    matches!(http.status, 408 | 429 | 500..=599).then_some(http.status)
}
