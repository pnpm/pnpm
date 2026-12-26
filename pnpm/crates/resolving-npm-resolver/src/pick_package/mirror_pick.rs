use super::{
    PackageMetaCache,
    PickPackageContext,
    PickPackageError,
    PickPackageOptions,
    PickPackageResult,
    mirror_persistence::get_file_mtime,
    route::{
        MirrorFastPathPlan,
        RouteInputs,
        RouteRequest,
        headers_allow_unvalidated_mirror,
        unvalidated_mirror_is_fresh,
    },
    state::PickState,
    version_pick::{
        pick_from_meta,
        pick_from_meta_fast,
        pick_from_meta_offline,
    },
};
use crate::{
    errors::legacy_mirror_hint,
    metadata_cache_policy::mirror_may_answer,
    mirror::{
        MetaHeaders,
        MirrorProbe,
        find_legacy_pkg_mirror,
        load_meta_with_probe_async,
        probe_meta_headers_async,
    },
    pick_package_from_meta::{
        RegistryPackageSpec,
        cached_meta_misses_preferred_version,
        dominant_lockfile_version,
        pick_stable_cached_range_version,
    },
};
use jiff::Timestamp;
use pnpm_network::MetadataCacheScope;
use pnpm_registry::Package;
use std::sync::Arc;

impl PickState<'_> {
    /// The picks a read-only mirror can answer without taking the fetch
    /// permit.
    pub(super) async fn mirror_fast_paths<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        disk_meta: &mut Option<Arc<Package>>,
        mirror_probe: &mut MirrorProbe,
    ) -> Option<PickPackageResult> {
        if self.pkg_mirror.is_none() {
            *mirror_probe = MirrorProbe::Missing;
            return None;
        }
        let plan = MirrorFastPathPlan::decide(&self.route_inputs(ctx, spec, opts, None))?;
        if plan.exact_version
            && let Some(result) =
                self.version_spec_pick(ctx, spec, opts, disk_meta, mirror_probe).await
        {
            return Some(result);
        }
        if plan.dominant_lockfile_version
            && let Some(result) =
                self.dominant_version_pick(ctx, spec, opts, disk_meta, mirror_probe).await
        {
            return Some(result);
        }
        if plan.may_check_unvalidated_mirror
            && self.unvalidated_mirror_allowed(ctx, mirror_probe).await
            && let Some(result) =
                self.fresh_unvalidated_mirror_pick(ctx, spec, opts, disk_meta, mirror_probe).await
        {
            return Some(result);
        }
        self.published_by_pick(ctx, spec, opts, plan.written_after?, disk_meta, mirror_probe).await
    }

    async fn unvalidated_mirror_allowed<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        mirror_probe: &mut MirrorProbe,
    ) -> bool {
        let headers = self.ensure_mirror_headers(mirror_probe).await;
        headers_allow_unvalidated_mirror(ctx.cache_policy.network, headers)
    }

    pub(super) async fn ensure_mirror_headers<'probe>(
        &self,
        mirror_probe: &'probe mut MirrorProbe,
    ) -> Option<&'probe MetaHeaders> {
        if matches!(mirror_probe, MirrorProbe::Unprobed) {
            *mirror_probe = probe_meta_headers_async(self.pkg_mirror.as_deref()).await;
        }
        mirror_probe.headers()
    }

    fn mirror_mtime(&self, mirror_probe: &MirrorProbe) -> Option<Timestamp> {
        match mirror_probe {
            MirrorProbe::Missing => None,
            MirrorProbe::Present { mtime: Some(mtime), .. } => Some(*mtime),
            MirrorProbe::Unprobed | MirrorProbe::Present { mtime: None, .. } => {
                self.pkg_mirror.as_deref().and_then(get_file_mtime)
            }
        }
    }

    pub(super) fn route_inputs<'inputs, Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &'inputs RegistryPackageSpec,
        opts: &'inputs PickPackageOptions<'inputs>,
        mirror: Option<&'inputs MetaHeaders>,
    ) -> RouteInputs<'inputs> {
        RouteInputs {
            network: ctx.cache_policy.network,
            request: RouteRequest {
                spec_type: spec.spec_type,
                include_latest_tag: opts.include_latest_tag,
                update_checksums: opts.request.update_checksums,
                refresh_metadata: self.cache_use.revalidate_mirror,
                pick_lowest_version: opts.pick_lowest_version,
                has_blocked_versions: opts.blocked_versions.is_some(),
            },
            policy: &opts.policy,
            pkg_name: &spec.name,
            public_scope: matches!(self.scope, MetadataCacheScope::Public),
            mirror,
        }
    }

    /// [`MirrorFastPathPlan::exact_version`]: the disk cache already has the
    /// exact pinned version.
    ///
    /// The fast picker can throw `MissingTime` when publishedBy is active
    /// and the cache is abbreviated, that is swallowed and falls through to
    /// a network fetch, which would upgrade abbreviated→full. Pacquet's
    /// fetcher is always full so this shouldn't fire today, but the
    /// swallow-and-fall-through keeps the behavior intact.
    pub(super) async fn version_spec_pick<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        disk_meta: &mut Option<Arc<Package>>,
        mirror_probe: &mut MirrorProbe,
    ) -> Option<PickPackageResult> {
        let meta = self.mirror_meta(disk_meta, mirror_probe).await?;
        if !meta.versions.contains_key(&spec.fetch_spec) {
            return None;
        }
        let Ok((picked_meta, Some(picked))) =
            pick_from_meta_fast(&self.picker_opts, spec, Arc::clone(&meta), opts.blocked_versions)
        else {
            return None;
        };
        if picked_meta.versions.corrupt_mirror_fragment_found() {
            return None;
        }
        self.promote_unverified(ctx, opts, &meta);
        Some(PickPackageResult { meta: picked_meta, picked_package: Some(picked) })
    }

    /// [`mirror_may_answer`] over this pick's mirror.
    pub(super) async fn mirror_may_answer<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        mirror_probe: &mut MirrorProbe,
    ) -> bool {
        if ctx.cache_policy.network.reads_cache_first() {
            return true;
        }
        let headers = self.ensure_mirror_headers(mirror_probe).await;
        mirror_may_answer(ctx.cache_policy.network, headers)
    }

    /// The mirror, loaded once and reused by every fast path.
    pub(super) async fn mirror_meta(
        &self,
        disk_meta: &mut Option<Arc<Package>>,
        mirror_probe: &mut MirrorProbe,
    ) -> Option<Arc<Package>> {
        if let Some(meta) = disk_meta.as_ref() {
            return Some(Arc::clone(meta));
        }
        if mirror_probe.is_missing() {
            return None;
        }
        let (loaded, probe) = load_meta_with_probe_async(self.pkg_mirror.as_deref()).await;
        *mirror_probe = probe;
        *disk_meta = loaded.map(Arc::new);
        disk_meta.clone()
    }

    /// [`MirrorFastPathPlan::dominant_lockfile_version`], as long as the
    /// mirror's own pick agrees.
    pub(super) async fn dominant_version_pick<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        disk_meta: &mut Option<Arc<Package>>,
        mirror_probe: &mut MirrorProbe,
    ) -> Option<PickPackageResult> {
        dominant_lockfile_version(&spec.fetch_spec, opts.preferred_version_selectors)?;
        let meta = self.mirror_meta(disk_meta, mirror_probe).await?;
        let stable_version = pick_stable_cached_range_version(
            &meta,
            &spec.fetch_spec,
            opts.preferred_version_selectors,
        )?;
        let Ok((picked_meta, Some(picked))) =
            pick_from_meta_fast(&self.picker_opts, spec, Arc::clone(&meta), None)
        else {
            return None;
        };
        if picked_meta.versions.corrupt_mirror_fragment_found() {
            return None;
        }
        if picked.version.to_string() != stable_version {
            return None;
        }
        self.promote_unverified(ctx, opts, &meta);
        Some(PickPackageResult { meta: picked_meta, picked_package: Some(picked) })
    }

    /// [`MirrorFastPathPlan::may_check_unvalidated_mirror`]: a mirror that already
    /// satisfies the range skips the full download.
    pub(super) async fn fresh_unvalidated_mirror_pick<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        disk_meta: &mut Option<Arc<Package>>,
        mirror_probe: &mut MirrorProbe,
    ) -> Option<PickPackageResult> {
        let mtime = self.mirror_mtime(mirror_probe)?;
        if !unvalidated_mirror_is_fresh(mtime, Timestamp::now()) {
            return None;
        }
        let meta = self.mirror_meta(disk_meta, mirror_probe).await?;
        if cached_meta_misses_preferred_version(
            &meta,
            &spec.fetch_spec,
            opts.preferred_version_selectors,
        ) {
            return None;
        }
        let Ok((picked_meta, Some(picked))) =
            pick_from_meta_fast(&self.picker_opts, spec, Arc::clone(&meta), opts.blocked_versions)
        else {
            return None;
        };
        if picked_meta.versions.corrupt_mirror_fragment_found() {
            return None;
        }
        self.promote_unverified(ctx, opts, &meta);
        Some(PickPackageResult { meta: picked_meta, picked_package: Some(picked) })
    }

    /// [`RouteInputs::written_after`]: a mirror written at or after
    /// `cutoff` cannot be missing a mature version.
    ///
    /// Fully excluded packages (`minimumReleaseAgeExclude: ['pkg']`) treat
    /// minimumReleaseAge as disabled, so the route never offers this
    /// shortcut for them: it must not bypass revalidation against
    /// potentially stale on-disk metadata.
    pub(super) async fn published_by_pick<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        cutoff: Timestamp,
        disk_meta: &mut Option<Arc<Package>>,
        mirror_probe: &mut MirrorProbe,
    ) -> Option<PickPackageResult> {
        if matches!(mirror_probe, MirrorProbe::Unprobed) {
            self.ensure_mirror_headers(mirror_probe).await;
        }
        let mtime = self.mirror_mtime(mirror_probe)?;
        if mtime < cutoff {
            return None;
        }
        let meta = self.mirror_meta(disk_meta, mirror_probe).await?;
        let Ok((picked_meta, Some(picked))) =
            pick_from_meta_fast(&self.picker_opts, spec, Arc::clone(&meta), opts.blocked_versions)
        else {
            return None;
        };
        if picked_meta.versions.corrupt_mirror_fragment_found() {
            return None;
        }
        self.promote_mirror(ctx, opts, &meta, Some(mtime));
        Some(PickPackageResult { meta: picked_meta, picked_package: Some(picked) })
    }

    /// Promote a disk-loaded packument into the install-scoped in-memory
    /// cache so later resolves for the same `(registry, name)` skip the
    /// `spawn_blocking` + multi-MB `serde_json::from_str` this pick paid.
    ///
    /// The cache is rebuilt per install, so populating it here can't outlive
    /// the freshness window the disk read already accepted, the next install
    /// starts a fresh cache and re-evaluates the disk shortcut.
    pub(super) fn promote_unverified<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        opts: &PickPackageOptions<'_>,
        meta: &Arc<Package>,
    ) {
        self.promote_mirror(ctx, opts, meta, None);
    }

    /// [`Self::promote_unverified`] for a pick that read the mirror's mtime
    /// (see [`PackageMetaCache::set_unverified`]).
    fn promote_mirror<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        opts: &PickPackageOptions<'_>,
        meta: &Arc<Package>,
        written_at: Option<Timestamp>,
    ) {
        if !opts.request.dry_run {
            ctx.metadata.meta_cache.set_unverified(
                self.cache_key.clone(),
                Arc::clone(meta),
                written_at,
            );
        }
    }

    /// The offline / pickLowestVersion / preferOffline disk read (step 2).
    /// `Ok(None)` falls through to the network fetch.
    pub(super) async fn offline_disk_pick<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        disk_meta: &mut Option<Arc<Package>>,
        mirror_probe: &mut MirrorProbe,
    ) -> Result<Option<PickPackageResult>, PickPackageError> {
        if ctx.cache_policy.network.forbids_registry() {
            return self
                .forbids_registry_disk_pick(ctx, spec, opts, disk_meta, mirror_probe)
                .await
                .map(Some);
        }

        let Some(meta) = self.mirror_meta(disk_meta, mirror_probe).await else {
            return Ok(None);
        };
        if !ctx.cache_policy.network.reads_cache_first()
            && !mirror_may_answer(ctx.cache_policy.network, mirror_probe.headers())
        {
            *disk_meta = Some(meta);
            return Ok(None);
        }
        disk_meta.take();
        let meta = self.upgraded_meta(ctx, spec, opts, meta).await?;
        let (picked_meta, picked) =
            pick_from_meta(&self.picker_opts, spec, Arc::clone(&meta), opts.blocked_versions)?;
        let corrupt_mirror = picked_meta.versions.corrupt_mirror_fragment_found();
        if picked.is_some() && !corrupt_mirror {
            return Ok(Some(PickPackageResult { meta: picked_meta, picked_package: picked }));
        }
        if !corrupt_mirror {
            *disk_meta = Some(meta);
        }
        Ok(None)
    }

    async fn forbids_registry_disk_pick<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        disk_meta: &mut Option<Arc<Package>>,
        mirror_probe: &mut MirrorProbe,
    ) -> Result<PickPackageResult, PickPackageError> {
        let mut meta = self.mirror_meta(disk_meta, mirror_probe).await;
        if meta.is_none() && mirror_probe.is_missing() {
            // Another process may have created the mirror between a
            // pre-permit probe and failing offline.
            *mirror_probe = MirrorProbe::Unprobed;
            meta = self.mirror_meta(disk_meta, mirror_probe).await;
        }
        let primary = match meta {
            Some(meta) => self.offline_pick(ctx, spec, opts, meta).await.map(Some),
            None => Ok(None),
        };
        match self.with_offline_age_fallback(ctx, spec, opts, primary).await? {
            Some(result) => Ok(result),
            None => Err(self.no_offline_meta_error(ctx, spec, opts).await),
        }
    }

    pub(super) async fn with_offline_age_fallback(
        &self,
        ctx: &PickPackageContext<'_, impl PackageMetaCache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        primary: Result<Option<PickPackageResult>, PickPackageError>,
    ) -> Result<Option<PickPackageResult>, PickPackageError> {
        match &primary {
            Ok(Some(result)) if result.picked_package.is_some() => return primary,
            Ok(_)
            | Err(
                PickPackageError::NoOfflineMeta { .. }
                | PickPackageError::Pick(crate::PickPackageFromMetaError::MissingTime { .. }),
            ) => {}
            Err(_) => return primary,
        }
        let Some(other) = self.alternate_age_mirror(ctx, spec, opts) else {
            return primary;
        };
        let Some(meta) = other.offline_age_metadata(ctx).await else {
            return primary;
        };
        match other.offline_pick(ctx, spec, opts, meta).await {
            Ok(result) if result.picked_package.is_none() && !matches!(primary, Ok(None)) => {
                primary
            }
            Err(PickPackageError::NoOfflineMeta { .. }) => primary,
            result => result.map(Some),
        }
    }

    async fn no_offline_meta_error(
        &self,
        ctx: &PickPackageContext<'_, impl PackageMetaCache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
    ) -> PickPackageError {
        let legacy_mirror = match ctx.metadata.cache_dir {
            Some(dir) => {
                find_legacy_pkg_mirror(dir, self.base_meta_dir, opts.registry, &spec.name).await
            }
            None => None,
        };
        let hint = legacy_mirror.map(|path| legacy_mirror_hint(&path));
        PickPackageError::NoOfflineMeta {
            spec_name: spec.name.clone(),
            spec_fetch_spec: spec.fetch_spec.clone(),
            pkg_mirror: self.pkg_mirror.clone().unwrap_or_default(),
            hint,
        }
    }

    /// The offline disk read with its store-aware adjustment.
    async fn offline_pick<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        meta: Arc<Package>,
    ) -> Result<PickPackageResult, PickPackageError> {
        let unfiltered_meta = Arc::clone(&meta);
        let (meta, picked) = pick_from_meta(&self.picker_opts, spec, meta, opts.blocked_versions)?;
        let (meta, picked) = pick_from_meta_offline(
            ctx.store_view,
            &self.cache_key,
            &self.picker_opts,
            spec,
            &unfiltered_meta,
            meta,
            picked,
            opts.blocked_versions,
        )
        .await?;
        if meta.versions.corrupt_mirror_fragment_found() {
            return Err(PickPackageError::NoOfflineMeta {
                spec_name: spec.name.clone(),
                spec_fetch_spec: spec.fetch_spec.clone(),
                pkg_mirror: self.pkg_mirror.clone().unwrap_or_default(),
                hint: None,
            });
        }
        // `maybe_upgrade_abbreviated_meta_for_release_age` short-circuits
        // when offline, so a later cache hit returns this same meta
        // without any network access.
        self.promote_unverified(ctx, opts, &unfiltered_meta);
        Ok(PickPackageResult { meta, picked_package: picked })
    }
}
