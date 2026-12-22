//! Cache+fetch orchestration around [`pick_package_from_meta`](crate::pick_package_from_meta::pick_package_from_meta).
//!
//! Resolves a [`RegistryPackageSpec`] to a single
//! [`PackageVersion`] by:
//!
//! 1. Consulting an in-memory [`PackageMetaCache`].
//! 2. Falling back to the on-disk JSONL mirror managed by
//!    [`crate::mirror`].
//! 3. Issuing a conditional GET against the registry when neither
//!    cache satisfies the request, using
//!    [`crate::fetch_full_metadata_cached()`] which threads `If-None-Match`
//!    and `If-Modified-Since` off the mirror's header line.
//! 4. Handing the resolved packument to [`pick_package_from_meta`](crate::pick_package_from_meta::pick_package_from_meta)
//!    for the actual version pick.
//!
//! Full vs. abbreviated metadata is selected per call from
//! `opts.optional || ctx.full_metadata`. The orchestrator wires the
//! choice through to the
//! mirror directory ([`crate::mirror::ABBREVIATED_META_DIR`] vs. [`crate::mirror::FULL_META_DIR`]),
//! the in-memory cache key (`:full` suffix when full), and the
//! `Accept` header on the registry request. When `published_by` is
//! active and the picker ends up with abbreviated metadata that
//! lacks the per-version `time` map, the orchestrator transparently
//! upgrades to full metadata via a follow-up fetch so the
//! `minimumReleaseAge` check runs against real timestamps instead of
//! silently degrading to its warn-and-skip fallback (see
//! [`maybe_upgrade_abbreviated_meta_for_release_age`](release_age_upgrade::maybe_upgrade_abbreviated_meta_for_release_age)).
//!
//! Concurrency: the post-cache-miss flow is serialized per mirror path
//! so concurrent picks for the same package coalesce
//! into a single network fetch, the rest wait, then re-check the
//! in-memory cache that the winner just populated and short-circuit
//! without hitting the registry. This is done via
//! [`PackumentFetchLocker`], which owns per-key semaphores and is
//! threaded through [`MetadataRequestContext::fetch_locker`].

pub use errors::PickPackageError;
pub use mirror_persistence::{
    MirrorPersistError,
    persist_meta_to_mirror,
};
pub use options::{
    MAX_PNPR_FORMAT_RELEASE_AGE_MINUTES,
    MetadataCachePolicy,
    MetadataPickRequest,
    MetadataRequestContext,
    PackagePickPolicy,
    PickPackageContext,
    PickPackageOptions,
    PnprFormatPolicy,
};

pub use metadata_cache::{
    CachedPackument,
    InMemoryPackageMetaCache,
    PackageMetaCache,
    PackumentFetchLocker,
    PackumentSource,
    PickedManifestCache,
    retain_packument_caches_at_exit,
    shared_in_memory_cache,
    shared_packument_fetch_locker,
    shared_picked_manifest_cache,
};

pub use offline_store::OfflineStoreView;

pub(crate) use mirror_persistence::{
    SkippedTimeCheck,
    UndatedSubject,
    warn_missing_time_once,
};
pub(crate) use release_records::{
    AccessCheck,
    RecordDiskAccess,
    ReleaseRecordError,
    ReleaseRecordRequest,
};

mod cache_hit;

mod errors;

mod options;

mod offline_store;
mod state;

mod mirror_pick;

mod fetch_pick;

mod mirror_persistence;
use mirror_persistence::{
    get_file_mtime,
    metadata_cache_key,
    validate_package_name,
};

mod release_age_upgrade;
mod release_records;
mod route;
use release_age_upgrade::{
    UpgradeOutcome,
    maybe_upgrade_abbreviated_meta_for_release_age,
};
use route::DiskFirst;

mod version_pick;
use cache_hit::handle_cache_hit;
use state::PickState;
use version_pick::{
    PickerOpts,
    pick_from_meta,
    pick_from_meta_fast,
    pick_from_meta_offline,
};

mod metadata_cache;

use crate::{
    FetchMetadataError,
    mirror::{
        MirrorProbe,
        get_pkg_mirror_path,
        save_meta_indexed,
    },
    pick_package_from_meta::{
        PickPackageFromMetaOptions,
        RegistryPackageSpec,
        RegistryPackageSpecType,
        UndatedVersions,
        cached_meta_misses_preferred_version,
        dominant_lockfile_version,
        filter_pkg_metadata_versions,
        pick_lowest_version_by_version_range,
        pick_package_from_meta,
        pick_stable_cached_range_version,
        pick_version_by_version_range,
    },
};
use dashmap::{
    DashMap,
    DashSet,
};
use derive_more::{
    Display,
    Error,
};
use jiff::Timestamp;
use miette::Diagnostic;
use pnpm_network::MetadataCacheScope;
use pnpm_registry::{
    Package,
    PackageVersion,
};
use pnpm_resolving_resolver_base::{
    TrustPolicy,
    VersionSelectors,
    parse_packument_timestamp,
};
use pnpm_version_policy::PackageVersionPolicy;
use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Arc,
        Mutex,
    },
};
use tokio::sync::Semaphore;

/// Outcome of a successful [`pick_package`] call. `meta` is shared as
/// [`Arc<Package>`] so a hit on the in-memory cache doesn't
/// deep-clone the packument; the upgrade-on-release-age path
/// rebuilds the `Arc` only when it actually replaces the body.
#[derive(Debug)]
pub struct PickPackageResult {
    pub meta: Arc<Package>,
    pub picked_package: Option<Arc<PackageVersion>>,
}

/// Resolve `spec` to a [`PackageVersion`] backed by the registry
/// metadata at `opts.registry`.
///
/// The orchestrator walks four layers before the network:
///
/// 1. **In-memory cache** ([`PackageMetaCache`]).
/// 2. **Offline / pickLowestVersion / preferOffline disk read**.
/// 3. **Version-spec fast path**: if the spec is a pinned version
///    and `include_latest_tag` is off, an on-disk cache that
///    contains that exact version satisfies the call without
///    refetching.
/// 4. **publishedBy mtime shortcut**: if the mirror file was written
///    after the maturity cutoff, reuse it before attempting another
///    conditional fetch.
pub async fn pick_package<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    spec: &RegistryPackageSpec,
    opts: &PickPackageOptions<'_>,
) -> Result<PickPackageResult, PickPackageError> {
    check_pnpr_format_release_age(ctx, opts.registry)?;
    let result = pick_from_metadata(ctx, spec, opts).await?;
    let picked_package = match result.picked_package {
        Some(version) => Some(
            release_records::with_release_record(
                ctx,
                opts.registry,
                version,
                spec.revision.as_ref(),
                || access_check(ctx, spec, opts),
            )
            .await?,
        ),
        None => None,
    };
    Ok(PickPackageResult { picked_package, ..result })
}

/// Whether this install has checked the caller's read access with the
/// registry: the package document was fetched (or revalidated) from it this
/// install. A mirror fast path answers the pick with no request, and then a
/// persisted caller-gated release record must not be reused without one.
/// Tracked in the install-scoped fetch locker, not the metadata cache, which
/// may be shared across installs.
fn access_check<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    spec: &RegistryPackageSpec,
    opts: &PickPackageOptions<'_>,
) -> release_records::AccessCheck {
    let (_, cache_key) = PickState::route_scope_and_key(ctx, spec, opts);
    if ctx.metadata.fetch_locker.registry_verified_this_install(&cache_key) {
        release_records::AccessCheck::RegistryThisInstall
    } else {
        release_records::AccessCheck::NotThisInstall
    }
}

/// Whether `registry` is declared `serverType: pnpr`, so its abbreviated
/// metadata is read in pnpr's own format.
pub(crate) fn serves_pnpr_format<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    registry: &str,
) -> bool {
    ctx.pnpr_format.is_some_and(|policy| {
        pnpm_lockfile::registry_server_type(policy.registry_options, registry)
            == Some(pnpm_lockfile::RegistryServerType::Pnpr)
    })
}

/// Refuse a `minimumReleaseAge` that pnpr's own package document cannot
/// answer for, before reading one from `registry`.
fn check_pnpr_format_release_age<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    registry: &str,
) -> Result<(), PickPackageError> {
    let minutes = ctx.pnpr_format.and_then(|policy| policy.minimum_release_age);
    match minutes {
        Some(minutes)
            if minutes > MAX_PNPR_FORMAT_RELEASE_AGE_MINUTES
                && serves_pnpr_format(ctx, registry) =>
        {
            Err(PickPackageError::UnsupportedMinimumReleaseAge {
                minutes,
                registry: pnpm_network::redact_url_for_display(registry),
            })
        }
        _ => Ok(()),
    }
}

/// [`pick_package`] before the picked version's release record is read.
async fn pick_from_metadata<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    spec: &RegistryPackageSpec,
    opts: &PickPackageOptions<'_>,
) -> Result<PickPackageResult, PickPackageError> {
    validate_package_name(&spec.name)?;
    let state = PickState::new(ctx, spec, opts);
    let mut mirror_probe = MirrorProbe::Unprobed;
    let epoch_before = ctx.metadata.fetch_locker.mirror_epoch(&state.cache_key);

    // 1. In-memory cache.
    if let Some(result) = state.cached_pick(ctx, spec, opts, &mut mirror_probe).await? {
        return Ok(result);
    }

    // Read-only mirror fast paths, tried *before* the per-name fetch
    // semaphore: a version-pinned pick (or a publishedBy-fresh mirror)
    // needs no fetch exclusivity, and queueing it behind a concurrent
    // fetch of the same name serialized large workspace resolutions
    // behind a handful of slow revalidations. Concurrent same-name
    // callers may briefly duplicate a disk read; the mem-cache
    // promotion inside each path keeps that a one-wave cost.
    let mut disk_meta: Option<Arc<Package>> = None;
    if let Some(result) =
        state.mirror_fast_paths(ctx, spec, opts, &mut disk_meta, &mut mirror_probe).await
    {
        return Ok(result);
    }

    let limit = ctx.metadata.fetch_locker.limit_for(&state.cache_key);
    let _permit = limit.acquire().await.expect("packument fetch semaphore should not be closed");
    // Drop pre-permit mirror state only when another permit holder bumped
    // `mirror_epoch` (i.e. could have rewritten the mirror while we probed or
    // waited).
    if ctx.metadata.fetch_locker.mirror_state_stale(&state.cache_key, epoch_before) {
        disk_meta = None;
        mirror_probe = MirrorProbe::Unprobed;
    }

    // Re-check in-memory cache after acquiring the permit, the
    // previous permit holder may have just populated it.
    if let Some(result) = state.cached_pick(ctx, spec, opts, &mut mirror_probe).await? {
        return Ok(result);
    }

    // 2. Offline / pickLowestVersion / preferOffline disk read.
    let disk_first = match DiskFirst::decide(
        ctx.cache_policy.network,
        opts.pick_lowest_version,
        state.cache_use.revalidate_mirror,
    ) {
        DiskFirst::Never => false,
        DiskFirst::Always => true,
        DiskFirst::UnlessUncacheable => state.mirror_may_answer(ctx, &mut mirror_probe).await,
    };
    if disk_first
        && let Some(result) =
            state.offline_disk_pick(ctx, spec, opts, &mut disk_meta, &mut mirror_probe).await?
    {
        return Ok(result);
    }

    state.fetch_and_pick(ctx, spec, opts, disk_meta, &mirror_probe).await
}

#[cfg(test)]
mod tests;
