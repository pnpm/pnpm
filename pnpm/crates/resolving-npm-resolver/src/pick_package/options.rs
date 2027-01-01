use super::{
    PackageMetaCache,
    PackumentFetchLocker,
};
use crate::metadata_cache_policy::MirrorAccess;
use jiff::Timestamp;
use node_semver::Version;
use pnpm_registry::Package;
use pnpm_resolving_resolver_base::{
    TrustPolicy,
    VersionSelectors,
};
use pnpm_version_policy::{
    PackageVersionPolicy,
    PolicyMatch,
};
use std::{
    collections::HashSet,
    path::Path,
};

/// Process-shared context every [`super::pick_package`] call reads from.
/// One per install.
pub struct PickPackageContext<'a, Cache: PackageMetaCache> {
    /// Install-wide bias toward full metadata.
    /// `true` forces every pick to use the full packument; `false`
    /// defers to the per-call `opts.optional` flag, defaulting to
    /// abbreviated metadata. The resolver typically leaves this
    /// `false`; the verifier-time fetcher sets it `true` because
    /// it needs `time` and trust evidence for every entry.
    pub full_metadata: bool,
    /// Asked instead of `opts.request.optional || ctx.full_metadata` when the
    /// caller can answer per registry, optional dependency and age policy, a registry that declares
    /// `supportsTimeField` or `serverType: pnpr` needs no full metadata when
    /// the others do. The mirror path and cache key below are already keyed by
    /// registry, so two registries may disagree within one install.
    pub needs_full_metadata_for: Option<&'a pnpm_resolving_resolver_base::NeedsFullMetadataFn>,
    /// Which registries are asked for pnpr's own package document. `None`
    /// asks every registry for npm's documents.
    pub pnpr_format: Option<PnprFormatPolicy<'a>>,
    /// When full metadata is forced, use pnpm's filtered full-metadata
    /// mirror and filtered packument shape.
    pub filter_metadata: bool,
    pub cache_policy: crate::MetadataCachePolicy,
    /// The install's store view, when the store is available. Offline picks
    /// consult it so a version whose tarball the store already holds wins the
    /// pick over a newer one the fetcher could only reject.
    pub store_view: Option<&'a crate::OfflineStoreView>,
    pub metadata: MetadataRequestContext<'a, Cache>,
}

impl<Cache: PackageMetaCache> PickPackageContext<'_, Cache> {
    pub(super) fn mirror_access(&self, opts: &PickPackageOptions<'_>) -> MirrorAccess {
        if opts.request.dry_run || self.metadata.meta_cache.is_preview_only() {
            MirrorAccess::ReadOnly
        } else {
            MirrorAccess::ReadWrite
        }
    }

    pub(super) fn allows_missing_time(&self, registry: &str) -> bool {
        pnpm_resolving_resolver_base::allow_missing_release_time(
            self.pnpr_format.map(|format| format.registry_options),
            registry,
            self.cache_policy.ignore_missing_time_field,
        )
    }
}

/// What a pick needs to read pnpr's own package document.
#[derive(Debug, Clone, Copy)]
pub struct PnprFormatPolicy<'a> {
    /// The declared per-registry settings, keyed like
    /// `Config::registry_options_by_url`. A registry declared
    /// `serverType: pnpr` is asked for pnpr's own package document, which is
    /// cached apart from npm's documents.
    pub registry_options: &'a std::collections::BTreeMap<String, pnpm_lockfile::RegistryOptions>,
    /// The effective `minimumReleaseAge`, in minutes, measured back from the
    /// current time (so it includes how far `referenceTime` lags it).
    /// The document supports
    /// at most [`MAX_PNPR_FORMAT_RELEASE_AGE_MINUTES`].
    pub minimum_release_age: Option<u64>,
}

/// The longest `minimumReleaseAge` pnpr's own package document supports: an
/// entry without a publish time is only known to be at least 30 days older
/// than the package's last publish.
pub const MAX_PNPR_FORMAT_RELEASE_AGE_MINUTES: u64 = 30 * 24 * 60;

pub struct MetadataRequestContext<'a, Cache: PackageMetaCache> {
    pub meta_cache: &'a Cache,
    /// Per-cache-key fetch serializer. See [`PackumentFetchLocker`]
    /// for the rationale. Construct once per install via
    /// [`super::shared_packument_fetch_locker`] and thread the same handle
    /// through every [`PickPackageContext`] so the npm and named-
    /// registry resolvers coalesce against the same in-flight set.
    pub fetch_locker: &'a PackumentFetchLocker,
    /// Root of the on-disk metadata mirror. `None` disables every
    /// disk path, the orchestrator goes straight to the network.
    pub cache_dir: Option<&'a Path>,
    pub http: crate::MetadataHttpClient<'a>,
}

#[derive(Default, Clone, Copy)]
pub struct MetadataCachePolicy {
    /// Which sources the picker may read and in which order. With
    /// [`pnpm_resolving_resolver_base::NetworkPolicy::Offline`] it surfaces
    /// [`super::PickPackageError::NoOfflineMeta`] when the disk mirror is
    /// empty too.
    pub network: pnpm_resolving_resolver_base::NetworkPolicy,
    /// When [`true`], a `minimumReleaseAge` check that hits an
    /// abbreviated packument (no per-version `time`) warns once and
    /// falls back to picking without the maturity filter.
    ///
    /// Reachable when the registry-served packument omits `time`
    /// even after a full-metadata fetch (rare; the official npm
    /// registry always populates `time` for full responses), the
    /// opt-in stays for parity with the resolver option flag.
    pub ignore_missing_time_field: bool,
}

/// Per-call options the orchestrator threads to the picker.
pub struct PickPackageOptions<'a> {
    /// Default registry URL for the package (or the per-scope URL
    /// when the package is scoped). The orchestrator stitches this
    /// into the mirror path and the conditional GET URL.
    pub registry: &'a str,
    /// Per-importer version-selector bias.
    pub preferred_version_selectors: Option<&'a VersionSelectors>,
    /// Pick the lowest satisfying version instead of the highest.
    /// Honoured under `published_by` too: maturity narrows which
    /// versions are on offer, and this decides which end of what is
    /// left to take.
    pub pick_lowest_version: bool,
    /// Compare the spec-pick against a `latest`-tag pick and keep
    /// the higher of the two. Used by `pnpm add` to make sure a
    /// freshly-added range picks the same version as the
    /// implicit `@latest` would.
    pub include_latest_tag: bool,
    /// Installed version used to select a prerelease-channel dist-tag.
    pub current_version: Option<&'a Version>,
    /// Concrete versions to ignore while picking. Used by callers that
    /// apply an external resolver-time guard: after the guard rejects a
    /// candidate, the caller asks the normal picker to try again over
    /// the same packument with that version filtered out.
    pub blocked_versions: Option<&'a HashSet<String>>,
    pub policy: crate::PackagePickPolicy<'a>,
    pub request: crate::MetadataPickRequest,
}

#[derive(Clone, Copy)]
pub struct PackagePickPolicy<'a> {
    /// `minimumReleaseAge` cutoff. `None` disables the maturity
    /// filter for this call.
    pub published_by: Option<Timestamp>,
    /// Release-age cutoff to try before the unrestricted fallback.
    /// Only used when later than `published_by`.
    pub fallback_published_by: Option<Timestamp>,
    /// `minimumReleaseAgeExclude` policy. `None` skips exclusion.
    pub published_by_exclude: Option<&'a PackageVersionPolicy>,
    /// Where `latest` moves when the cutoff hides its target.
    pub latest_fallback: crate::LatestFallback,
    /// Trust-policy validation requires current registry metadata.
    pub trust_policy: Option<TrustPolicy>,
}

impl PickPackageOptions<'_> {
    pub(super) fn checks_release_age(
        &self,
        spec: &crate::pick_package_from_meta::RegistryPackageSpec,
    ) -> bool {
        self.policy.release_age_applies_to(&spec.name)
            && (self.include_latest_tag || !spec.is_excluded_pin(self.policy.published_by_exclude))
    }
}

impl PackagePickPolicy<'_> {
    /// Whether the `minimumReleaseAge` cutoff narrows the versions of
    /// `name`. A package `minimumReleaseAgeExclude` lists without naming
    /// versions is picked as if the cutoff were off.
    pub(crate) fn release_age_applies_to(&self, name: &str) -> bool {
        self.published_by.is_some()
            && !self.published_by_exclude.is_some_and(|policy| policy.covers_every_version(name))
    }

    /// Whether `meta` holds every version `minimumReleaseAgeExclude` names
    /// for the package. Those versions are on offer however new they are, so
    /// a document without one of them may predate its publish.
    pub(super) fn holds_excluded_versions(&self, meta: &Package) -> bool {
        let Some(PolicyMatch::ExactVersions(versions)) = self
            .published_by_exclude
            .map(|policy| policy.matches(&meta.name))
        else {
            return true;
        };
        versions
            .iter()
            .all(|version| meta.versions.contains_key(version))
    }
}

#[derive(Clone, Copy)]
#[expect(clippy::struct_excessive_bools, reason = "the metadata switches of a pick request")]
pub struct MetadataPickRequest {
    /// `true` skips the cache write-back on a 200 response, used when
    /// the install is a pure dry-run (`--lockfile-only`, frozen
    /// lockfile, etc.).
    pub dry_run: bool,
    /// Revalidates the metadata mirror against the registry instead of
    /// serving from unverified mirror shortcuts.
    pub refresh_metadata: bool,
    /// Revalidates the metadata mirror only when it is older than this, see
    /// [`MetadataRefresh::OlderThan`](pnpm_resolving_resolver_base::MetadataRefresh::OlderThan).
    pub metadata_max_age: Option<jiff::SignedDuration>,
    /// `true` forces this pick to use the full packument because
    /// the dependency carries `optionalDependencies`-specific
    /// fields (`libc`, `cpu`, `os`) the abbreviated form drops
    /// some of; see [pnpm/pnpm#9950](https://github.com/pnpm/pnpm/issues/9950).
    /// Combined with [`PickPackageContext::full_metadata`] via OR:
    /// either knob set to `true` makes the pick request full
    /// metadata.
    pub optional: bool,
    /// `true` forces a conditional registry request so a stale disk
    /// packument can't satisfy the call: the on-disk exact-version
    /// fast path is skipped, and the in-memory cache is bypassed too.
    /// The fast path now promotes disk-loaded packuments into the
    /// in-memory cache, so an entry there can no longer be assumed to
    /// come from this install's own fresh network fetch, on a shared
    /// resolver it might be disk-sourced, which would short-circuit the
    /// revalidation. Backs the `--update-checksums` flag.
    pub update_checksums: bool,
}
