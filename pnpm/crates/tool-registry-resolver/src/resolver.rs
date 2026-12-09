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
    UpdateBehavior,
    WantedDependency,
};
use pnpm_tool_protocol::ToolSource;
use ssri::Integrity;
use tokio::sync::OnceCell;

use crate::{
    entry::Entry,
    error::ToolResolverError,
    release::ReleaseError,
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
mod hashing;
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

/// Resolves `<alias>@aqua:<name>@<selector>`, where `<name>` is a tool of
/// the registry, and `<alias>@gh-release:<owner>/<repo>@<selector>`.
#[derive(Clone)]
pub struct ToolRegistryResolver {
    http_client: Arc<ThrottledClient>,
    github: GithubApi,
    entry_sources: EntrySources,
    download_cache: Option<DownloadCache>,
    cache: Arc<ToolRegistryCache>,
    resolve_targets: Option<Vec<crate::PlatformSelector>>,
    required_targets: Vec<crate::PlatformSelector>,
    refresh: VariantRefresh,
}

#[derive(Default)]
struct ToolRegistryCache {
    /// The registry revision this resolver reads, chosen once.
    registry_revision: OnceCell<String>,
    entries: CacheMap<String, Entry>,
    release_pages: CacheMap<(String, usize), Vec<Release>>,
    releases_by_tag: CacheMap<(String, String), Option<Release>>,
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
            resolve_targets: None,
            required_targets: Vec::new(),
            http_client,
            github: GithubApi::new::<SystemEnv>(GITHUB_API_URL, auth),
            entry_sources: EntrySources {
                registry_url: REGISTRY_URL.to_string(),
                release_tools: Arc::default(),
            },
            download_cache: None,
            cache: Arc::default(),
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
        self.resolve_targets = resolve;
        self.required_targets = required;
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
        self.github = GithubApi::new::<SystemEnv>(github_api_url, GitHubAuth::Anonymous);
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
        let (release, version) = self.pick_release(
            spec,
            &entry,
            locked.map(|(_, version)| version),
            opts.refresh.update,
            cutoff,
        )
        .await?;
        let variants = if opts.specifier.calc_specifier {
            Vec::new()
        } else {
            let entry = versioned(&entry, &spec, &release)?;
            self.variants_of(wanted_dependency, (&spec, &entry), (&release, &version)).await?
        };
        let resolved = result::Resolved {
            version: &version,
            resolution: LockfileResolution::Variations(VariationsResolution { variants }),
        };
        let published_at = release.published_at.clone();
        Ok(Some(resolved.into_result(wanted_dependency, opts, &spec, published_at)))
    }

    async fn pick_release(
        &self,
        spec: ToolSpec<'_>,
        entry: &Entry,
        locked_version: Option<&str>,
        update: UpdateBehavior,
        cutoff: Option<Timestamp>,
    ) -> Result<(Release, String), ResolveError> {
        if let Some(locked_version) = locked_version {
            let release_spec = ToolSpec {
                selector: locked_version
                    .rsplit('@')
                    .next()
                    .unwrap_or(locked_version),
                ..spec
            };
            return self.release(&release_spec, entry, cutoff).await.map_err(boxed);
        }
        if update == UpdateBehavior::Latest {
            return self.latest_release(spec, entry, cutoff).await.map_err(boxed);
        }
        self.release(&spec, entry, cutoff).await.map_err(boxed)
    }

    async fn latest_release(
        &self,
        spec: ToolSpec<'_>,
        entry: &Entry,
        cutoff: Option<Timestamp>,
    ) -> Result<(Release, String), ToolResolverError> {
        let latest_spec = ToolSpec { selector: "latest", ..spec };
        let latest = self.release(&latest_spec, entry, cutoff).await?;
        if !spec.selector.is_empty()
            && spec.selector != "latest"
            && let Ok(declared) = self.release(&spec, entry, cutoff).await
            && is_higher_semver(&declared.1, &latest.1)
        {
            return Ok(declared);
        }
        Ok(latest)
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
                | ToolResolverError::NoMatureMatchingVersion { .. },
            ) => None,
            Err(error) => return Err(boxed(error)),
        };
        Ok(Some(LatestInfo {
            latest_manifest: latest.map(|version| {
                Arc::new(serde_json::json!({"name": spec.short_name(), "version": version}))
            }),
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
            let yaml = self.github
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
            downloads_for(entry, release, &result::host(), self.resolve_targets.as_deref())
                .map_err(|reason| {
                    let version = version.to_string();
                    boxed(ToolResolverError::NotInstallable { name: name.clone(), version, reason })
                })?;
        hashing::hash_downloads(&self.http_client, self.download_cache.as_deref(), &mut downloads)
            .await
            .map_err(boxed)?;
        let variants = variants(&downloads, self.resolve_targets.as_deref());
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
        if let Some(target) = self.required_targets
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
        let (release, version) = self.release(spec, &entry, cutoff).await.map_err(boxed)?;
        let entry = versioned(&entry, spec, &release)?;
        if spec.source == ToolSource::GitHubRelease {
            let tool = (spec.name, alias.unwrap_or_else(|| spec.short_name()));
            self.matched_assets(tool, &entry, (&release, &version))
                .map_err(boxed)?;
            return Ok(version);
        }
        let downloads =
            downloads_for(&entry, &release, &result::host(), self.resolve_targets.as_deref())
                .map_err(|reason| {
                    let (name, version) = (spec.name.to_string(), version.clone());
                    boxed(ToolResolverError::NotInstallable { name, version, reason })
                })?;
        if downloads.is_empty() {
            self.check_required(&[], spec.name, &version)?;
            let name = spec.name.to_string();
            return Err(boxed(ToolResolverError::NoDownloads { name, version }));
        }
        Ok(version)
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

fn is_higher_semver(candidate: &str, baseline: &str) -> bool {
    let (Ok(candidate), Ok(baseline)) =
        (candidate.parse::<node_semver::Version>(), baseline.parse::<node_semver::Version>())
    else {
        return false;
    };
    candidate > baseline
}

#[cfg(test)]
mod tests;
