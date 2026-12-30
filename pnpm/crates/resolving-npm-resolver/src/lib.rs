//! The npm-registry resolver and resolution verifier.
//!
//! Two surfaces:
//!
//! - **Resolver.** [`NpmResolver`] implements the
//!   [`Resolver`](pnpm_resolving_resolver_base::Resolver) trait:
//!   takes a [`WantedDependency`](pnpm_resolving_resolver_base::WantedDependency),
//!   runs [`parse_bare_specifier()`], picks a version through
//!   [`pick_package()`], and returns the
//!   [`ResolveResult`](pnpm_resolving_resolver_base::ResolveResult)
//!   the install layer consumes.
//! - **Verifier.** [`create_npm_resolution_verifier()`] is the
//!   [`ResolutionVerifier`](pnpm_resolving_resolver_base::ResolutionVerifier)
//!   the lockfile-verification gate uses. Re-applies
//!   `minimumReleaseAge` and `trustPolicy='no-downgrade'` to every
//!   npm-resolved lockfile entry the install loads.

#[cfg(target_family = "wasm")]
extern crate pnpm_http as reqwest;

pub mod mirror;

pub use calc_specifier::{
    calc_prefixed_specifier,
    calc_specifier,
};
pub use calc_specifier_for_workspace_dep::{
    DeclaredSpecifiers,
    calc_specifier_for_workspace_dep,
    can_drop_workspace_protocol,
};
pub use create_npm_resolution_verifier::{
    CreateNpmResolutionVerifierOptions,
    DistStats,
    MappedTarballUrl,
    NpmResolutionVerifier,
    ObservedDistStats,
    PublishedTarballUrlMapper,
    ReverseRoutedTarballUrl,
    VerificationArtifacts,
    VerificationMetadataClient,
    VerificationRegistryRoutes,
    VerificationReleaseAgeOptions,
    VerificationTrustOptions,
    create_npm_resolution_verifier,
    observed_dist_stats_key,
    observed_dist_stats_sink,
};
pub use errors::{
    FetchMetadataError,
    InvalidTarballIntegrityError,
    InvalidTarballRevisionMetadataError,
    MissingTarballUrlError,
};
pub use fetch_attestation_published_at::{
    FetchAttestationOptions,
    fetch_attestation_published_at,
};
pub use fetch_full_metadata::{
    FetchFullMetadataOptions,
    FetchFullMetadataOutcome,
    MetadataHttpClient,
    fetch_full_metadata,
};
pub use fetch_full_metadata_cached::{
    FetchFullMetadataCachedOptions,
    fetch_full_metadata_cached,
};
pub use lookup_context::VerifierLookups;
pub use mirror::{
    ABBREVIATED_META_DIR,
    FULL_FILTERED_META_DIR,
    FULL_META_DIR,
    PNPR_META_DIR,
    RELEASE_RECORDS_DIR,
};
pub use named_registry::{
    BUILTIN_REGISTRIES_BY_PREFIX,
    MergeNamedRegistriesError,
    merge_named_registries,
    named_registry_tarball_prefixes,
    pick_registry_for_version,
};
pub use named_registry_resolver::NamedRegistryResolver;
pub use npm_resolver::{
    NpmResolver,
    RegistryMetadataClient,
    RegistryMetadataFormat,
    detect_min_release_age_violation,
    dist_integrity,
    normalize_tarball_url,
    pick_trusted_package,
};
pub use parse_bare_specifier::{
    JsrRegistryPackageSpec,
    NamedRegistryPackageSpec,
    ParseNamedRegistrySpecifierError,
    is_valid_dist_tag,
    parse_bare_specifier,
    parse_jsr_specifier_to_registry_package_spec,
    parse_named_registry_specifier_to_registry_package_spec,
    split_npm_alias,
};
pub use pick_package::{
    CachedPackument,
    InMemoryPackageMetaCache,
    MAX_PNPR_FORMAT_RELEASE_AGE_MINUTES,
    MetadataCachePolicy,
    MetadataPickRequest,
    MetadataRequestContext,
    MirrorPersistError,
    OfflineStoreView,
    PackageMetaCache,
    PackagePickPolicy,
    PackumentFetchLocker,
    PackumentSource,
    PickPackageContext,
    PickPackageError,
    PickPackageOptions,
    PickPackageResult,
    PickedManifestCache,
    PnprFormatPolicy,
    persist_meta_to_mirror,
    pick_package,
    retain_packument_caches_at_exit,
    shared_in_memory_cache,
    shared_packument_fetch_locker,
    shared_picked_manifest_cache,
};
pub use pick_package_from_meta::{
    DistTagCandidates,
    DistTagReach,
    LatestFallback,
    PickPackageFromMetaError,
    PickPackageFromMetaOptions,
    PickVersionByVersionRangeOptions,
    RegistryPackageSpec,
    RegistryPackageSpecType,
    RegistryRevisionSelector,
    UndatedVersions,
    filter_pkg_metadata_by_publish_date,
    pick_lowest_version_by_version_range,
    pick_package_from_meta,
    pick_version_by_version_range,
};
pub use pnpm_lockfile::pick_registry_for_package;
pub use pnpm_resolving_resolver_base::{
    calc_version_range,
    infer_range_spec_style,
    range_of_specifier,
};
pub use preferred_overlay::preferred_selectors;
pub use registry_url::to_registry_url;
pub use resolve_from_workspace::{
    ResolveFromWorkspaceError,
    ResolveFromWorkspaceOptions,
    pick_matching_local_version_or_null,
    recorded_workspace_package_dir,
    resolve_workspace_package_dir,
    try_resolve_from_workspace,
};
pub use trust_checks::{
    TrustCheckOptions,
    TrustEvidence,
    TrustHistory,
    TrustViolation,
    fail_if_trust_downgraded,
    get_manifest_trust_evidence,
    get_trust_evidence,
};
pub use violation_codes::{
    MINIMUM_RELEASE_AGE_VIOLATION_CODE,
    TRUST_DOWNGRADE_VIOLATION_CODE,
};
pub use workspace_pref_to_npm::{
    InvalidWorkspaceSpecError,
    workspace_pref_to_npm,
};

mod calc_specifier;
mod calc_specifier_for_workspace_dep;
mod create_npm_resolution_verifier;
mod decode_pool;
mod errors;
mod fetch_attestation_published_at;
mod fetch_full_metadata;
mod fetch_full_metadata_cached;
mod lookup_context;
mod metadata_cache_policy;
mod named_registry;
mod named_registry_resolver;
mod npm_resolver;
mod parse_bare_specifier;
mod pick_package;
mod pick_package_from_meta;
mod preferred_overlay;
mod registry_url;
mod resolve_from_workspace;
mod trust_checks;
mod violation_codes;
mod warn_once;
mod workspace_pref_to_npm;

#[cfg(target_family = "wasm")]
pub(crate) use pnpm_wasm_host::process_id;
#[cfg(not(target_family = "wasm"))]
pub(crate) use std::process::id as process_id;
