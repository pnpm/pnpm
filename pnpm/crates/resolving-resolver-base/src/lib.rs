#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

//! The resolver-base seam. Two seams live here:
//!
//! 1. **Verifier seam**. [`ResolutionVerifier`] and friends, used by
//!    every resolver-side policy check. Pacquet's
//!    lockfile-verification runner depends on the trait without pulling
//!    in any specific resolver.
//!
//! 2. **Dispatcher seam**. [`WantedDependency`], [`ResolveOptions`],
//!    [`ResolveResult`], the [`Resolver`] trait, and the latest-version
//!    companion. Per-protocol resolvers implement
//!    [`Resolver`]; the default-resolver dispatcher composes them into
//!    the chain.
//!
//! Both seams sit in the same crate because several types cross over
//! (a verifier needs [`pnpm_lockfile::LockfileResolution`]; a
//! resolver result *also* carries one).
//!
//! The crate also owns the resolution settings both seams read, such as
//! [`TrustPolicy`] and [`NetworkPolicy`]. The configuration loads them and
//! re-exports them.

pub use calc_version_range::calc_version_range;
pub use errors::{
    GitResolveError,
    NoMatchingVersionError,
    RegistryResponseError,
    RegistryResponseErrorOptions,
};
pub use infer_range_spec_style::{
    infer_range_spec_style,
    range_of_specifier,
};
pub use network_policy::NetworkPolicy;
pub use package_extension::{
    PackageExtension,
    PeerDependencyMeta,
};
pub use peer_range::{
    get_peer_version_range,
    is_acceptable_peer_spec,
    is_valid_peer_range,
};
pub use pnpm_semver_include_prerelease::{
    ANY_VERSION_RANGE,
    is_any_version_range,
    is_valid_semver_range,
    parse_strict_semver_range,
};
pub use policy::{
    LinkWorkspacePackages,
    ResolutionMode,
    SaveWorkspaceProtocol,
    TrustPolicy,
};
pub use preferred_versions::{
    DIRECT_DEP_SELECTOR_WEIGHT,
    EXISTING_VERSION_SELECTOR_WEIGHT,
    PreferredVersions,
    PreferredVersionsOverlay,
    REQUESTED_VERSION_SELECTOR_WEIGHT,
    RESOLVED_VERSION_SELECTOR_WEIGHT,
    VersionSelectorEntry,
    VersionSelectorType,
    VersionSelectorWithWeight,
    VersionSelectors,
    pinned_by_lockfile,
};
pub use publish_time::{
    MINIMUM_RELEASE_AGE_VIOLATION_CODE,
    detect_min_release_age_violation,
    parse_packument_timestamp,
};
pub use registries::{
    BUILTIN_REGISTRIES_BY_PREFIX,
    DEFAULT_JSR_REGISTRY,
    Ecosystem,
    MetadataRequirements,
    NeedsFullMetadataFn,
    NeedsFullMetadataFor,
    RegistryDeclaration,
    RegistryPrefixes,
    RegistryPublicationTime,
    allow_missing_release_time,
};
pub use release_tool::{
    ReleaseToolArchitecture,
    ReleaseToolEntry,
    ReleaseToolFile,
    ReleaseToolOverride,
    ReleaseToolSystem,
};
pub use resolve::{
    CurrentPkg,
    DependencyManifest,
    GuardExhaustionPolicy,
    LatestInfo,
    LatestQuery,
    LockedPackagePolicy,
    MetadataRefresh,
    NonDeprecatedAlternative,
    PackageVersionGuard,
    PackageVersionGuardDecision,
    PackageVersionGuardError,
    PackageVersionGuardFuture,
    PkgResolutionId,
    ResolutionPolicyOptions,
    ResolutionRefreshOptions,
    ResolveError,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    ResolvedPackageInfo,
    Resolver,
    ResolverProjectOptions,
    ResolverSpecifierOptions,
    SharedDependencyManifest,
    TrustIgnoreAfter,
    UpdateBehavior,
    VersionSelectionOptions,
    WantedDependency,
    WorkspacePackage,
    WorkspacePackages,
    WorkspacePackagesByVersion,
    lag_minutes,
    resolve_package_version,
};
pub use unsupported_protocol::UnsupportedProtocolError;
pub use variant_platforms::{
    OfflineRuntimeRefreshError,
    VariantPlatforms,
};
pub use verifier::{
    PlannedCanonicalFetches,
    ResolutionPolicyViolation,
    ResolutionVerification,
    ResolutionVerifier,
    VerifyCtx,
    VerifyFuture,
};

mod calc_version_range;
mod errors;
mod infer_range_spec_style;
mod network_policy;
mod package_extension;
mod peer_range;
mod policy;
mod preferred_versions;
mod publish_time;
mod registries;
mod release_tool;
mod resolve;
mod unsupported_protocol;
mod variant_platforms;
mod verifier;

#[cfg(test)]
mod tests;
