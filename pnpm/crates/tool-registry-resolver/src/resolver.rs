//! The resolver of registry tools.

pub use result::RESOLVED_VIA;

use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
    },
    sync::{
        Arc,
        Mutex,
    },
};

use jiff::Timestamp;
use pnpm_github_releases::{
    GITHUB_API_URL,
    GitHubAuth,
    GithubApi,
    PAGE_SIZE,
    Release,
    SystemEnv,
};
use pnpm_lockfile::{
    LockfileResolution,
    VariationsResolution,
};
use pnpm_network::ThrottledClient;
use pnpm_resolving_resolver_base::{
    LatestInfo,
    LatestQuery,
    ReleaseToolEntry,
    ResolveError,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    Resolver,
    WantedDependency,
};
use pnpm_tool_protocol::ToolSource;
use ssri::Integrity;
use tokio::sync::OnceCell;

use crate::{
    entry::{
        Entry,
        VersionSource,
    },
    error::ToolResolverError,
    release::ReleaseError,
    select::{
        MissingReleaseTime,
        ReleaseAge,
        comparison_version,
    },
    spec::ToolSpec,
    variants::{
        downloads_for,
        variants,
    },
};
use entry_sources::EntrySources;
use variant_refresh::VariantRefresh;

mod entry_sources;
mod github_release;
mod github_source;
mod hashing;
mod pick;
mod releases;
mod result;
mod variant_refresh;

/// Where the registry's files are read from: `<url>/<revision>/pkgs/...`.
pub const REGISTRY_URL: &str = "https://raw.githubusercontent.com/aquaproj/aqua-registry";

/// The repository whose releases are the registry's revisions.
const REGISTRY_REPOSITORY: &str = "aquaproj/aqua-registry";

/// How many pages of a repository's releases are searched.
const MAX_PAGES: usize = 5;

pub(super) type DownloadCacheFn = dyn Fn(&str, &Integrity, Vec<u8>) + Send + Sync;
type DownloadCache = Arc<DownloadCacheFn>;

#[derive(Default, Clone)]
struct PlatformTargets {
    resolve: Option<Vec<crate::PlatformSelector>>,
    required: Vec<crate::PlatformSelector>,
}

/// Resolves `<alias>@aqua:<name>@<selector>`, where `<name>` is a tool of
/// the registry, and `<alias>@gh-release:<owner>/<repo>@<selector>`.
#[derive(Clone)]
pub struct ToolRegistryResolver {
    http_client: Arc<ThrottledClient>,
    github: github_source::GithubSource,
    entry_sources: EntrySources,
    download_cache: Option<DownloadCache>,
    cache: Arc<ToolRegistryCache>,
    platforms: PlatformTargets,
    refresh: VariantRefresh,
    missing_release_time: MissingReleaseTime,
}

#[derive(Default)]
struct ToolRegistryCache {
    /// The registry revision this resolver reads, chosen once.
    registry_revision: OnceCell<String>,
    entries: CacheMap<String, Entry>,
    release_pages: CacheMap<(VersionSource, String, usize), Vec<Release>>,
    releases_by_tag: CacheMap<(VersionSource, String, String), Option<Release>>,
    /// The hash and files of each `gh-release:` archive, by URL and the
    /// checksum GitHub reports for it.
    archive_listings: CacheMap<(String, Option<String>), github_release::Listing>,
    archive_downloads: github_release::ArchiveDownloads,
}

struct CacheMap<Key, Value>(Mutex<HashMap<Key, Arc<OnceCell<Arc<Value>>>>>);

impl<Key, Value> Default for CacheMap<Key, Value> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

impl<Key: Eq + std::hash::Hash + Send + Sync, Value: Send + Sync> CacheMap<Key, Value> {
    async fn get_or_try_init<Error, Fut>(
        &self,
        key: Key,
        init: impl FnOnce() -> Fut + Send,
    ) -> Result<Arc<Value>, Error>
    where
        Fut: std::future::Future<Output = Result<Value, Error>> + Send,
    {
        let cell = {
            let mut map = self.0.lock().expect("tool registry cache lock poisoned");
            Arc::clone(map.entry(key).or_default())
        };
        cell.get_or_try_init(|| async move { init().await.map(Arc::new) }).await
            .map(Arc::clone)
    }
}

impl ToolRegistryResolver {
    /// `auth` says whether a GitHub token from the environment may
    /// be sent to GitHub's API.
    #[must_use]
    pub fn new(http_client: Arc<ThrottledClient>, auth: GitHubAuth) -> Self {
        Self {
            refresh: VariantRefresh::default(),
            platforms: PlatformTargets::default(),
            http_client,
            github: github_source::GithubSource {
                api: GithubApi::new::<SystemEnv>(GITHUB_API_URL, auth),
                mirror: None,
            },
            entry_sources: EntrySources {
                registry_url: REGISTRY_URL.to_string(),
                release_tools: Arc::default(),
            },
            download_cache: None,
            cache: Arc::default(),
            missing_release_time: MissingReleaseTime::Allow,
        }
    }

    /// How `minimumReleaseAge` treats a tool version without a publication time,
    /// such as a tag from `version_source: github_tag`.
    #[must_use]
    pub fn with_missing_release_time(mut self, policy: MissingReleaseTime) -> Self {
        self.missing_release_time = policy;
        self
    }

    pub(super) fn release_age(&self, cutoff: Option<Timestamp>) -> ReleaseAge {
        match cutoff {
            Some(cutoff) => {
                ReleaseAge::PublishedBy { cutoff, missing_time: self.missing_release_time }
            }
            None => ReleaseAge::Any,
        }
    }

    /// Read a `gh-release:` tool's downloads and commands from the entry
    /// `entries` has for its repository.
    #[must_use]
    pub fn with_release_tools(mut self, entries: BTreeMap<String, ReleaseToolEntry>) -> Self {
        self.entry_sources.release_tools = Arc::new(entries);
        self
    }

    /// Resolve again the downloads of the locked `gh-release:` tools of
    /// `repositories`, which keep their version.
    #[must_use]
    pub fn with_changed_release_tools(mut self, repositories: BTreeSet<String>) -> Self {
        self.refresh.release_tools = Arc::new(repositories);
        self
    }

    #[must_use]
    pub fn with_platforms(
        mut self,
        resolve: Option<Vec<crate::PlatformSelector>>,
        required: Vec<crate::PlatformSelector>,
    ) -> Self {
        self.platforms = PlatformTargets { resolve, required };
        self
    }

    /// Refresh the downloads of a locked version after lockfile coverage changes.
    #[must_use]
    pub fn with_variant_refresh(mut self, refresh: bool) -> Self {
        self.refresh.every_tool = refresh;
        self
    }

    /// Read releases and the registry from other addresses. No credential
    /// is sent to them.
    #[must_use]
    pub fn with_sources(mut self, github_api_url: &str, registry_url: &str) -> Self {
        self.github.api = GithubApi::new::<SystemEnv>(github_api_url, GitHubAuth::Anonymous);
        self.entry_sources.registry_url = registry_url.trim_end_matches('/').to_string();
        self
    }

    /// Forward downloaded binary bytes to `cache` after computing their integrity.
    #[must_use]
    pub fn with_download_cache(
        mut self,
        cache: impl Fn(&str, &Integrity, Vec<u8>) + Send + Sync + 'static,
    ) -> Self {
        self.download_cache = Some(Arc::new(cache));
        self
    }
}

impl Resolver for ToolRegistryResolver {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        Box::pin(self.resolve_impl(wanted_dependency, opts))
    }

    fn resolve_latest<'a>(
        &'a self,
        query: &'a LatestQuery,
        opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(self.resolve_latest_impl(query, opts))
    }
}

fn boxed(error: ToolResolverError) -> ResolveError {
    Box::new(error)
}

impl ToolRegistryResolver {
    async fn resolve_impl(
        &self,
        wanted_dependency: &WantedDependency,
        opts: &ResolveOptions,
    ) -> Result<Option<ResolveResult>, ResolveError> {
        let Some(spec) = requested_tool(wanted_dependency) else {
            return Ok(None);
        };
        let locked = opts.refresh.kept_runtime();
        if !self.refresh.covers(&spec)
            && let Some((current, version)) = locked
        {
            if let LockfileResolution::Variations(variants) = &current.resolution {
                self.check_required(&variants.variants, spec.name, version)?;
            }
            let kept = result::Resolved { version, resolution: current.resolution.clone() };
            return Ok(Some(kept.into_result(wanted_dependency, opts, &spec, None)));
        }
        let cutoff = opts.policy.published_by;
        let entry = self.entry(&spec, cutoff).await?;
        let (mut release, version) =
            self.pick_release(spec, &entry, locked, opts.refresh.update, cutoff).await?;
        let variants = if opts.specifier.calc_specifier {
            Vec::new()
        } else {
            let source = entry.version_source();
            let entry = versioned(&entry, &spec, &release)?;
            self.hydrate_release_assets(
                source,
                &entry,
                &mut release,
                self.platforms.resolve.as_deref(),
            )
            .await
            .map_err(boxed)?;
            self.variants_of(wanted_dependency, (&spec, &entry), (&release, &version)).await?
        };
        let resolved = result::Resolved {
            version: &version,
            resolution: LockfileResolution::Variations(VariationsResolution { variants }),
        };
        Ok(Some(resolved.into_result(wanted_dependency, opts, &spec, Some(&release))))
    }

    /// The lockfile variants of the tool `spec` at `release`. `entry` holds
    /// the fields of the release's version.
    async fn variants_of(
        &self,
        wanted_dependency: &WantedDependency,
        (spec, entry): (&ToolSpec<'_>, &Entry),
        release: (&Release, &str),
    ) -> Result<Vec<pnpm_lockfile::PlatformAssetResolution>, ResolveError> {
        match spec.source {
            ToolSource::Aqua => self.variants(spec, entry, release).await,
            ToolSource::GitHubRelease => {
                let command = result::package_name(spec, wanted_dependency);
                self.release_asset_variants((spec.name, command), entry, release).await
            }
        }
    }

    async fn resolve_latest_impl(
        &self,
        query: &LatestQuery,
        opts: &ResolveOptions,
    ) -> Result<Option<LatestInfo>, ResolveError> {
        let Some(spec) = requested_tool(&query.wanted_dependency) else {
            return Ok(None);
        };
        let selector = if query.compatible { spec.selector } else { "latest" };
        let spec = ToolSpec { selector, ..spec };
        let cutoff = opts.policy.published_by;
        let entry = self.entry(&spec, cutoff).await?;
        let latest = match self.release(&spec, &entry, cutoff).await {
            Ok((_, version)) => Some(version),
            Err(
                ToolResolverError::NoMatchingVersion { .. }
                | ToolResolverError::NoMatureMatchingVersion { .. }
                | ToolResolverError::MissingReleaseTime { .. },
            ) => None,
            Err(error) => return Err(boxed(error)),
        };
        Ok(Some(LatestInfo {
            latest_manifest: latest.map(|version| {
                Arc::new(serde_json::json!({"name": spec.short_name(), "version": version}))
            }),
            published_at: None,
        }))
    }

    /// The registry's entry of the tool, at the revision this resolver reads.
    /// A `gh-release:` tool has no entry, so it gets one that reads every
    /// release of its repository.
    async fn entry(
        &self,
        spec: &ToolSpec<'_>,
        cutoff: Option<Timestamp>,
    ) -> Result<Arc<Entry>, ResolveError> {
        if spec.source == ToolSource::GitHubRelease {
            return Ok(Arc::new(self.entry_sources.of_repository(spec.name)));
        }
        let revision =
            self.cache.registry_revision.get_or_try_init(|| self.newest_registry_revision(cutoff))
                .await?;
        let url = self.entry_sources.registry_file(revision, spec.name);
        let name = spec.name;
        self.cache.entries.get_or_try_init(url.clone(), || async move {
            let yaml = self.github.api
                .get(&self.http_client, &url)
                .await
                .map_err(ReleaseError::from)
                .map_err(ToolResolverError::Release)
                .map_err(boxed)?;
            Entry::parse(&yaml)
                .map_err(|reason| {
                    boxed(ToolResolverError::Entry { name: name.to_string(), reason })
                })
        })
        .await
    }

    /// The newest release of the registry that was published by `cutoff`, so
    /// that a change to the registry waits as long as a new version of a
    /// package does.
    async fn newest_registry_revision(
        &self,
        cutoff: Option<Timestamp>,
    ) -> Result<String, ResolveError> {
        let is_allowed = |release: &&Release| match cutoff {
            Some(cutoff) => release
                .published_time()
                .is_some_and(|published_at| published_at <= cutoff),
            None => true,
        };
        for page in 1..=MAX_PAGES {
            let releases = self.releases_page(REGISTRY_REPOSITORY, page).await.map_err(boxed)?;
            if let Some(release) = releases.iter().find(is_allowed) {
                return Ok(release.tag.clone());
            }
            if releases.len() < PAGE_SIZE {
                break;
            }
        }
        Err(boxed(ToolResolverError::NoRegistryRevision))
    }

    /// The lockfile variants of `release`, with a hash for each. `entry` holds
    /// the fields of the release's version.
    async fn variants(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (release, version): (&Release, &str),
    ) -> Result<Vec<pnpm_lockfile::PlatformAssetResolution>, ResolveError> {
        let name = spec.name.to_string();
        let mut downloads =
            downloads_for(entry, release, &result::host(), self.platforms.resolve.as_deref())
                .map_err(|reason| {
                    let version = version.to_string();
                    boxed(ToolResolverError::NotInstallable { name: name.clone(), version, reason })
                })?;
        hashing::hash_downloads(self.downloader(), self.download_cache.as_deref(), &mut downloads)
            .await
            .map_err(boxed)?;
        let variants = variants(&downloads, self.platforms.resolve.as_deref());
        self.check_required(&variants, &name, version)?;
        if variants.is_empty() {
            let version = version.to_string();
            return Err(boxed(ToolResolverError::NoDownloads { name, version }));
        }
        Ok(variants)
    }
}

impl ToolRegistryResolver {
    fn check_required(
        &self,
        variants: &[pnpm_lockfile::PlatformAssetResolution],
        name: &str,
        version: &str,
    ) -> Result<(), ResolveError> {
        if let Some(target) = self.platforms.required
            .iter()
            .find(|target| pnpm_lockfile::select_platform_variant(variants, target).is_none())
        {
            let suffix = target.libc
                .as_deref()
                .map(|libc| format!("-{libc}"))
                .unwrap_or_default();
            return Err(boxed(ToolResolverError::MissingRequiredTarget {
                name: name.to_string(),
                version: version.to_string(),
                target: format!("{}-{}{suffix}", target.os, target.cpu),
            }));
        }
        Ok(())
    }

    /// The version `spec` selects, with a download for at least one resolved
    /// platform. `alias` is the name the tool is added under.
    pub async fn selected_version(
        &self,
        spec: &ToolSpec<'_>,
        alias: Option<&str>,
        cutoff: Option<Timestamp>,
    ) -> Result<String, ResolveError> {
        let entry = self.entry(spec, cutoff).await?;
        let (mut release, version) = self.release(spec, &entry, cutoff).await.map_err(boxed)?;
        let source = entry.version_source();
        let entry = versioned(&entry, spec, &release)?;
        self.hydrate_release_assets(
            source,
            &entry,
            &mut release,
            self.platforms.resolve.as_deref(),
        )
        .await
        .map_err(boxed)?;
        let selected = if comparison_version(&version).is_some() {
            version.clone()
        } else {
            release.tag.clone()
        };
        if spec.source == ToolSource::GitHubRelease {
            let tool = (spec.name, alias.unwrap_or_else(|| spec.short_name()));
            self.matched_assets(tool, &entry, (&release, &version))
                .map_err(boxed)?;
            return Ok(selected);
        }
        let downloads =
            downloads_for(&entry, &release, &result::host(), self.platforms.resolve.as_deref())
                .map_err(|reason| {
                    let (name, version) = (spec.name.to_string(), version.clone());
                    boxed(ToolResolverError::NotInstallable { name, version, reason })
                })?;
        if downloads.is_empty() {
            self.check_required(&[], spec.name, &version)?;
            let name = spec.name.to_string();
            return Err(boxed(ToolResolverError::NoDownloads { name, version }));
        }
        Ok(selected)
    }
}

/// The fields of `entry` that apply to the version of `release`.
fn versioned(entry: &Entry, spec: &ToolSpec<'_>, release: &Release) -> Result<Entry, ResolveError> {
    entry
        .for_version(&release.tag)
        .map_err(|reason| boxed(ToolResolverError::Entry { name: spec.name.to_string(), reason }))
}

fn requested_tool(wanted_dependency: &WantedDependency) -> Option<ToolSpec<'_>> {
    ToolSpec::parse(wanted_dependency.bare_specifier.as_deref()?)
}

#[cfg(test)]
mod tests;
