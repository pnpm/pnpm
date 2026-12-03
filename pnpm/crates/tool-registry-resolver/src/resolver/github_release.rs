//! The downloads of a `gh-release:` tool.

use std::{
    collections::BTreeMap,
    sync::Arc,
};

use pnpm_github_releases::Release;
use pnpm_lockfile::PlatformAssetResolution;
use pnpm_network::ThrottledClient;
use pnpm_resolving_resolver_base::ResolveError;
use pnpm_tarball::{
    ArchiveFile,
    list_archive_files,
};
use ssri::Integrity;

use super::{
    DownloadCacheFn,
    ToolRegistryResolver,
    boxed,
    hashing,
    result,
};
use crate::{
    asset::Format,
    entry::Entry,
    error::ToolResolverError,
    platform::Target,
    release_assets::{
        MatchedAsset,
        all_targets,
        asset_with_commands,
        assets_for,
        lists_commands,
    },
    variants::{
        Download,
        archive_of,
        download,
        may_be_for,
        variants,
    },
};

/// The largest archive pnpm downloads to find a tool's program in.
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;

/// How many archives one resolver downloads at once, across all tools. Each
/// is held in memory while its files are listed.
const CONCURRENT_ARCHIVE_DOWNLOADS: usize = 2;

/// The permits to download an archive, shared by every resolution of one
/// resolver.
pub(super) struct ArchiveDownloads(tokio::sync::Semaphore);

impl Default for ArchiveDownloads {
    fn default() -> Self {
        Self(tokio::sync::Semaphore::new(CONCURRENT_ARCHIVE_DOWNLOADS))
    }
}

/// An archive's hash and files.
pub(super) type Listing = (Integrity, Vec<ArchiveFile>);

impl ToolRegistryResolver {
    /// The lockfile variants of the `gh-release:` tool `name` at `release`,
    /// whose command is `command` unless `entry` lists its commands. An
    /// archive is downloaded to find the command's program in it.
    pub(super) async fn release_asset_variants(
        &self,
        tool: (&str, &str),
        entry: &Entry,
        (release, version): (&Release, &str),
    ) -> Result<Vec<PlatformAssetResolution>, ResolveError> {
        let matched = self
            .matched_assets(tool, entry, (release, version))
            .map_err(boxed)?;
        let mut downloads = self
            .release_downloads(&matched, (tool, entry), (release, version))
            .await
            .map_err(boxed)?;
        hashing::hash_downloads(&self.http_client, self.download_cache.as_deref(), &mut downloads)
            .await
            .map_err(boxed)?;
        let variants = variants(&downloads, self.resolve_targets.as_deref());
        self.check_required(&variants, tool.0, version)?;
        if variants.is_empty() {
            let (name, version) = (tool.0.to_string(), version.to_string());
            return Err(boxed(ToolResolverError::NoDownloads { name, version }));
        }
        Ok(variants)
    }

    /// The asset of `release` for each resolved platform that has one: the
    /// asset `entry` names for the platform, or else the one its name says
    /// is built for it. A platform without one asset is left out, unless it
    /// is the host's. No asset at all is an error.
    pub(super) fn matched_assets<'a>(
        &self,
        (name, command): (&str, &str),
        entry: &Entry,
        (release, version): (&'a Release, &str),
    ) -> Result<Vec<MatchedAsset<'a>>, ToolResolverError> {
        let host = result::host();
        let tool = (entry, &tool_names(name, command)[..]);
        let mut matched = Vec::new();
        let (mut host_error, mut other_error) = (None, None);
        for found in assets_for(release, self.release_targets(), tool) {
            match found {
                Ok(asset) => matched.push(asset),
                Err((target, reason)) if may_be_for(&target, &host) => {
                    host_error = host_error.or(Some(reason));
                }
                Err((_, reason)) => other_error = other_error.or(Some(reason)),
            }
        }
        let error = host_error.or_else(|| other_error.filter(|_| matched.is_empty()));
        let (name, version) = (name.to_string(), version.to_string());
        match error {
            Some(reason) => Err(ToolResolverError::ReleaseAssets { name, version, reason }),
            None if matched.is_empty() => {
                Err(ToolResolverError::NoMatchingAssets { name, version })
            }
            None => Ok(matched),
        }
    }

    /// The download of each of `matched`, with its commands, and a hash for
    /// each archive that was downloaded to find the command's program.
    async fn release_downloads(
        &self,
        matched: &[MatchedAsset<'_>],
        ((name, command), entry): ((&str, &str), &Entry),
        (release, version): (&Release, &str),
    ) -> Result<Vec<Download>, ToolResolverError> {
        let listings = self.list_archives(matched, entry).await?;
        let mut downloads = Vec::new();
        for (target, asset, format) in matched {
            let listing = listings.get(&asset.url).map(Arc::as_ref);
            let files = listing.map(|(_, files)| files.as_slice()).unwrap_or_default();
            let asset =
                asset_with_commands((target, asset, *format), (entry, release), command, files)
                    .map_err(|reason| {
                        let (name, version) = (name.to_string(), version.to_string());
                        ToolResolverError::ReleaseAssets { name, version, reason }
                    })?;
            let mut found = download(*target, asset, release).expect("the asset is the release's");
            found.integrity = listing.map(|(integrity, _)| integrity.clone()).or(found.integrity);
            downloads.push(found);
        }
        Ok(downloads)
    }

    fn release_targets(&self) -> Vec<Target> {
        all_targets()
            .filter(|target| {
                self.resolve_targets
                    .as_deref()
                    .is_none_or(|platforms| {
                        platforms.iter().any(|platform| may_be_for(target, platform))
                    })
            })
            .collect()
    }

    /// Download each distinct archive of `matched` whose commands `entry`
    /// does not list, check it against the checksum GitHub reports, and list
    /// its files, once per resolver. The host's archive is handed to the
    /// download cache, so the install does not fetch it again.
    async fn list_archives(
        &self,
        matched: &[MatchedAsset<'_>],
        entry: &Entry,
    ) -> Result<BTreeMap<String, Arc<Listing>>, ToolResolverError> {
        let host = result::host();
        let mut archives: BTreeMap<String, Archive> = BTreeMap::new();
        for (target, asset, format) in matched {
            if matches!(format, Format::File | Format::Gz)
                || lists_commands(&target.fields_of(entry))
            {
                continue;
            }
            let archive = archives
                .entry(asset.url.clone())
                .or_insert_with(|| Archive {
                    digest: asset.digest.clone(),
                    format: *format,
                    is_for_host: false,
                });
            archive.is_for_host |= may_be_for(target, &host);
        }
        let listings = futures_util::future::try_join_all(
            archives
                .into_iter()
                .map(|(url, archive)| self.cached_listing(url, archive)),
        )
        .await?;
        Ok(listings.into_iter().collect())
    }

    async fn cached_listing(
        &self,
        url: String,
        archive: Archive,
    ) -> Result<(String, Arc<Listing>), ToolResolverError> {
        let cache = self.download_cache.as_deref().filter(|_| archive.is_for_host);
        let key = (url.clone(), archive.digest.clone());
        let listing = self.cache.archive_listings.get_or_try_init(key, || async {
            let _permit = self.cache.archive_downloads.0
                .acquire()
                .await
                .expect("the archive download semaphore is never closed");
            list_archive(&self.http_client, &url, &archive, cache).await
        })
        .await?;
        Ok((url, listing))
    }
}

struct Archive {
    /// The checksum GitHub reports, `sha256:<hex>`.
    digest: Option<String>,
    format: Format,
    is_for_host: bool,
}

async fn list_archive(
    http_client: &ThrottledClient,
    url: &str,
    archive: &Archive,
    download_cache: Option<&DownloadCacheFn>,
) -> Result<Listing, ToolResolverError> {
    let (integrity, bytes) =
        hashing::download_with_hash(http_client, url, MAX_ARCHIVE_BYTES).await?;
    let reported = archive.digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"));
    if reported.is_some_and(|hex| integrity.to_hex().1 != hex.to_ascii_lowercase()) {
        return Err(ToolResolverError::ChecksumMismatch { url: url.to_string() });
    }
    let files = list_archive_files(&bytes, archive_of(archive.format), url)
        .map_err(|error| ToolResolverError::ListArchive {
            url: url.to_string(),
            error: Arc::new(error),
        })?;
    if let Some(cache) = download_cache {
        cache(url, &integrity, bytes);
    }
    Ok((integrity, files))
}

/// The names an asset of the repository `name` may hold besides its
/// platform: the repository's and the command's.
fn tool_names<'a>(name: &'a str, command: &'a str) -> [&'a str; 2] {
    [name.rsplit('/').next().unwrap_or(name), command]
}

#[cfg(test)]
mod tests;
