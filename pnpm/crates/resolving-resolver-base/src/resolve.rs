//! Dispatcher-side surface of `@pnpm/resolving.resolver-base`. Defines
//! the [`WantedDependency`] → [`ResolveResult`] contract and the
//! [`Resolver`] trait every per-protocol resolver implements.

use std::{
    collections::BTreeMap,
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
};

use derive_more::{
    Display,
    From,
};
use jiff::Timestamp;
use pnpm_lockfile::{
    LockfileResolution,
    PkgNameVer,
};
use pnpm_registry::RangeSpecStyle;
use pnpm_version_policy::PackageVersionPolicy;
use serde::{
    Deserialize,
    Serialize,
};

use crate::{
    SaveWorkspaceProtocol,
    TrustPolicy,
    preferred_versions::{
        PreferredVersions,
        PreferredVersionsOverlay,
    },
    verifier::ResolutionPolicyViolation,
};

/// Branded resolution identifier the resolver chain emits on every
/// successful pick, a phantom-typed string with no runtime validator.
///
/// Two shapes appear in the wild:
/// * `name@version` from the npm-registry resolver.
/// * URL-shaped (`git+https://…#sha`, `https://codeload.github.com/…/tar.gz/sha`,
///   `file:…`) from the git / local / tarball resolvers.
///
/// Consumers that need the structured `name@version` form read
/// [`ResolvedPackageInfo::name_ver`] instead.
#[derive(Debug, Display, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, From)]
#[serde(transparent)]
pub struct PkgResolutionId(String);

impl PkgResolutionId {
    /// A trailing slash separates a directory name ending in a parenthesis from peer suffixes.
    #[must_use]
    pub fn file_directory(path: &str) -> Self {
        let separator = directory_id_terminator(path);
        Self(format!("file:{path}{separator}"))
    }

    /// Whether this is the ID produced by [`Self::file_directory`] for `path`.
    #[must_use]
    pub fn matches_file_directory(&self, path: &str) -> bool {
        self.0
            .strip_prefix("file:")
            .and_then(|target| target.strip_suffix(directory_id_terminator(path)))
            == Some(path)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_inner(self) -> String {
        self.0
    }
}

fn directory_id_terminator(path: &str) -> &'static str {
    if path.ends_with(['(', ')']) { "/" } else { "" }
}

impl From<&str> for PkgResolutionId {
    fn from(value: &str) -> Self {
        PkgResolutionId(value.to_string())
    }
}

impl From<&PkgNameVer> for PkgResolutionId {
    fn from(value: &PkgNameVer) -> Self {
        PkgResolutionId(value.to_string())
    }
}

impl From<PkgNameVer> for PkgResolutionId {
    fn from(value: PkgNameVer) -> Self {
        PkgResolutionId(value.to_string())
    }
}

/// An entry from a project's manifest that the resolver chain will
/// route to a concrete protocol.
///
/// At least one of `alias` and `bare_specifier` is *expected* to be
/// populated. Both fields are `Option<String>` for ergonomic field
/// access, with `#[derive(Default)]` only so call sites can write
/// `..WantedDependency::default()` in struct literals, a bare
/// `WantedDependency::default()` with both halves `None` is a
/// programming error the type system doesn't catch. The invariant is
/// upheld by construction sites; resolvers that walk a
/// [`WantedDependency`] with both halves empty should return
/// `Ok(None)` so the chain falls through to the
/// "spec not supported" terminal.
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct WantedDependency {
    /// Local install name in `node_modules/`. For `foo@1.2.3` this is
    /// `Some("foo")`; for the npm-alias form `foo@npm:lodash@^4` it
    /// is also `Some("foo")`.
    pub alias: Option<String>,
    /// Protocol-prefixed selector the resolver chain dispatches on.
    /// For `foo@1.2.3` this is `Some("1.2.3")`; for `git+ssh://…` it
    /// is the whole input.
    pub bare_specifier: Option<String>,
    /// Whether the dep is being installed as injected (workspace
    /// package copied into the importer's `node_modules/` rather than
    /// linked).
    pub injected: Option<bool>,
    /// Pre-existing specifier from the lockfile, supplied so resolvers
    /// can prefer the previously-pinned version when no update is
    /// requested.
    pub prev_specifier: Option<String>,
    /// `true` when the entry came from `optionalDependencies`.
    /// Resolvers may downgrade failures to warnings for optional deps.
    pub optional: Option<bool>,
}

/// One project in the current workspace that resolution can satisfy
/// `workspace:`-protocol entries from.
#[derive(Debug, Clone)]
pub struct WorkspacePackage {
    pub root_dir: PathBuf,
    pub manifest: DependencyManifest,
    /// The other workspace projects with the same name and version, each
    /// with no `duplicates` of its own. A spec that picks an entry with any
    /// of them cannot tell the projects apart, so the pick fails.
    pub duplicates: Vec<WorkspacePackage>,
}

impl WorkspacePackage {
    /// This project followed by its [`duplicates`](Self::duplicates): every
    /// workspace project with this name and version.
    pub fn projects(&self) -> impl Iterator<Item = &Self> {
        std::iter::once(self).chain(&self.duplicates)
    }
}

/// Workspace packages indexed by version string.
pub type WorkspacePackagesByVersion = BTreeMap<String, WorkspacePackage>;

/// Workspace packages indexed by name, then by version.
pub type WorkspacePackages = BTreeMap<String, WorkspacePackagesByVersion>;

/// Verdict returned by a resolver-time package-version guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageVersionGuardDecision {
    /// The candidate may be used.
    Allow,
    /// The candidate must be ignored and the resolver should try the
    /// next matching version, when one exists.
    Reject { reason: String },
}

/// Error from a package-version guard. Boxed so guard implementations
/// can keep their own error shape.
pub type PackageVersionGuardError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Boxed-future return type for [`PackageVersionGuard::check`].
pub type PackageVersionGuardFuture<'a> = Pin<
    Box<
        dyn Future<Output = Result<PackageVersionGuardDecision, PackageVersionGuardError>>
            + Send
            + 'a,
    >,
>;

/// What the resolver does for a package whose every matching version the
/// guard rejected.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum GuardExhaustionPolicy {
    /// Fail the resolve. The guard states a hard requirement, so a request
    /// that cannot meet it has no acceptable answer.
    #[default]
    Fail,
    /// Resolve to the candidate the picker would have chosen with no guard
    /// in place. The guard states a preference, and the caller is expected
    /// to report the packages it could not move off.
    AcceptRejected,
}

/// Optional resolver-time policy that can reject a concrete
/// `name@version` candidate before it is committed to the lockfile.
///
/// A guard is expected to be deterministic for the duration of one
/// resolve call. Callers that consult external services should cache
/// per `(name, version)` within that operation so repeated graph edges
/// don't multiply network traffic.
pub trait PackageVersionGuard: Send + Sync + std::fmt::Debug {
    fn check<'a>(&'a self, name: &'a str, version: &'a str) -> PackageVersionGuardFuture<'a>;

    /// What the resolver does for a request whose every matching version
    /// [`Self::check`] rejected.
    fn exhaustion_policy(&self) -> GuardExhaustionPolicy {
        GuardExhaustionPolicy::Fail
    }
}

/// Reload behavior the dispatcher passes per-resolve.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum UpdateBehavior {
    /// Keep the lockfile-pinned version. The `false` state.
    #[default]
    Off,
    /// Bump within the current range. The `'compatible'` state.
    Compatible,
    /// Bump to the latest. The `'latest'` state.
    Latest,
    /// Refresh registry revisions without changing package versions.
    Patches,
}

/// Previously-resolved entry from the lockfile, threaded so resolvers
/// can short-circuit when the install is not requesting an update. The
/// serialized form is the `currentPkg` payload custom resolvers
/// receive.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentPkg {
    pub id: PkgResolutionId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub resolution: LockfileResolution,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<std::sync::Arc<serde_json::Value>>,
}

/// Options the dispatcher hands a resolver per-resolve.
#[derive(Debug, Default, Clone)]
pub struct ResolveOptions {
    pub project: ResolverProjectOptions,
    pub version: VersionSelectionOptions,
    pub refresh: ResolutionRefreshOptions,
    pub policy: ResolutionPolicyOptions,
    pub locked_package_policy: LockedPackagePolicy,
    /// Manifest transforms need metadata before any prior transforms were applied.
    pub requires_original_manifest: bool,
    /// The walk vouches for the [`CurrentPkg::manifest`] of
    /// [`ResolutionRefreshOptions::current_pkg`]: the lockfile was resolved
    /// under the settings that shape manifests now. A resolver that cannot
    /// read the package's own manifest may answer with it.
    pub locked_manifest_stands_in: bool,
    pub specifier: ResolverSpecifierOptions,
}

/// Whether a kept lockfile resolution needs registry release-age and trust evidence
/// before its cached manifest is read.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LockedPackagePolicy {
    #[default]
    Verify,
    Trust,
}

#[derive(Debug, Default, Clone)]
pub struct ResolverProjectOptions {
    pub project_dir: PathBuf,
    pub lockfile_dir: PathBuf,
    /// The workspace root. `None` outside a workspace, where `lockfile_dir`
    /// stands for it.
    pub workspace_dir: Option<PathBuf>,
    /// Behind [`Arc`] for the same reason as
    /// [`VersionSelectionOptions::preferred_versions`]: the tree walker clones
    /// [`ResolveOptions`] per adjusted resolve and every workspace
    /// package carries its full manifest, so a by-value map turned each
    /// clone into a deep copy of every project manifest in the
    /// workspace.
    pub workspace_packages: Option<Arc<WorkspacePackages>>,
    pub prefer_workspace_packages: bool,
    pub link_workspace_packages: crate::LinkWorkspacePackages,
    pub inject_workspace_packages: bool,
}

#[derive(Debug, Default, Clone)]
pub struct VersionSelectionOptions {
    /// Lockfile + manifest preferred-versions seed the npm picker biases
    /// toward (so pins that still satisfy their range survive a
    /// re-resolve). Held behind [`Arc`] because the tree walker clones
    /// [`ResolveOptions`] per depth tier and the install layer clones it
    /// per importer, sharing the (potentially large) map keeps those
    /// clones to a refcount bump.
    pub preferred_versions: Arc<PreferredVersions>,
    /// Per-level preferred-version additions from the tree walk. See
    /// [`PreferredVersionsOverlay`]. `None` outside the walk (importer
    /// direct deps resolve against [`VersionSelectionOptions::preferred_versions`] only).
    pub preferred_versions_overlay: Option<Arc<PreferredVersionsOverlay>>,
    pub default_tag: Option<String>,
    pub pick_lowest_version: bool,
    /// The installed version [`Resolver::resolve_latest`] compares against.
    /// With [`UpdateBehavior::Latest`], an installed prerelease adds the
    /// dist-tag that follows its prerelease channel to the `latest` candidates.
    pub latest_current_version: Option<node_semver::Version>,
    /// The version the project uses. A stable one keeps `latest` on stable
    /// versions when `minimumReleaseAge` hides the version it names. `None`
    /// leaves the resolver to judge by [`ResolutionRefreshOptions::current_pkg`]
    /// and the declaration.
    pub version_in_use: Option<node_semver::Version>,
}

/// When a resolution revalidates cached registry metadata against the
/// registry.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum MetadataRefresh {
    /// Cached metadata is used whatever its age.
    #[default]
    Cached,
    /// Cached metadata older than this is revalidated, and younger metadata
    /// is used as it is.
    OlderThan(jiff::SignedDuration),
}

impl MetadataRefresh {
    #[must_use]
    pub fn max_age(self) -> Option<jiff::SignedDuration> {
        match self {
            Self::OlderThan(max_age) => Some(max_age),
            Self::Cached => None,
        }
    }
}

#[derive(Debug, Default, Clone)]
#[expect(clippy::struct_excessive_bools, reason = "the refresh switches of a resolution")]
pub struct ResolutionRefreshOptions {
    /// Previously-resolved lockfile entry. The `currentPkg` field.
    pub current_pkg: Option<CurrentPkg>,
    /// Prefer this edge's current version over workspace-wide selectors.
    pub prefer_current_version: bool,
    /// The walk reopened this edge's locked version, for deduplication or an
    /// update, so the resolver picks again instead of reusing
    /// [`Self::current_pkg`] as it is.
    pub repick_current_version: bool,
    pub update: UpdateBehavior,
    pub metadata: MetadataRefresh,
    /// True only when this specific package matches the user's update
    /// target (e.g. `pnpm up <name>`). Unlike `update`, this is false for
    /// unrelated packages that get re-resolved as a side effect of an
    /// update. The npm picker uses it to warn when a
    /// [`preferred_versions`](VersionSelectionOptions::preferred_versions) selector holds
    /// the update target below the newest version its range admits,
    /// the seed already withholds the target's own lockfile pins, so
    /// any remaining preference is one a fresh install would apply too.
    pub update_requested: bool,
    /// When `true`, bypass cached metadata fast paths so the registry
    /// is the authority on integrity values. The `--update-checksums`
    /// flag.
    pub update_checksums: bool,
    /// `true` suppresses on-disk and in-memory cache write-back during
    /// resolution. The `dryRun` flag at the resolver boundary.
    pub dry_run: bool,
}

impl ResolutionRefreshOptions {
    /// Whether the resolution must revalidate cached metadata against the
    /// registry: an update is running, or this package is its target.
    #[must_use]
    pub fn refreshes_metadata(&self) -> bool {
        self.update != UpdateBehavior::Off || self.update_requested
    }

    /// The locked runtime a runtime resolver returns as it is: a
    /// [`LockfileResolution::Variations`] entry with a version, when no update
    /// or checksum refresh runs and the walk did not reopen this edge.
    #[must_use]
    pub fn kept_runtime(&self) -> Option<(&CurrentPkg, &str)> {
        if self.update != UpdateBehavior::Off
            || self.update_checksums
            || self.repick_current_version
        {
            return None;
        }
        let current = self.current_pkg.as_ref()?;
        if !matches!(current.resolution, LockfileResolution::Variations(_)) {
            return None;
        }
        Some((current, current.version.as_deref()?))
    }
}

/// How many whole minutes `time` lags `clock`, rounded up so a window
/// widened by the lag is never shorter than it. Zero when `time` is not
/// behind `clock`.
#[must_use]
pub fn lag_minutes(time: Timestamp, clock: Timestamp) -> u64 {
    u64::try_from((clock - time).as_millis())
        .map(|millis| millis.div_ceil(60_000))
        .unwrap_or(0)
}

/// The `trustPolicyIgnoreAfter` window of [`ResolutionPolicyOptions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustIgnoreAfter {
    /// Max age, in minutes, before which the trust gate still applies.
    pub minutes: u64,
    /// The time the window counts back from, the `referenceTime`
    /// setting. `None` uses the current time.
    pub now: Option<Timestamp>,
}

#[derive(Debug, Default, Clone)]
pub struct ResolutionPolicyOptions {
    /// `minimumReleaseAge` cutoff. Versions published after this point
    /// are filtered out by the npm picker (or reported inline via
    /// [`ResolveResult::policy_violation`] when no mature pick exists).
    /// `None` disables the maturity filter.
    pub published_by: Option<Timestamp>,
    /// Release-age cutoff to try when the time-based cutoff has no match.
    /// Only used when later than `published_by`.
    pub fallback_published_by: Option<Timestamp>,
    /// Per-package exclude policy for the maturity filter. `None`
    /// applies the filter uniformly.
    pub published_by_exclude: Option<PackageVersionPolicy>,
    /// `trustPolicy='no-downgrade'` gate. When `Some(NoDowngrade)`, the
    /// npm resolver rejects a freshly picked version whose trust
    /// evidence is weaker than an earlier-published version's, the
    /// resolver-time counterpart to the lockfile verifier's check.
    /// `None`/`Some(Off)` disables it.
    pub trust_policy: Option<TrustPolicy>,
    /// Per-package exclude policy for the trust gate. `None` applies
    /// the gate uniformly.
    pub trust_policy_exclude: Option<PackageVersionPolicy>,
    /// The `trustPolicyIgnoreAfter` window: a picked version older than it
    /// skips the trust gate. `None` always checks.
    pub trust_policy_ignore_after: Option<TrustIgnoreAfter>,
    /// Optional guard that rejects concrete npm package versions after
    /// the normal picker selects them. The npm resolvers then exclude
    /// the rejected version and pick again, so a vulnerable or otherwise
    /// disallowed high version can fall back to a lower safe version
    /// instead of aborting the whole resolution.
    pub package_version_guard: Option<Arc<dyn PackageVersionGuard>>,
    /// When `true`, reject exotic (git, tarball, file, ...) dependencies
    /// appearing anywhere below the importer. Direct dependencies are
    /// still allowed; only transitive deps are gated. The check
    /// consults [`ResolveResult::resolved_via`] against the closed set
    /// of non-exotic provenance tags. Implements the `blockExoticSubdeps`
    /// setting.
    pub block_exotic_subdeps: bool,
}

#[derive(Debug, Default, Clone)]
pub struct ResolverSpecifierOptions {
    /// Ask the resolver to report a manifest-ready
    /// [`normalized_bare_specifier`](ResolveResult::normalized_bare_specifier)
    /// for the version it picked, so `add` / `update` can write it back
    /// without re-deriving what the specifier for this protocol should
    /// look like. Set for importer-level deps only; nothing below the
    /// top level is written to a manifest.
    pub calc_specifier: bool,
    /// The range operator to apply when [`Self::calc_specifier`] computes
    /// a specifier for a dependency whose current one declares none.
    /// A specifier that already carries an operator keeps it (`^` stays
    /// `^`, `~` stays `~`, an exact pin stays exact). `None` leaves the
    /// choice to the resolver's own default.
    pub range_spec_style: Option<RangeSpecStyle>,
    /// How [`Self::calc_specifier`] writes a dependency that resolved to
    /// a workspace package. The `saveWorkspaceProtocol` setting.
    pub save_workspace_protocol: SaveWorkspaceProtocol,
}

/// In-memory manifest shape a resolver may attach to its
/// [`ResolveResult`].
///
/// Today this aliases [`serde_json::Value`] so the seam compiles
/// without a typed manifest. The `package-manifest` crate's
/// `PackageManifest` is a file-handle wrapper, not the in-memory value
/// type; once the typed in-memory manifest lands, swap this alias for
/// it.
pub type DependencyManifest = serde_json::Value;

/// `Arc`-shared variant of [`DependencyManifest`], used in
/// [`ResolvedPackageInfo::manifest`]. Wrapping the manifest avoids the
/// deep-clone of the JSON tree every time a [`ResolveResult`]
/// propagates, the deps-resolver stores one copy in
/// `ResolvedPackage` and another in each `DependenciesGraph` node,
/// each `Clone` cost dropped from O(manifest size) to a refcount
/// bump.
pub type SharedDependencyManifest = Arc<DependencyManifest>;

/// Outcome of one [`Resolver::resolve`] call when the resolver claims
/// the wanted dependency.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolveResult {
    /// Branded resolution identifier; see [`PkgResolutionId`].
    pub id: PkgResolutionId,
    /// Where the artifact lives.
    pub resolution: LockfileResolution,
    /// Provenance tag (`"npm-registry"`, `"git-repository"`,
    /// `"local-tarball"`, ...). Used by deps-installer logs and by
    /// `@pnpm/cli.default-reporter`.
    pub resolved_via: String,
    /// Resolver's normalized echo of the bare specifier (e.g. `"^4"`
    /// for an npm range). Used to update the manifest's recorded
    /// spec when `add` or `update` runs.
    pub normalized_bare_specifier: Option<String>,
    /// Alias from the wanted dependency. Threaded through so the
    /// install layer can address the resolved package by its local
    /// name.
    pub alias: Option<String>,
    /// Set when the resolver picked this version despite a policy
    /// violation (e.g. immature relative to `publishedBy`, or a trust
    /// downgrade). The deps-resolver aggregates these across every
    /// resolve call into a single set the install command can react to.
    pub policy_violation: Option<ResolutionPolicyViolation>,
    pub package: ResolvedPackageInfo,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ResolvedPackageInfo {
    /// Structured `name@version` when the resolver knows both at
    /// resolve time. The npm-registry resolver always fills this;
    /// resolvers that learn the package name from the manifest only
    /// after the fetch (git / tarball / local) leave it `None` and
    /// downstream consumers (virtual-store layout, dedupe keys) must
    /// fall back to reading the manifest, whose `name` and `version`
    /// are the canonical sources for non-npm resolutions.
    pub name_ver: Option<PkgNameVer>,
    /// `latest` tag at the moment of resolution. Filled by the npm
    /// resolver; absent for protocols that have no notion of latest
    /// (git, file, link, ...).
    pub latest: Option<String>,
    /// ISO-8601 publish timestamp. Filled by the npm resolver when
    /// available; consulted by the `minimumReleaseAge` verifier.
    pub published_at: Option<String>,
    /// The manifest fragment the resolver fetched. Optional because
    /// some protocols defer manifest reading to the fetch step.
    pub manifest: Option<SharedDependencyManifest>,
    /// A version of the same package the registry does not report as
    /// deprecated, for the deprecation warning to point at. Filled by the npm
    /// resolver, and only for a deprecated pick. Absent for a resolution
    /// reused from the lockfile, which holds no packument to work it out
    /// from, and for protocols with no notion of published versions.
    pub non_deprecated_alternative: Option<NonDeprecatedAlternative>,
}

/// A version of a package that is not deprecated, as the resolver read it off
/// the packument. Unlike the deprecation notice this is pnpm's own reading
/// rather than publisher-written text.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct NonDeprecatedAlternative {
    pub version: String,
    /// Whether reaching it means widening the declared range. Only ever true
    /// for a dependency that declared a range: a tag says nothing about which
    /// versions are acceptable, so there is no range to be outside of.
    pub outside_declared_range: bool,
}

/// Input to [`Resolver::resolve_latest`]. The resolver decides whether
/// it owns this dep purely from `wanted_dependency`, the lockfile-
/// resolved ref is the caller's concern, not the resolver's.
#[derive(Debug, Clone)]
pub struct LatestQuery {
    pub wanted_dependency: WantedDependency,
    pub compatible: bool,
    /// Lockfile-resolved version. An installed prerelease also follows the
    /// dist-tag of its prerelease channel.
    pub current_version: Option<node_semver::Version>,
}

/// Result of [`Resolver::resolve_latest`].
///
/// The dispatcher distinguishes "this resolver does not handle this dep"
/// (`Ok(None)`) from "I claim it but can't say what's latest"
/// (`Ok(Some(LatestInfo { latest_manifest: None }))`).
#[derive(Debug, Default, Clone)]
pub struct LatestInfo {
    pub latest_manifest: Option<SharedDependencyManifest>,
    /// ISO-8601 publish timestamp of the latest version, when the registry
    /// dates it.
    pub published_at: Option<String>,
}

/// Error type the resolver seam uses. Boxed-trait-object today so each
/// resolver crate can keep its own typed error enum without forcing a
/// shared enum prematurely. Once enough resolvers are ported to make
/// the common error shape clear, tighten this to a concrete enum.
pub type ResolveError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Boxed-future return type for [`Resolver::resolve`]. Same
/// `dyn Trait` ergonomics rationale as [`crate::VerifyFuture`].
pub type ResolveFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<ResolveResult>, ResolveError>> + Send + 'a>>;

/// Boxed-future return type for [`Resolver::resolve_latest`].
pub type ResolveLatestFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<LatestInfo>, ResolveError>> + Send + 'a>>;

/// One per-protocol resolver. Each returns `Ok(None)` to defer to the
/// next resolver in the chain and `Ok(Some(_))` to claim the wanted
/// dependency.
///
/// `resolve_latest` is the companion `pnpm outdated` / `pnpm update --latest`
/// path uses; resolvers that have no notion of "latest" (file, link,
/// workspace) return `Ok(Some(LatestInfo { latest_manifest: None }))`
/// when they claim the wanted dep and `Ok(None)` otherwise.
pub trait Resolver: Send + Sync {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a>;

    fn resolve_latest<'a>(
        &'a self,
        query: &'a LatestQuery,
        opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a>;

    /// Notified when the dependency walk reuses a prior lockfile resolution
    /// without invoking [`Self::resolve`].
    fn on_reused(&self, _result: &ResolveResult) {}
}

/// Lets a shared `Arc<dyn Resolver>` occupy a `Box<dyn Resolver>`
/// chain slot. [`crate::Resolver`] chains (e.g. `DefaultResolver`) own
/// each slot as `Box<dyn Resolver>`, but the npm resolver is also
/// handed to the deno / bun runtime resolvers (which reuse it for
/// version picking) via `Arc<dyn Resolver>`, so the same instance
/// (and its metadata cache) backs both call paths.
/// `Box::new(Arc::clone(&npm_resolver))` bridges the two.
impl Resolver for Arc<dyn Resolver> {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        (**self).resolve(wanted_dependency, opts)
    }

    fn resolve_latest<'a>(
        &'a self,
        query: &'a LatestQuery,
        opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        (**self).resolve_latest(query, opts)
    }

    fn on_reused(&self, result: &ResolveResult) {
        (**self).on_reused(result);
    }
}

/// Resolve a dependency's concrete package version. Returns `None` when
/// the resolver does not claim it or cannot provide a structured version.
pub async fn resolve_package_version(
    resolver: &dyn Resolver,
    wanted: &WantedDependency,
    options: &ResolveOptions,
) -> Result<Option<String>, ResolveError> {
    Ok(resolver
        .resolve(wanted, options)
        .await?
        .and_then(|result| {
            result.package.name_ver.map(|name_ver| name_ver.suffix.to_string())
        }))
}
