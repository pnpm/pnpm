//! The in-memory-cache-hit path of [`super::handle_cache_hit`](super::cache_hit::handle_cache_hit): the
//! release-age upgrade, the plain pick, the offline store adjustment, and
//! the registry-unverified guard.

use super::{
    CachedPackument,
    PackageMetaCache,
    PackumentSource,
    PickPackageContext,
    PickPackageError,
    PickPackageOptions,
    PickPackageResult,
    route::CacheHitCheck,
    state::PickState,
    version_pick::{
        PickerOpts,
        pick_from_meta,
        pick_from_meta_offline,
    },
};
use crate::{
    mirror::MirrorProbe,
    pick_package_from_meta::{
        RegistryPackageSpec,
        pick_stable_cached_range_version,
    },
};
use pnpm_registry::{
    Package,
    PackageVersion,
};
use std::sync::Arc;

/// Shared cache-hit path. Invoked once on the optimistic pre-permit
/// check and once after the per-key permit is acquired (the re-check
/// that lets duplicate concurrent callers short-circuit without
/// re-fetching). Extracting it keeps the two call sites identical so
/// the upgrade-and-persist side-effects can't drift.
///
/// Returns `Ok(None)` when the hit must not be terminal, and the caller
/// falls through to the disk + network flow that replaces the entry:
/// either the entry is a registry-unverified disk promotion (see
/// [`PackageMetaCache::set_unverified`]) whose pick failed and the
/// resolver isn't offline, or the pick hydrated a damaged fragment of
/// the mirror the entry came from.
pub(super) async fn handle_cache_hit<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    state: &PickState<'_>,
    spec: &RegistryPackageSpec,
    opts: &PickPackageOptions<'_>,
    cached: CachedPackument,
    mirror_probe: &mut MirrorProbe,
) -> Result<Option<PickPackageResult>, PickPackageError> {
    let upgrade = state.upgrade_for_release_age(ctx, spec, opts, cached.meta).await?;
    let upgraded = upgrade.upgraded();
    // The upgrade fetch (re)validated the packument against the registry.
    let source = if upgraded { PackumentSource::Registry } else { cached.source };
    let meta = upgrade.meta;
    if upgraded && !opts.request.dry_run {
        ctx.metadata.fetch_locker.mark_registry_verified(state.cache_key.clone());
        ctx.metadata.meta_cache.set(state.cache_key.clone(), Arc::clone(&meta));
    }
    let unfiltered_meta = Arc::clone(&meta);
    let (meta, picked) = pick_from_meta(&state.picker_opts, spec, meta, opts.blocked_versions)?;
    finish_cache_hit_pick(
        ctx,
        state,
        spec,
        &unfiltered_meta,
        meta,
        picked,
        source,
        opts,
        mirror_probe,
    )
    .await
}

/// The picks after the release-age upgrade: the plain preference pick, the
/// offline store adjustment over the unfiltered packument, and the
/// [`CacheHitCheck`].
#[expect(
    clippy::too_many_arguments,
    reason = "bundling these independent inputs into a struct moves the fields into a wrapper without removing work"
)]
async fn finish_cache_hit_pick<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    state: &PickState<'_>,
    spec: &RegistryPackageSpec,
    unfiltered_meta: &Arc<Package>,
    meta: Arc<Package>,
    picked: Option<Arc<PackageVersion>>,
    source: PackumentSource,
    opts: &PickPackageOptions<'_>,
    mirror_probe: &mut MirrorProbe,
) -> Result<Option<PickPackageResult>, PickPackageError> {
    let (meta, picked) = if ctx.cache_policy.network.forbids_registry() {
        pick_from_meta_offline(
            ctx.store_view,
            &state.cache_key,
            &state.picker_opts,
            spec,
            unfiltered_meta,
            meta,
            picked,
            opts.blocked_versions,
        )
        .await?
    } else {
        (meta, picked)
    };
    if meta.versions.corrupt_mirror_fragment_found() {
        return Ok(None);
    }
    let headers = if opts.pick_lowest_version
        && matches!(source, PackumentSource::Mirror { .. })
        && !ctx.cache_policy.network.reads_cache_first()
    {
        state.ensure_mirror_headers(mirror_probe).await
    } else {
        None
    };
    let inputs = state.route_inputs(ctx, spec, opts, headers);
    let source = source_under_policy(source, opts, unfiltered_meta);
    let serve = match CacheHitCheck::decide(&inputs, source, picked.is_some()) {
        CacheHitCheck::Serve => true,
        CacheHitCheck::StableRangePick => {
            is_stable_range_pick(&state.picker_opts, spec, &meta, picked.as_ref())
        }
        CacheHitCheck::Revalidate => false,
    };
    Ok(serve.then_some(PickPackageResult { meta, picked_package: picked }))
}

/// `source` without the mirror's write time when the entry lacks a version
/// this pick's exclusion names: another pick may have promoted the entry
/// under a different exclusion.
fn source_under_policy(
    source: PackumentSource,
    opts: &PickPackageOptions<'_>,
    meta: &Package,
) -> PackumentSource {
    match source {
        PackumentSource::Mirror { written_at: Some(_) }
            if !opts.policy.holds_excluded_versions(meta) =>
        {
            PackumentSource::Mirror { written_at: None }
        }
        _ => source,
    }
}

fn is_stable_range_pick(
    picker_opts: &PickerOpts<'_>,
    spec: &RegistryPackageSpec,
    meta: &Package,
    picked: Option<&Arc<PackageVersion>>,
) -> bool {
    let Some(picked) = picked else { return false };
    pick_stable_cached_range_version(
        meta,
        &spec.fetch_spec,
        picker_opts.preferred_version_selectors,
    )
    .is_some_and(|stable| picked.version.to_string() == stable)
}
