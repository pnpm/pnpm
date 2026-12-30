use super::resolution_result::registry_response_status;
use crate::{
    errors::{
        AllVersionsBlockedError,
        GuardRepickLimitError,
    },
    pick_package::{
        PackageMetaCache,
        PickPackageContext,
        PickPackageError,
        PickPackageOptions,
        PickPackageResult,
        pick_package,
    },
    pick_package_from_meta::RegistryPackageSpec,
    registry_url::to_registry_url,
    trust_checks::{
        TrustCheckOptions,
        TrustViolation,
        fail_if_trust_downgraded,
    },
};
use pnpm_network::{
    ThrottledClient,
    redact_and_sanitize,
};
use pnpm_registry::{
    Package,
    PackageVersion,
};
use pnpm_resolving_resolver_base::{
    GuardExhaustionPolicy,
    PackageVersionGuardDecision,
    RegistryResponseError,
    RegistryResponseErrorOptions,
    ResolveError,
    ResolveOptions,
    UpdateBehavior,
};
use std::sync::Arc;

/// Picker output threaded through to [`build_resolve_result`](super::resolution_result::build_resolve_result).
/// `meta` is shared as [`Arc<Package>`] to avoid deep-cloning the
/// full packument (with all versions) on every pick.
pub(crate) struct PickedFromRegistry {
    pub(crate) meta: std::sync::Arc<Package>,
    pub(crate) version: std::sync::Arc<PackageVersion>,
    /// Newer candidates the `trustPolicy: no-downgrade` check set aside
    /// before `version`, in the order they were picked.
    pub(crate) trust_downgrades_skipped: Vec<String>,
}

/// Outcome of a registry pick.
pub(crate) enum RegistryPick {
    Picked(PickedFromRegistry),
    /// The registry served the packument but no published version satisfied
    /// the request. The packument comes along because
    /// [`NoMatchingVersionError`](pnpm_resolving_resolver_base::NoMatchingVersionError) reports what *is* published.
    NoMatchingVersion(std::sync::Arc<Package>),
}

pub(crate) struct PickFromRegistryOptions<'a> {
    pub registry: &'a str,
    pub spec: &'a RegistryPackageSpec,
    pub preferred_version_selectors: Option<&'a pnpm_resolving_resolver_base::VersionSelectors>,
    pub pick_lowest_version: bool,
    /// Set when the `latest` dist-tag competes with the requested spec.
    pub latest_tag: Option<LatestTagCandidates<'a>>,
    pub checks: CandidateChecks<'a>,
    pub policy: crate::PackagePickPolicy<'a>,
    pub request: crate::MetadataPickRequest,
}

impl<'a> PickFromRegistryOptions<'a> {
    pub(crate) fn new(
        registry: &'a str,
        spec: &'a RegistryPackageSpec,
        opts: &'a ResolveOptions,
        preferred_version_selectors: Option<&'a pnpm_resolving_resolver_base::VersionSelectors>,
        optional: bool,
        trust_check: Option<TrustCheckOptions<'a>>,
    ) -> Self {
        Self {
            registry,
            spec,
            preferred_version_selectors,
            pick_lowest_version: opts.version.pick_lowest_version,
            latest_tag: (opts.refresh.update == UpdateBehavior::Latest).then_some(
                LatestTagCandidates {
                    current_version: opts.version.latest_current_version.as_ref(),
                },
            ),
            checks: CandidateChecks::new(&opts.policy, trust_check),
            policy: crate::PackagePickPolicy {
                published_by: opts.policy.published_by,
                fallback_published_by: opts.policy.fallback_published_by,
                published_by_exclude: opts.policy.published_by_exclude.as_ref(),
                latest_fallback: crate::LatestFallback::for_resolution(spec, opts),
                trust_policy: opts.policy.trust_policy,
            },
            request: crate::MetadataPickRequest {
                dry_run: opts.refresh.dry_run,
                optional,
                refresh_metadata: opts.refresh.refreshes_metadata(),
                metadata_max_age: opts.refresh.metadata.max_age(),
                update_checksums: opts.refresh.update_checksums
                    || opts.refresh.update == UpdateBehavior::Patches,
            },
        }
    }
}

/// The dist-tags that compete with the requested spec on an update to latest.
#[derive(Clone, Copy)]
pub(crate) struct LatestTagCandidates<'a> {
    /// An installed prerelease whose prerelease channel's dist-tag competes
    /// alongside `latest`.
    pub current_version: Option<&'a node_semver::Version>,
}

/// Checks that can set a picked candidate aside so the picker tries the
/// next matching version.
pub(crate) struct CandidateChecks<'a> {
    pub package_version_guard:
        Option<&'a Arc<dyn pnpm_resolving_resolver_base::PackageVersionGuard>>,
    /// The `trustPolicy: no-downgrade` check, when it applies to this pick.
    /// A candidate it rejects as a trust downgrade is set aside the way a
    /// guard rejection is, and the first downgrade is the error when no
    /// candidate is left.
    pub trust_check: Option<TrustCheckOptions<'a>>,
}

impl<'a> CandidateChecks<'a> {
    pub(crate) fn new(
        policy: &'a pnpm_resolving_resolver_base::ResolutionPolicyOptions,
        trust_check: Option<TrustCheckOptions<'a>>,
    ) -> Self {
        CandidateChecks {
            package_version_guard: policy.package_version_guard.as_ref(),
            trust_check,
        }
    }
}

/// Upper bound on guard rejections for one package before the resolver
/// gives up. Far beyond any realistic run of consecutive blocked
/// versions, so it only fires on a pathological/hostile packument.
pub(super) const GUARD_REPICK_LIMIT: usize = 1000;

pub(super) fn pick_options<'o>(
    opts: &'o PickFromRegistryOptions<'o>,
    blocked_versions: &'o std::collections::HashSet<String>,
) -> PickPackageOptions<'o> {
    PickPackageOptions {
        registry: opts.registry,
        preferred_version_selectors: opts.preferred_version_selectors,
        pick_lowest_version: opts.pick_lowest_version,
        include_latest_tag: opts.latest_tag.is_some(),
        current_version: opts.latest_tag.and_then(|latest_tag| latest_tag.current_version),
        blocked_versions: (!blocked_versions.is_empty()).then_some(blocked_versions),
        policy: opts.policy,
        request: opts.request,
    }
}

pub(super) fn all_versions_blocked(name: String, reason: String) -> ResolveError {
    Box::new(AllVersionsBlockedError { name, reason })
}

pub(crate) async fn pick_from_registry_with_guard<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    opts: PickFromRegistryOptions<'_>,
) -> Result<RegistryPick, ResolveError> {
    let mut blocked_versions = std::collections::HashSet::new();
    let mut last_rejection: Option<String> = None;
    // The first candidate the guard turned down, i.e. the one the picker
    // would have returned with no guard at all.
    let mut first_rejected: Option<PickedFromRegistry> = None;
    let mut trust = TrustRejections::default();
    loop {
        let pick_result = pick_package(ctx, opts.spec, &pick_options(&opts, &blocked_versions))
            .await
            .map_err(|err| map_pick_error(ctx, &opts, err))?;

        let Some(version) = pick_result.picked_package else {
            return trust.no_candidate_left(
                &opts,
                last_rejection,
                first_rejected,
                pick_result.meta,
            );
        };
        let version_str = version.version.to_string();
        if trust.set_aside(&opts.checks, &pick_result.meta, &version, &mut blocked_versions)? {
            continue;
        }

        let Some(guard) = opts.checks.package_version_guard else {
            return Ok(RegistryPick::Picked(trust.picked(pick_result.meta, version)));
        };

        let PackageVersionGuardDecision::Reject { reason } =
            guard.check(&opts.spec.name, &version_str).await?
        else {
            return Ok(RegistryPick::Picked(trust.picked(pick_result.meta, version)));
        };
        log_guard_rejection(&opts.spec.name, &version_str, &reason);
        // Block by the *packument key*, which the next pick filters on. It
        // usually equals the parsed manifest version, but a registry that
        // serves a key differing from the manifest's `version` field would
        // otherwise never get the candidate excluded, re-selecting it
        // forever and wrongly reporting every version blocked when a lower
        // one is still fine.
        let blocked_key = blocked_packument_key(&pick_result.meta, &version, &version_str);
        if let Some(stop) = repick_limit_reached(&mut blocked_versions, blocked_key) {
            return trust.exhausted(&opts, first_rejected, reason, stop.into_error());
        }
        last_rejection = Some(reason);
        first_rejected.get_or_insert(PickedFromRegistry {
            meta: pick_result.meta,
            version,
            trust_downgrades_skipped: Vec::new(),
        });
    }
}

/// [`pick_package`] for a caller that names a version ahead of the install
/// that will resolve it: a candidate `trust_check` rejects as a trust
/// downgrade is set aside, as the install sets it aside.
///
/// The result is the first pick when no candidate passes the check, or when
/// the check cannot run. The install repeats the check, and its error is the
/// one to report.
pub async fn pick_trusted_package<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    spec: &RegistryPackageSpec,
    opts: &PickPackageOptions<'_>,
    trust_check: Option<TrustCheckOptions<'_>>,
) -> Result<PickPackageResult, PickPackageError> {
    let first_pick = pick_package(ctx, spec, opts).await?;
    let Some(first_version) = &first_pick.picked_package else {
        return Ok(first_pick);
    };
    let checks = CandidateChecks { package_version_guard: None, trust_check };
    let mut blocked_versions = opts.blocked_versions.cloned().unwrap_or_default();
    let mut trust = TrustRejections::default();
    let mut meta = Arc::clone(&first_pick.meta);
    let mut version = Arc::clone(first_version);
    loop {
        match trust.set_aside(&checks, &meta, &version, &mut blocked_versions) {
            Ok(true) => {}
            Ok(false) => {
                let picked = trust.picked(meta, version);
                warn_once_on_trust_downgrade_fallback(
                    ctx.metadata.http.http_client,
                    &spec.name,
                    &picked,
                );
                return Ok(PickPackageResult {
                    meta: picked.meta,
                    picked_package: Some(picked.version),
                });
            }
            Err(_) => return Ok(first_pick),
        }
        let repick_opts = PickPackageOptions { blocked_versions: Some(&blocked_versions), ..*opts };
        let repick = pick_package(ctx, spec, &repick_opts).await?;
        let Some(next_version) = repick.picked_package else {
            return Ok(first_pick);
        };
        meta = repick.meta;
        version = next_version;
    }
}

/// Candidates the `trustPolicy: no-downgrade` check set aside during one
/// pick.
#[derive(Default)]
struct TrustRejections {
    full_meta: Option<Arc<Package>>,
    first_downgrade: Option<TrustViolation>,
    rejected_versions: Vec<String>,
}

impl TrustRejections {
    /// The guarded pick's answer once the picker has no candidate left. With
    /// no prior rejection this is the ordinary "no matching version" outcome.
    /// Once the guard has rejected every match, the guard's own policy
    /// decides, and a failure names the guard rather than blaming the range
    /// the user wrote. Once only the trust check has, its first downgrade is
    /// the error.
    fn no_candidate_left(
        self,
        opts: &PickFromRegistryOptions<'_>,
        last_rejection: Option<String>,
        first_rejected: Option<PickedFromRegistry>,
        meta: Arc<Package>,
    ) -> Result<RegistryPick, ResolveError> {
        if let Some(reason) = last_rejection {
            return self.exhausted(opts, first_rejected, reason, all_versions_blocked);
        }
        match self.first_downgrade {
            Some(downgrade) => Err(Box::new(downgrade)),
            None => Ok(RegistryPick::NoMatchingVersion(meta)),
        }
    }

    /// Runs the trust check on `version` and reports whether it was set
    /// aside. A check failure other than a downgrade, or reaching the
    /// re-pick cap, is an error.
    fn set_aside(
        &mut self,
        checks: &CandidateChecks<'_>,
        meta: &Arc<Package>,
        version: &Arc<PackageVersion>,
        blocked_versions: &mut std::collections::HashSet<String>,
    ) -> Result<bool, ResolveError> {
        let Some(trust_check) = &checks.trust_check else {
            return Ok(false);
        };
        // The first pick runs with nothing blocked, so its packument holds
        // the whole publish history every candidate is judged by.
        let full_meta = self.full_meta.get_or_insert_with(|| Arc::clone(meta));
        let version_str = version.version.to_string();
        let downgrade =
            match fail_if_trust_downgraded(full_meta.as_ref(), &version_str, trust_check) {
                Ok(()) => return Ok(false),
                Err(downgrade @ TrustViolation::TrustDowngrade { .. }) => downgrade,
                Err(violation) => return Err(Box::new(violation)),
            };
        let blocked_key = blocked_packument_key(meta, version, &version_str);
        if repick_limit_reached(blocked_versions, blocked_key).is_some() {
            return Err(Box::new(self.first_downgrade.take().unwrap_or(downgrade)));
        }
        self.rejected_versions.push(version_str);
        self.first_downgrade.get_or_insert(downgrade);
        Ok(true)
    }

    /// The accepted candidate. After a trust fallback it carries the
    /// packument from before any version was set aside, so the result
    /// reports the same `latest` it would have without the fallback.
    fn picked(self, meta: Arc<Package>, version: Arc<PackageVersion>) -> PickedFromRegistry {
        let meta = match self.full_meta {
            Some(full_meta) if !self.rejected_versions.is_empty() => full_meta,
            _ => meta,
        };
        PickedFromRegistry { meta, version, trust_downgrades_skipped: self.rejected_versions }
    }

    /// [`exhausted`] for a guarded pick, with a guard-rejected candidate it
    /// keeps carrying what the trust check set aside before it.
    fn exhausted(
        self,
        opts: &PickFromRegistryOptions<'_>,
        first_rejected: Option<PickedFromRegistry>,
        reason: String,
        fail: impl FnOnce(String, String) -> ResolveError,
    ) -> Result<RegistryPick, ResolveError> {
        match exhausted(opts, first_rejected, reason, fail)? {
            RegistryPick::Picked(picked) => {
                Ok(RegistryPick::Picked(self.picked(picked.meta, picked.version)))
            }
            no_match @ RegistryPick::NoMatchingVersion(_) => Ok(no_match),
        }
    }
}

const MAX_WARNED_TRUST_DOWNGRADE_FALLBACKS: usize = 1024;
const MAX_SKIPPED_VERSIONS_IN_WARNING: usize = 5;
static WARNED_TRUST_DOWNGRADE_FALLBACKS: std::sync::LazyLock<
    std::sync::Mutex<indexmap::IndexSet<String>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(indexmap::IndexSet::new()));

/// Warns once per `name@picked` that the trust check skipped newer
/// candidates, naming at most [`MAX_SKIPPED_VERSIONS_IN_WARNING`] of them.
pub(crate) fn warn_once_on_trust_downgrade_fallback(
    http_client: &ThrottledClient,
    name: &str,
    picked: &PickedFromRegistry,
) {
    if picked.trust_downgrades_skipped.is_empty() {
        return;
    }
    let picked_version = picked.version.version.to_string();
    let key = format!("{name}@{picked_version}");
    if !crate::warn_once::first_warning(
        &WARNED_TRUST_DOWNGRADE_FALLBACKS,
        key,
        MAX_WARNED_TRUST_DOWNGRADE_FALLBACKS,
    ) {
        return;
    }
    let skipped_versions = &picked.trust_downgrades_skipped;
    let listed = skipped_versions
        .iter()
        .take(MAX_SKIPPED_VERSIONS_IN_WARNING)
        .map(|version| format!("{name}@{version}"))
        .collect::<Vec<_>>()
        .join(", ");
    let skipped = match skipped_versions.len().saturating_sub(MAX_SKIPPED_VERSIONS_IN_WARNING) {
        0 => listed,
        more => format!("{listed} and {more} more"),
    };
    http_client.warn(&format!(
        "Skipped trust downgrades rejected by trustPolicy: {skipped}. Resolved {name}@{picked_version} instead.",
    ));
}

/// Why the guard loop stops re-picking.
pub(super) enum RepickStop {
    /// The picker re-selected a key that was already blocked, so it cannot
    /// be excluded: every match really is blocked.
    AllBlocked,
    /// The cap on re-picks was reached. It bounds work rather than proving
    /// every version is blocked, so it carries its own error for a guard
    /// that demands a clean candidate.
    LimitReached,
}

impl RepickStop {
    pub(super) fn into_error(self) -> fn(String, String) -> ResolveError {
        match self {
            RepickStop::AllBlocked => {
                |name, reason| Box::new(AllVersionsBlockedError { name, reason })
            }
            RepickStop::LimitReached => |name, reason| {
                Box::new(GuardRepickLimitError { name, limit: GUARD_REPICK_LIMIT, reason })
            },
        }
    }
}

/// Record one blocked key, reporting why the loop must stop when it must.
///
/// Each rejection re-runs the picker over the packument, so an unbounded run
/// is O(versions²). The cap sits well above any real run of consecutive
/// rejected versions, to bound the work a hostile packument can force.
pub(super) fn repick_limit_reached(
    blocked_versions: &mut std::collections::HashSet<String>,
    blocked_key: String,
) -> Option<RepickStop> {
    if !blocked_versions.insert(blocked_key) {
        return Some(RepickStop::AllBlocked);
    }
    (blocked_versions.len() >= GUARD_REPICK_LIMIT).then_some(RepickStop::LimitReached)
}

/// The packument key for a picked version, so the guard loop can block the
/// exact entry the next pick filters on. Fast-paths the common case where
/// the parsed manifest version is itself the key; only falls back to
/// locating the key by identity when a registry served a mismatched key.
pub(super) fn blocked_packument_key(
    meta: &Package,
    picked: &Arc<PackageVersion>,
    version_str: &str,
) -> String {
    if meta.versions.contains_key(version_str) {
        return version_str.to_string();
    }
    meta.versions
        .keys()
        .find(|key| meta.versions.get(key).is_some_and(|candidate| Arc::ptr_eq(&candidate, picked)))
        .cloned()
        .unwrap_or_else(|| version_str.to_string())
}

/// Answer a request the picker gave up on (every matching version rejected,
/// or the re-pick cap reached first) per the guard's
/// [`GuardExhaustionPolicy`]. `fail` builds the error naming which of the two
/// it was, for a guard whose rejections are a hard requirement.
pub(super) fn exhausted(
    opts: &PickFromRegistryOptions<'_>,
    first_rejected: Option<PickedFromRegistry>,
    reason: String,
    fail: impl FnOnce(String, String) -> ResolveError,
) -> Result<RegistryPick, ResolveError> {
    let accepts_rejected = opts.checks.package_version_guard.is_some_and(|guard| {
        guard.exhaustion_policy() == GuardExhaustionPolicy::AcceptRejected
    });
    match first_rejected.filter(|_| accepts_rejected) {
        Some(picked) => {
            tracing::debug!(
                target: "pnpm_resolving_npm_resolver",
                name = %opts.spec.name,
                version = %picked.version.version,
                reason = %reason,
                "every matching version was rejected by the resolver guard; keeping the unguarded pick",
            );
            Ok(RegistryPick::Picked(picked))
        }
        None => Err(fail(opts.spec.name.clone(), reason)),
    }
}

/// Box a picker failure for the resolver chain, restating a non-2xx registry
/// answer as [`RegistryResponseError`]. Without that the transport-level
/// message ("HTTP status client error (404 Not Found) for url ...") is all the
/// user sees: no `ERR_PNPM_FETCH_404`, and no hint that a 404 from a private
/// registry is often really an authorization failure.
pub(super) fn map_pick_error<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    opts: &PickFromRegistryOptions<'_>,
    error: PickPackageError,
) -> ResolveError {
    let Some(status) = registry_response_status(&error) else {
        return Box::new(error);
    };
    let url = to_registry_url(opts.registry, &opts.spec.name);
    // Look the credential up with the URL the fetch itself used. An inline
    // `user:pass@` is exactly what `AuthHeaders` turns into a Basic header, so
    // redacting before the lookup would report "no authorization header was
    // set" for the registries that most certainly carry one.
    let auth_header_value =
        ctx.metadata.http.auth_headers.for_url_with_package(&url, Some(&opts.spec.name));
    Box::new(RegistryResponseError::new(RegistryResponseErrorOptions {
        url: &redact_and_sanitize(&url),
        status: status.as_u16(),
        status_text: status.canonical_reason().unwrap_or_default(),
        pkg_name: &opts.spec.name,
        auth_header_value: auth_header_value.as_deref(),
    }))
}

pub(super) fn log_guard_rejection(name: &str, version_str: &str, reason: &str) {
    tracing::debug!(
        target: "pnpm_resolving_npm_resolver",
        name = %name,
        version = %version_str,
        reason = %reason,
        "package version rejected by resolver guard",
    );
}
