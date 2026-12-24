//! [`GitResolver`] wires the parser, the host probe, and the
//! ls-remote runner into a single [`Resolver`] the dispatcher can
//! compose into the default-resolver chain.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        Mutex,
    },
};

use pnpm_git_fetcher::{
    GitManifestQuery,
    read_git_manifest,
};
use pnpm_hosted_git::HostedOpts;
use pnpm_lockfile::{
    GitResolution,
    LockfileResolution,
    TarballResolution,
};
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_reporter::SilentReporter;
use pnpm_resolving_resolver_base::{
    GitResolveError,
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
use pnpm_store_dir::{
    StoreDir,
    StoreIndexWriter,
};
use pnpm_tarball::{
    FetchTarballForResolution,
    RetryOpts,
};
use tokio::sync::OnceCell;

use crate::{
    create_git_hosted_pkg_id::create_git_hosted_pkg_id,
    parse_bare_specifier::{
        HostedPackageSpec,
        parse_bare_specifier,
    },
    pinned_remote::pinned_git_config,
    resolve_ref::{
        GitCommandRunner,
        GitResolveRefError,
        resolve_ref,
    },
};

/// Boxed-future return type used by [`GitProbe`]. Same shape as the
/// rest of pacquet's async traits (see `ResolveFuture`).
pub type ProbeFuture<'a> = Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

/// Capability seam for the one network check resolution performs: an
/// anonymous HTTP HEAD of a host's archive URL.
///
/// The host-archive (tarball) shape is recorded only when this probe
/// proves the exact URL to be recorded anonymously fetchable, so a
/// recorded archive URL is valid by construction. On probe failure the
/// resolution falls back to `type: git` over the canonical HTTPS URL,
/// which every machine with access to the repo can fetch, a false
/// negative (private repo, host throttling past the retries) costs
/// archive speed on one dependency, never correctness.
pub trait GitProbe: Send + Sync {
    /// `true` when an anonymous HTTP HEAD of `url` returned 2xx.
    /// Implementations retry transient failures (429/5xx/network
    /// errors) so host throttling is not mistaken for a private
    /// repository.
    fn anonymous_head_ok<'a>(&'a self, url: &'a str) -> ProbeFuture<'a>;
}

/// Store/network handles [`GitResolver`] needs to read a git dep's
/// identity out of the package itself during resolution.
///
/// A git dep's specifier names a repo, not a package, so its package name
/// lives only in the package's own `package.json`. For a host archive,
/// integrity is computed from the fetched bytes and stored on the resolution.
/// pacquet builds the lockfile before the install/fetch pass runs, so both
/// fields have to be filled here. Mirrors the tarball resolver's
/// remote-tarball fetch, which fills the same fields for the same reason.
///
/// Two shapes, by resolution:
///
/// - a git *host*'s anonymously fetchable archive (see [`GitProbe`])
///   is downloaded and hashed;
/// - any other repo (unknown host, private hosted repo, `file:`) has
///   no usable archive endpoint, so a throwaway checkout is the
///   cheapest read.
///
/// Either way this stops at the manifest: `prepare` / `prepublish` and
/// packlist filtering stay in the install pass, so no package script
/// runs during resolution. Plain Git resolutions share their source checkout
/// with the install pass through the install-scoped source cache.
pub struct GitFetchContext {
    pub source_cache: Arc<pnpm_git_fetcher::GitSourceCache>,
    pub http_client: Arc<ThrottledClient>,
    pub store_dir: std::borrow::Cow<'static, StoreDir>,
    pub store_index_writer: Option<Arc<StoreIndexWriter>>,
    pub auth_headers: Arc<AuthHeaders>,
    pub retry_opts: RetryOpts,
    pub tar_limits: pnpm_tarball::TarLimits,
    /// Hosts that opt into `git init` + `git fetch --depth 1` instead
    /// of a full clone, for the repos with no archive endpoint. Mirrors
    /// `Config::git_shallow_hosts`.
    pub git_shallow_hosts: Vec<String>,
}

/// Git resolver entry point. Holds the production network / git
/// runners shared across every per-dep `resolve()` call; tests
/// construct one with fake runners.
///
/// `Arc` so the resolver can be cloned into the default-resolver
/// chain without forcing the runners (whose ownership lives on the
/// install dispatcher) into a single owner.
///
/// When `fetch_context` is `Some`, the package is read during
/// resolution to fill `manifest` (and `integrity`, for a host archive);
/// see [`GitFetchContext`]. `None` (unit tests, and the resolve-only
/// NAPI entry point) keeps the manifest-less shape.
///
/// Each specifier is resolved at most once per resolver: every later
/// request for it, concurrent or not, reuses that resolution. A failed
/// resolution is not kept, so the next request retries it.
pub struct GitResolver<Probe: GitProbe + 'static, Runner: GitCommandRunner + 'static> {
    probe: Arc<Probe>,
    runner: Arc<Runner>,
    fetch_context: Option<GitFetchContext>,
    resolved: Mutex<HashMap<String, Arc<OnceCell<ResolveResult>>>>,
}

impl<Probe: GitProbe + 'static, Runner: GitCommandRunner + 'static> GitResolver<Probe, Runner> {
    pub fn new(probe: Arc<Probe>, runner: Arc<Runner>) -> Self {
        Self { probe, runner, fetch_context: None, resolved: Mutex::default() }
    }

    /// Attach the store/network handles that let resolution read the
    /// package's name from its `package.json`.
    #[must_use]
    pub fn with_fetch_context(mut self, fetch_context: GitFetchContext) -> Self {
        self.fetch_context = Some(fetch_context);
        self
    }
}

impl<Probe: GitProbe + 'static, Runner: GitCommandRunner + 'static> Resolver
    for GitResolver<Probe, Runner>
{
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
        Box::pin(async move { Ok(Self::resolve_latest_impl(query, opts)) })
    }
}

impl<Probe: GitProbe + 'static, Runner: GitCommandRunner + 'static> GitResolver<Probe, Runner> {
    async fn resolve_impl(
        &self,
        wanted_dependency: &WantedDependency,
        opts: &ResolveOptions,
    ) -> Result<Option<ResolveResult>, ResolveError> {
        let Some(bare) = wanted_dependency.bare_specifier.as_deref() else { return Ok(None) };
        let Some(partial) = parse_bare_specifier(bare) else { return Ok(None) };
        if let Some(kept) = kept_locked_resolution(wanted_dependency, opts) {
            return Ok(Some(ResolveResult {
                normalized_bare_specifier: Some(partial.finalize().normalized_bare_specifier),
                ..kept
            }));
        }
        let cell = Arc::clone(
            self.resolved
                .lock()
                .expect("git resolution cache lock poisoned")
                .entry(bare.to_string())
                .or_default(),
        );
        let resolved =
            cell.get_or_try_init(|| self.resolve_spec(partial.finalize(), wanted_dependency))
                .await?;
        Ok(Some(ResolveResult { alias: wanted_dependency.alias.clone(), ..resolved.clone() }))
    }

    async fn resolve_spec(
        &self,
        spec: HostedPackageSpec,
        wanted_dependency: &WantedDependency,
    ) -> Result<ResolveResult, ResolveError> {
        let auth_headers =
            self.fetch_context.as_ref().map(|ctx| ctx.auth_headers.as_ref());
        if let Some(auth_headers) = auth_headers
            && !auth_headers.allows_fetch(&spec.fetch_spec)
        {
            return Err(Box::new(pnpm_tarball::TarballError::OffAllowlist {
                url: pnpm_network::redact_url_credentials(&spec.fetch_spec),
            }));
        }
        let probe = AllowlistedProbe { inner: self.probe.as_ref(), auth_headers };
        let mut result =
            build_resolve_result(spec, &probe, self.runner.as_ref(), wanted_dependency).await?;
        self.read_package_metadata(&mut result).await?;
        Ok(result)
    }

    /// Fill `manifest` from the package the git dep points at and compute an
    /// archive resolution's `integrity` from its fetched bytes. No-op without
    /// a fetch context (unit tests / resolve-only callers).
    async fn read_package_metadata(&self, result: &mut ResolveResult) -> Result<(), ResolveError> {
        let Some(ctx) = self.fetch_context.as_ref() else { return Ok(()) };
        match &result.resolution {
            LockfileResolution::Tarball(tarball) => {
                let resolved = read_archive(ctx, tarball).await?;
                result.package.manifest = resolved.manifest.map(Arc::new);
                if let LockfileResolution::Tarball(tarball) = &mut result.resolution {
                    // A git host's archive carries no integrity of its
                    // own, and the install pass refuses a tarball
                    // resolution without one
                    // (`tarball_url_and_integrity`). The bytes were
                    // just hashed to extract them, so record that,
                    // same field upstream writes for a git dep.
                    tarball.integrity = Some(resolved.integrity);
                }
            }
            LockfileResolution::Git(git) => {
                let git_config = match ctx.auth_headers.connect_guard() {
                    Some(guard) => pinned_git_config(&git.repo, guard).await
                        .map_err(|err| Box::new(err) as ResolveError)?,
                    None => Vec::new(),
                };
                // No archive endpoint to read, so the working tree is
                // the only source of the name, and there is nothing to
                // hash, the commit anchors the content.
                let manifest = read_git_manifest(GitManifestQuery {
                    source_cache: &ctx.source_cache,
                    repo: &git.repo,
                    commit: &git.commit,
                    path: git.path.as_deref(),
                    git_shallow_hosts: &ctx.git_shallow_hosts,
                    git_bin: None,
                    git_config: &git_config,
                })
                .await
                .map_err(|err| Box::new(err) as ResolveError)?;
                result.package.manifest = manifest.map(Arc::new);
            }
            _ => {}
        }
        Ok(())
    }

    /// Companion to [`Self::resolve_impl`].
    ///
    /// Claims every dep the parser recognises, but returns an empty
    /// [`LatestInfo`] (git has no uniform "latest" notion, a host's
    /// tag list would be the closest proxy and the protocols disagree).
    fn resolve_latest_impl(query: &LatestQuery, _opts: &ResolveOptions) -> Option<LatestInfo> {
        let bare = query.wanted_dependency.bare_specifier.as_deref()?;
        parse_bare_specifier(bare).map(|_| LatestInfo::default())
    }
}

/// A [`GitProbe`] that reports an archive URL the fetch allowlist refuses as
/// not fetchable, so the resolution falls back to the already-admitted repo
/// instead of reaching the archive host.
struct AllowlistedProbe<'a, Probe: ?Sized> {
    inner: &'a Probe,
    auth_headers: Option<&'a AuthHeaders>,
}

impl<Probe: GitProbe + ?Sized> GitProbe for AllowlistedProbe<'_, Probe> {
    fn anonymous_head_ok<'a>(&'a self, url: &'a str) -> ProbeFuture<'a> {
        if self.auth_headers.is_some_and(|auth_headers| !auth_headers.allows_fetch(url)) {
            return Box::pin(std::future::ready(false));
        }
        self.inner.anonymous_head_ok(url)
    }
}

/// Download a git host's archive, hash it, and read the manifest of the
/// package it holds.
async fn read_archive(
    ctx: &GitFetchContext,
    tarball: &pnpm_lockfile::TarballResolution,
) -> Result<pnpm_tarball::ResolvedTarball, ResolveError> {
    // Silent reporter: the install pass owns the
    // `resolved → found_in_store → imported` event ordering.
    FetchTarballForResolution {
        http_client: &ctx.http_client,
        store: pnpm_tarball::ResolutionStore {
            dir: &ctx.store_dir,
            index_writer: ctx.store_index_writer.clone(),
        },
        // A git host's archive URL is the package's only identifier at
        // this point (its name is what this fetch is here to learn)
        // and such archives carry no scoped-registry auth or pinned hash.
        package: pnpm_tarball::TarballPackage {
            integrity_kind: pnpm_tarball::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: &tarball.tarball,
            id: &tarball.tarball,
        },
        auth_headers: &ctx.auth_headers,
        retry_opts: ctx.retry_opts,
        tar_limits: ctx.tar_limits,
        // `#path:/packages/foo` points at one directory of the repo; the
        // archive spans the whole repo, so its root `package.json` is
        // the repo's, not this package's.
        manifest_subdir: tarball.path.as_deref(),
        // A git host's archive is addressed by commit, not by a registry
        // revision.
        revision_addressed: false,
    }
    .run::<SilentReporter>(None)
    .await
    .map_err(|err| Box::new(err) as ResolveError)
}

async fn build_resolve_result<Probe: GitProbe + ?Sized, Runner: GitCommandRunner + ?Sized>(
    spec: HostedPackageSpec,
    probe: &Probe,
    runner: &Runner,
    wanted_dependency: &WantedDependency,
) -> Result<ResolveResult, ResolveError> {
    let ref_for_ls_remote = match spec.git_committish.as_deref() {
        Some(committish) if !committish.is_empty() => committish,
        _ => "HEAD",
    };
    let commit =
        resolve_ref(runner, &spec.fetch_spec, ref_for_ls_remote, spec.git_range.as_deref())
            .await
            .map_err(|err| ref_resolution_error(err, wanted_dependency, &spec.fetch_spec))?;

    let resolution = pick_resolution(&spec, probe, &commit).await;
    let mut result = git_resolve_result(resolution, wanted_dependency, None)
        .expect("pick_resolution returns Tarball or Git only");
    result.normalized_bare_specifier = Some(spec.normalized_bare_specifier);
    Ok(result)
}

/// The prior lockfile's git resolution, with the manifest the lockfile
/// records, when the walk keeps this edge locked. Returning it skips
/// `git ls-remote` and the package read, so an install that leaves the
/// specifier unchanged needs no access to the repository.
///
/// A `readPackage` hook needs the package's own manifest, which the
/// lockfile does not record, so it re-resolves.
fn kept_locked_resolution(
    wanted_dependency: &WantedDependency,
    opts: &ResolveOptions,
) -> Option<ResolveResult> {
    let refresh = &opts.refresh;
    if refresh.refreshes_metadata()
        || refresh.update_checksums
        || refresh.repick_current_version
        || opts.requires_original_manifest
    {
        return None;
    }
    let current = refresh.current_pkg.as_ref()?;
    git_resolve_result(
        current.resolution.clone(),
        wanted_dependency,
        current.manifest.as_ref().map(Arc::clone),
    )
}

/// A [`ResolveResult`] for a git `resolution`: a `type: git` one or a git
/// host's archive. `None` for any other resolution.
fn git_resolve_result(
    resolution: LockfileResolution,
    wanted_dependency: &WantedDependency,
    manifest: Option<Arc<serde_json::Value>>,
) -> Option<ResolveResult> {
    let id = match &resolution {
        LockfileResolution::Tarball(tarball) if tarball.git_hosted.unwrap_or(false) => {
            match &tarball.path {
                Some(path) => format!("{}#path:{path}", tarball.tarball),
                None => tarball.tarball.clone(),
            }
        }
        LockfileResolution::Git(git) => {
            create_git_hosted_pkg_id(&git.repo, &git.commit, git.path.as_deref())
        }
        _ => return None,
    };
    Some(ResolveResult {
        id: id.into(),
        resolution,
        resolved_via: "git-repository".to_string(),
        normalized_bare_specifier: None,
        alias: wanted_dependency.alias.clone(),
        policy_violation: None,
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            name_ver: None,
            latest: None,
            published_at: None,
            manifest,
            non_deprecated_alternative: None,
        },
    })
}

/// Box a ref-resolution failure as a [`ResolveError`], naming the dependency
/// when the `git ls-remote` invocation itself failed.
///
/// [`GitResolveError`] has to be the outermost box for the tree walker's
/// downcast to find it, which is what keeps its code and help alive across
/// the type-erased resolver seam.
fn ref_resolution_error(
    err: GitResolveRefError,
    wanted_dependency: &WantedDependency,
    repo: &str,
) -> ResolveError {
    let GitResolveRefError::Runner(ls_remote) = &err else {
        return Box::new(err) as ResolveError;
    };
    let specifier = wanted_dependency.bare_specifier.as_deref().unwrap_or_default();
    Box::new(GitResolveError::new(specifier, repo, &ls_remote.to_string())) as ResolveError
}

/// Pick between a tarball and a git resolution; see [`GitProbe`] for
/// the rule and its fail-safe direction.
///
/// A SHA-256 commit always gets a git resolution. An archive URL does not
/// show its repository's object format, and in a SHA-1 repository a
/// 64-character hex name is a branch or tag, so
/// [`is_git_hosted_tarball_url`](pnpm_lockfile::is_git_hosted_tarball_url)
/// takes only a 40-character one for a commit.
async fn pick_resolution<Probe: GitProbe + ?Sized>(
    spec: &HostedPackageSpec,
    probe: &Probe,
    commit: &str,
) -> LockfileResolution {
    if commit.len() == 40
        && let Some(hosted) = spec.hosted.as_ref()
    {
        let mut hosted = hosted.clone();
        hosted.committish = Some(commit.to_string());
        if let Some(tarball) = hosted.tarball(HostedOpts::default())
            && probe.anonymous_head_ok(&tarball).await
        {
            return LockfileResolution::Tarball(TarballResolution {
                tarball,
                integrity: None,
                revision: None,
                git_hosted: Some(true),
                path: spec.path.clone(),
            });
        }
    }
    LockfileResolution::Git(GitResolution {
        repo: spec.fetch_spec.clone(),
        commit: commit.to_string(),
        integrity: None,
        path: spec.path.clone(),
    })
}

#[cfg(test)]
mod tests;
