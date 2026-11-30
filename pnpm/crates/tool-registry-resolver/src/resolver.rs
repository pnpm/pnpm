//! The resolver of registry tools.

pub use result::RESOLVED_VIA;

use std::sync::Arc;

use jiff::Timestamp;
use pnpm_lockfile::{
    LockfileResolution,
    VariationsResolution,
};
use pnpm_network::ThrottledClient;
use pnpm_resolving_resolver_base::{
    LatestInfo,
    LatestQuery,
    ResolveError,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    Resolver,
    WantedDependency,
};
use tokio::sync::OnceCell;

use crate::{
    entry::Entry,
    error::ToolResolverError,
    release::{
        GITHUB_API_URL,
        GithubApi,
        PAGE_SIZE,
        Release,
    },
    select::{
        candidates,
        select,
    },
    spec::ToolSpec,
    variants::{
        downloads,
        variants,
    },
};

mod hashing;
mod result;

/// Where the registry's files are read from: `<url>/<revision>/pkgs/...`.
pub const REGISTRY_URL: &str = "https://raw.githubusercontent.com/aquaproj/aqua-registry";

/// The repository whose releases are the registry's revisions.
const REGISTRY_REPOSITORY: &str = "aquaproj/aqua-registry";

/// How many pages of a tool's releases are searched for a selector.
const MAX_PAGES: usize = 5;

/// Resolves `<alias>@tool:<name>@<selector>`, where `<name>` is a tool of
/// the registry.
pub struct ToolRegistryResolver {
    http_client: Arc<ThrottledClient>,
    github: GithubApi,
    registry_url: String,
    /// The registry revision this resolver reads, chosen once.
    registry_revision: OnceCell<String>,
}

impl ToolRegistryResolver {
    /// `authenticate` says whether a GitHub token from the environment may
    /// be sent to GitHub's API.
    #[must_use]
    pub fn new(http_client: Arc<ThrottledClient>, authenticate: bool) -> Self {
        Self {
            http_client,
            github: GithubApi::new(GITHUB_API_URL, authenticate),
            registry_url: REGISTRY_URL.to_string(),
            registry_revision: OnceCell::new(),
        }
    }

    /// Read releases and the registry from other addresses. No credential
    /// is sent to them.
    #[must_use]
    pub fn with_sources(mut self, github_api_url: &str, registry_url: &str) -> Self {
        self.github = GithubApi::new(github_api_url, false);
        self.registry_url = registry_url.trim_end_matches('/').to_string();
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
        if let Some((current, version)) = opts.refresh.kept_runtime() {
            let kept = result::Resolved { version, resolution: current.resolution.clone() };
            return Ok(Some(kept.into_result(wanted_dependency, &spec, None)));
        }
        let cutoff = opts.policy.published_by;
        let entry = self.entry(&spec, cutoff).await?;
        let (release, version) = self.release(&spec, &entry, cutoff).await?;
        let variants = if opts.specifier.calc_specifier {
            Vec::new()
        } else {
            self.variants(&spec, &entry, (&release, &version)).await?
        };
        let resolved = result::Resolved {
            version: &version,
            resolution: LockfileResolution::Variations(VariationsResolution { variants }),
        };
        let published_at = release.published_at.clone();
        Ok(Some(resolved.into_result(wanted_dependency, &spec, published_at)))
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
        let latest = self.release(&spec, &entry, cutoff).await.ok();
        Ok(Some(LatestInfo {
            latest_manifest: latest.map(|(_, version)| {
                Arc::new(serde_json::json!({"name": spec.package_name(), "version": version}))
            }),
        }))
    }

    /// The registry's entry of the tool, at the revision this resolver reads.
    async fn entry(
        &self,
        spec: &ToolSpec<'_>,
        cutoff: Option<Timestamp>,
    ) -> Result<Entry, ResolveError> {
        let revision =
            self.registry_revision.get_or_try_init(|| self.newest_registry_revision(cutoff)).await?;
        let url = format!("{}/{revision}/pkgs/{}/registry.yaml", self.registry_url, spec.name);
        let yaml = self.github
            .get(&self.http_client, &url)
            .await
            .map_err(ToolResolverError::Release)
            .map_err(boxed)?;
        Entry::parse(&yaml)
            .map_err(|reason| {
                boxed(ToolResolverError::Entry { name: spec.name.to_string(), reason })
            })
    }

    /// The newest release of the registry that was published by `cutoff`, so
    /// that a change to the registry waits as long as a new version of a
    /// package does.
    async fn newest_registry_revision(
        &self,
        cutoff: Option<Timestamp>,
    ) -> Result<String, ResolveError> {
        let releases = self.github
            .releases(&self.http_client, REGISTRY_REPOSITORY, 1)
            .await
            .map_err(ToolResolverError::Release)
            .map_err(boxed)?;
        let is_published = |release: &&Release| match (release.published_time(), cutoff) {
            (Some(published_at), Some(cutoff)) => published_at <= cutoff,
            _ => true,
        };
        let revision = releases
            .iter()
            .find(is_published)
            .or_else(|| releases.last());
        Ok(revision.map(|release| release.tag.clone()).unwrap_or_else(|| "main".to_string()))
    }

    /// The release `spec` selects and the version it is recorded as.
    async fn release(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        cutoff: Option<Timestamp>,
    ) -> Result<(Release, String), ResolveError> {
        let name = spec.name.to_string();
        let selector = if spec.selector.is_empty() { "latest" } else { spec.selector }.to_string();
        let Some(repository) = repository_of(entry) else {
            return unlisted_release(spec).map_err(boxed);
        };
        let mut too_new = None;
        for page in 1..=MAX_PAGES {
            let releases = self.github
                .releases(&self.http_client, &repository, page)
                .await
                .map_err(ToolResolverError::Release)
                .map_err(boxed)?;
            let found = candidates(entry, &releases)
                .map_err(|reason| {
                    boxed(ToolResolverError::Filter { name: name.clone(), reason })
                })?;
            let published: Vec<_> = found
                .iter()
                .filter(|candidate| candidate.is_published_by(cutoff))
                .cloned()
                .collect();
            if let Some(candidate) = select(&published, spec.selector) {
                return Ok((candidate.release.clone(), candidate.version.clone()));
            }
            too_new = too_new.or_else(|| {
                select(&found, spec.selector).map(|candidate| candidate.version.clone())
            });
            if releases.len() < PAGE_SIZE {
                break;
            }
        }
        Err(boxed(match too_new {
            Some(version) => ToolResolverError::NoMatureMatchingVersion { name, version, selector },
            None => ToolResolverError::NoMatchingVersion { name, selector },
        }))
    }

    /// The lockfile variants of `release`, with a hash for each.
    async fn variants(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (release, version): (&Release, &str),
    ) -> Result<Vec<pnpm_lockfile::PlatformAssetResolution>, ResolveError> {
        let name = spec.name.to_string();
        let entry = entry
            .for_version(&release.tag)
            .map_err(|reason| boxed(ToolResolverError::Entry { name: name.clone(), reason }))?;
        let mut downloads = downloads(&entry, release)
            .map_err(|reason| {
                let version = version.to_string();
                boxed(ToolResolverError::NotInstallable { name: name.clone(), version, reason })
            })?;
        hashing::hash_host_download(&self.http_client, &mut downloads).await.map_err(boxed)?;
        let variants = variants(&downloads);
        if variants.is_empty() {
            let version = version.to_string();
            return Err(boxed(ToolResolverError::NoDownloads { name, version }));
        }
        Ok(variants)
    }
}

/// What `pnpm add` needs to know about the version a request selects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSummary {
    pub version: String,
    /// The tool's commands on the first platform it has a download for.
    pub commands: Vec<String>,
}

impl ToolRegistryResolver {
    /// The version `spec` selects and its commands, without hashing any
    /// download. Fails for a tool pnpm cannot install.
    pub async fn summary(
        &self,
        spec: &ToolSpec<'_>,
        cutoff: Option<Timestamp>,
    ) -> Result<ToolSummary, ResolveError> {
        let name = spec.name.to_string();
        let entry = self.entry(spec, cutoff).await?;
        let (release, version) = self.release(spec, &entry, cutoff).await?;
        let entry = entry
            .for_version(&release.tag)
            .map_err(|reason| boxed(ToolResolverError::Entry { name: name.clone(), reason }))?;
        let downloads = downloads(&entry, &release)
            .map_err(|reason| {
                let version = version.clone();
                boxed(ToolResolverError::NotInstallable { name: name.clone(), version, reason })
            })?;
        let Some(first) = downloads.first() else {
            return Err(boxed(ToolResolverError::NoDownloads { name, version }));
        };
        let commands = first.asset.commands
            .keys()
            .cloned()
            .collect();
        Ok(ToolSummary { version, commands })
    }
}

/// The registry tool `wanted_dependency` asks for. A dependency named after
/// a tool pnpm resolves itself is left to that tool's resolver.
fn requested_tool(wanted_dependency: &WantedDependency) -> Option<ToolSpec<'_>> {
    let alias = wanted_dependency.alias.as_deref().unwrap_or_default();
    ToolSpec::of_dependency(alias, wanted_dependency.bare_specifier.as_deref()?)
}

/// The repository whose releases are the tool's versions.
fn repository_of(entry: &Entry) -> Option<String> {
    Some(format!("{}/{}", entry.text("repo_owner")?, entry.text("repo_name")?))
}

/// A tool without a repository has no list of versions, so its selector is
/// its version.
fn unlisted_release(spec: &ToolSpec<'_>) -> Result<(Release, String), ToolResolverError> {
    let is_exact = !spec.selector.is_empty()
        && spec.selector != "latest"
        && spec.selector
            .chars()
            .all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '+')
            });
    if !is_exact {
        return Err(ToolResolverError::VersionRequired { name: spec.name.to_string() });
    }
    let release = Release {
        tag: spec.selector.to_string(),
        published_at: None,
        prerelease: false,
        draft: false,
        assets: Vec::new(),
    };
    let version = spec.selector
        .strip_prefix('v')
        .unwrap_or(spec.selector)
        .to_string();
    Ok((release, version))
}

#[cfg(test)]
mod tests;
