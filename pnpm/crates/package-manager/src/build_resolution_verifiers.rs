//! Build the per-install list of [`ResolutionVerifier`]s the lockfile
//! gate fans out across.
//!
//! Returning `Vec<Arc<dyn ResolutionVerifier>>` matches the runner's
//! input shape ([`pnpm_lockfile_verification::verify_lockfile_resolutions()`])
//! and lets the install path skip the call entirely when the vec is
//! empty (the runner is a no-op on `&[]`).
//!
//! The verifier list is built from the install's config fields just
//! before the lockfile-resolution gate runs over it.

use std::{
    collections::HashMap,
    sync::Arc,
};

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::{
    Config,
    TrustPolicy,
    version_policy::{
        PackageVersionPolicy,
        VersionPolicyError,
        create_package_version_policy,
    },
};
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_resolving_npm_resolver::{
    CreateNpmResolutionVerifierOptions,
    MergeNamedRegistriesError,
    ObservedDistStats,
    PackageMetaCache,
    VerificationArtifacts,
    VerifierLookups,
    create_npm_resolution_verifier,
    merge_named_registries,
};
use pnpm_resolving_resolver_base::{
    PlannedCanonicalFetches,
    ResolutionVerifier,
};

/// Error from [`build_resolution_verifiers`]. Wraps the inner error so
/// the install command can route the diagnostic code without
/// re-wrapping.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum BuildVerifiersError {
    /// `minimumReleaseAgeExclude` had an invalid pattern.
    #[display("Invalid value in minimumReleaseAgeExclude: {source}")]
    #[diagnostic(code(ERR_PNPM_INVALID_MINIMUM_RELEASE_AGE_EXCLUDE))]
    InvalidMinimumReleaseAgeExclude {
        #[error(source)]
        source: VersionPolicyError,
    },

    /// `namedRegistries` had a reserved name or an unusable URL.
    ///
    /// Surfaced here because verifiers are built before the resolver
    /// chain that also validates this, and on the frozen path that
    /// chain never runs at all.
    #[diagnostic(transparent)]
    InvalidNamedRegistries {
        #[error(source)]
        source: MergeNamedRegistriesError,
    },

    /// `trustPolicyExclude` had an invalid pattern.
    #[display("Invalid value in trustPolicyExclude: {source}")]
    #[diagnostic(code(ERR_PNPM_INVALID_TRUST_POLICY_EXCLUDE))]
    InvalidTrustPolicyExclude {
        #[error(source)]
        source: VersionPolicyError,
    },
}

/// Assemble the verifier list for this install. The npm verifier is
/// always included (it enforces the tarball-URL binding regardless of
/// policy configuration) so the list is non-empty.
///
/// `meta_cache` is the optional per-install packument cache shared
/// with the resolver. When provided, the verifier reads it before
/// fetching: a `(registry, name)` the resolver already pulled
/// during the same install yields the cached document instead of a
/// fresh round-trip. Pass `None` from contexts where no resolver
/// runs alongside (the frozen-install path, unit tests).
///
/// `observed_dist_stats` is the optional [`ObservedDistStats`] sink
/// the npm verifier fills with each verified entry's `dist` work
/// statistics; pass `None` when the caller has no use for them.
///
/// `lookups` shares the npm verifier's registry lookups with the
/// verifiers of other installs; see [`VerifierLookups`].
pub fn build_resolution_verifiers(
    config: &Config,
    http_client: Arc<ThrottledClient>,
    meta_cache: Option<Arc<dyn PackageMetaCache>>,
    auth_override: Option<Arc<AuthHeaders>>,
    observed_dist_stats: Option<ObservedDistStats>,
    planned_canonical_fetches: Option<PlannedCanonicalFetches>,
    lookups: Option<VerifierLookups>,
) -> Result<Vec<Arc<dyn ResolutionVerifier>>, BuildVerifiersError> {
    build_resolution_verifiers_with_artifacts(
        config,
        http_client,
        meta_cache,
        auth_override,
        VerificationArtifacts {
            observed_stats: observed_dist_stats,
            canonical_fetches: planned_canonical_fetches,
            lookups,
            published_tarball_mapper: None,
            reverse_routed_tarball_url: None,
        },
    )
}

pub fn build_resolution_verifiers_with_artifacts(
    config: &Config,
    http_client: Arc<ThrottledClient>,
    meta_cache: Option<Arc<dyn PackageMetaCache>>,
    auth_override: Option<Arc<AuthHeaders>>,
    artifacts: VerificationArtifacts,
) -> Result<Vec<Arc<dyn ResolutionVerifier>>, BuildVerifiersError> {
    let (min_age_exclude, trust_exclude, registries, registries_by_prefix) =
        verifier_policies(config)?;
    let opts = CreateNpmResolutionVerifierOptions {
        registries,
        registries_by_prefix,
        registry_options_by_url: Some(config.registry_options_by_url.clone()),
        now: config.reference_time,
        release_age: pnpm_resolving_npm_resolver::VerificationReleaseAgeOptions {
            minimum_minutes: config.resolved_minimum_release_age(),
            exclude: min_age_exclude,
            exclude_patterns: config.minimum_release_age_exclude.clone().unwrap_or_default(),
        },
        trust: pnpm_resolving_npm_resolver::VerificationTrustOptions {
            policy: match config.trust_policy {
                TrustPolicy::Off => None,
                TrustPolicy::NoDowngrade => Some(TrustPolicy::NoDowngrade),
            },
            exclude: trust_exclude,
            exclude_patterns: config.trust_policy_exclude.clone().unwrap_or_default(),
            ignore_after: config.trust_policy_ignore_after,
        },
        metadata: pnpm_resolving_npm_resolver::VerificationMetadataClient {
            ignore_missing_time_field: config.minimum_release_age_ignore_missing_time,
            http_client,
            auth_headers: auth_override.unwrap_or_else(|| Arc::clone(&config.auth_headers)),
            // Online verifier fetches persist their responses whenever a cache directory is set.
            cache_dir: (config.offline
                || !meta_cache.as_ref().is_some_and(|cache| cache.is_preview_only()))
            .then(|| config.cache_dir.clone()),
            meta_cache,
            offline: config.offline,
            retry_opts: config.retry_opts(),
        },
        artifacts,
    };
    Ok(vec![Arc::new(create_npm_resolution_verifier(opts))])
}

type VerifierPolicies = (
    Option<PackageVersionPolicy>,
    Option<PackageVersionPolicy>,
    HashMap<String, String>,
    HashMap<String, String>,
);

// Validate and merge registry routing before either frozen verification or fresh resolution.
fn verifier_policies(config: &Config) -> Result<VerifierPolicies, BuildVerifiersError> {
    let min_age_exclude = build_policy(
        config.minimum_release_age_exclude.as_deref(),
        BuildVerifiersError::invalid_minimum_release_age_exclude,
    )?;
    let trust_exclude = build_policy(
        config.trust_policy_exclude.as_deref(),
        BuildVerifiersError::invalid_trust_policy_exclude,
    )?;

    let registries: HashMap<String, String> = config
        .resolved_registries()
        .into_iter()
        .collect();

    // Merged here, not inside the verifier, so its name lookup and its
    // tarball-prefix routing see the same set. Validated here too: this runs
    // before the resolver chain that also validates, and on the frozen path
    // that chain never runs.
    let registries_by_prefix = merge_named_registries(
        &config.registries_by_prefix
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
    .map_err(|source| BuildVerifiersError::InvalidNamedRegistries { source })?;

    Ok((min_age_exclude, trust_exclude, registries, registries_by_prefix))
}

fn build_policy(
    patterns: Option<&[String]>,
    wrap_error: fn(VersionPolicyError) -> BuildVerifiersError,
) -> Result<Option<PackageVersionPolicy>, BuildVerifiersError> {
    let Some(patterns) = patterns else { return Ok(None) };
    if patterns.is_empty() {
        return Ok(None);
    }
    create_package_version_policy(patterns).map(Some).map_err(wrap_error)
}

impl BuildVerifiersError {
    fn invalid_minimum_release_age_exclude(source: VersionPolicyError) -> Self {
        BuildVerifiersError::InvalidMinimumReleaseAgeExclude { source }
    }

    fn invalid_trust_policy_exclude(source: VersionPolicyError) -> Self {
        BuildVerifiersError::InvalidTrustPolicyExclude { source }
    }
}

#[cfg(test)]
mod tests;
