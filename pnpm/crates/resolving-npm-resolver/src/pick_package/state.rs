//! The per-pick route state ([`PickState`]) and the layer methods every
//! candidate path of a pick shares.

use super::{
    PackageMetaCache,
    PickPackageContext,
    PickPackageError,
    PickPackageOptions,
    PickPackageResult,
    cache_hit::handle_cache_hit,
    mirror_persistence::metadata_cache_key,
    release_age_upgrade::{
        UpgradeOutcome,
        maybe_upgrade_abbreviated_meta_for_release_age,
    },
    version_pick::{
        MissingTimeHandling,
        PickerOpts,
    },
};
use crate::{
    mirror::{
        ABBREVIATED_META_DIR,
        FULL_FILTERED_META_DIR,
        FULL_META_DIR,
        MirrorProbe,
        PNPR_META_DIR,
        get_pkg_mirror_path,
        scoped_meta_dir,
    },
    pick_package_from_meta::{
        RegistryPackageSpec,
        UndatedVersions,
    },
    registry_url::to_registry_url,
};
use pnpm_network::MetadataCacheScope;
use pnpm_registry::Package;
use std::{
    path::PathBuf,
    sync::Arc,
};

/// The route classification and cache keys every layer of one pick shares.
pub(super) struct PickState<'a> {
    pub(super) picker_opts: PickerOpts<'a>,
    pub(super) scope: MetadataCacheScope,
    pub(super) full_metadata: bool,
    pub(super) use_filtered_full_metadata: bool,
    pub(super) pkg_mirror: Option<PathBuf>,
    /// The unscoped metadata directory this pick's shape selects, before a
    /// `Private` route relocates it.
    pub(super) base_meta_dir: &'static str,
    pub(super) cache_key: String,
    pub(super) cache_use: CacheUse,
}

/// Which caches may answer a pick.
#[derive(Clone, Copy)]
pub(super) struct CacheUse {
    /// `updateChecksums` must reach the conditional registry request, so it
    /// can't be served from the in-memory cache, which may hold a
    /// disk-promoted entry rather than a fresh network fetch (see the
    /// `update_checksums` doc).
    pub(super) memory: bool,
    /// Whether the pick revalidates the mirror: the caller asked for it, or
    /// the mirror is older than the caller's
    /// [`MetadataPickRequest::metadata_max_age`](crate::MetadataPickRequest::metadata_max_age).
    pub(super) revalidate_mirror: bool,
}

impl<'a> PickState<'a> {
    pub(super) fn new<Cache: PackageMetaCache>(
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'a>,
    ) -> Self {
        // Every layer below (the in-memory cache, the offline / version-spec
        // / publishedBy disk fast paths, and the network fetch) answers this
        // pick for the same `(registry, package)` route. The fast paths return
        // straight from cache without ever reaching the auth-selection point,
        // so a server route hook would never see this package and its private
        // footprint would under-report the data the resolve depended on.
        // Record the route up front, classified exactly as the network fetch
        // would classify it, so the footprint is complete regardless of which
        // layer serves the metadata. A no-op for the CLI (no hook installed);
        // idempotent on the hook, so the network path re-recording it is fine.
        let url = to_registry_url(opts.registry, &spec.name);
        ctx.metadata.http.auth_headers.record_route(&url, Some(&spec.name));

        // Classify the metadata cache scope once. Every layer below (the
        // in-memory cache, the disk fast paths, and the network fetch) must
        // agree on the mirror namespace and cache keys this route resolves to,
        // or a private packument could leak into (or read from) the global
        // mirror. `Public` for the CLI, leaving the global mirror unchanged.
        let (scope, cache_key) = Self::route_scope_and_key(ctx, spec, opts);

        let (full_metadata, use_filtered_full_metadata, base_meta_dir) =
            Self::metadata_shape(ctx, spec, opts);

        // A `Private` route relocates the mirror under its descriptor
        // namespace so it can never be read by a caller who doesn't reproduce
        // the same descriptor; a `Public` route keeps the global mirror.
        let pkg_mirror = ctx.metadata.cache_dir.and_then(|dir| {
            let meta_dir = scoped_meta_dir(&scope, base_meta_dir);
            get_pkg_mirror_path(dir, &meta_dir, opts.registry, &spec.name).ok()
        });

        PickState {
            picker_opts: PickerOpts {
                preferred_version_selectors: opts.preferred_version_selectors,
                policy: opts.policy,
                pick_lowest_version: opts.pick_lowest_version,
                include_latest_tag: opts.include_latest_tag,
                current_version: opts.current_version,
                missing_time: MissingTimeHandling::new(ctx, opts.registry),
            },
            cache_key,
            scope,
            full_metadata,
            use_filtered_full_metadata,
            base_meta_dir,
            cache_use: CacheUse {
                memory: !opts.request.update_checksums,
                revalidate_mirror: opts.request.refresh_metadata
                    || opts.request.metadata_max_age.is_some_and(|max_age| {
                        mirror_is_older_than(pkg_mirror.as_deref(), max_age)
                    }),
            },
            pkg_mirror,
        }
    }

    /// The route's metadata cache scope and in-memory cache key, classified
    /// once so every layer of a pick agrees on them. `Public` for the CLI.
    pub(super) fn route_scope_and_key<Cache: PackageMetaCache>(
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
    ) -> (MetadataCacheScope, String) {
        let url = to_registry_url(opts.registry, &spec.name);
        let scope = ctx.metadata.http.auth_headers.metadata_scope(&url, Some(&spec.name));
        let (full_metadata, use_filtered_full_metadata, _) = Self::metadata_shape(ctx, spec, opts);
        let cache_key = metadata_cache_key(
            &scope,
            opts.registry,
            &spec.name,
            full_metadata,
            use_filtered_full_metadata,
        );
        (scope, cache_key)
    }

    /// Whether this pick wants full metadata, whether that full metadata is
    /// filtered, and the mirror directory that selection reads/writes. The
    /// per-registry answer is authoritative when the caller can give one: it
    /// already folds in the reasons that hold for every registry, so a
    /// registry that carries `time` is free to stay on abbreviated metadata
    /// while the others do not.
    fn metadata_shape<Cache: PackageMetaCache>(
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
    ) -> (bool, bool, &'static str) {
        let full_metadata = ctx.needs_full_metadata_for
            .map(|needs_full_metadata| {
                needs_full_metadata(
                    opts.registry,
                    pnpm_resolving_resolver_base::MetadataRequirements {
                        optional: opts.request.optional,
                        check_age: opts.checks_release_age(spec),
                    },
                )
            })
            .unwrap_or(opts.request.optional || ctx.full_metadata);
        Self::mirror_shape(ctx, opts.registry, full_metadata)
    }

    fn mirror_shape(
        ctx: &PickPackageContext<'_, impl PackageMetaCache>,
        registry: &str,
        full_metadata: bool,
    ) -> (bool, bool, &'static str) {
        let use_filtered_full_metadata = full_metadata && ctx.filter_metadata;
        let base_meta_dir = if full_metadata {
            if use_filtered_full_metadata { FULL_FILTERED_META_DIR } else { FULL_META_DIR }
        } else if super::serves_pnpr_format(ctx, registry) {
            PNPR_META_DIR
        } else {
            ABBREVIATED_META_DIR
        };
        (full_metadata, use_filtered_full_metadata, base_meta_dir)
    }

    /// An approval or a stricter timestamp policy can change the mirror
    /// that an offline pick would have populated on the previous install.
    pub(super) fn alternate_age_mirror(
        &self,
        ctx: &PickPackageContext<'_, impl PackageMetaCache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
    ) -> Option<Self> {
        opts.policy.published_by?;
        let needs_full = ctx.needs_full_metadata_for?;
        let requirements = pnpm_resolving_resolver_base::MetadataRequirements {
            optional: opts.request.optional,
            check_age: !opts.checks_release_age(spec),
        };
        let full_metadata = needs_full(opts.registry, requirements);
        if full_metadata == self.full_metadata {
            return None;
        }
        let (_, use_filtered_full_metadata, base_meta_dir) =
            Self::mirror_shape(ctx, opts.registry, full_metadata);
        let dir = scoped_meta_dir(&self.scope, base_meta_dir);
        let pkg_mirror = ctx.metadata.cache_dir.and_then(|root| {
            get_pkg_mirror_path(root, &dir, opts.registry, &spec.name).ok()
        });
        let cache_key = metadata_cache_key(
            &self.scope,
            opts.registry,
            &spec.name,
            full_metadata,
            use_filtered_full_metadata,
        );
        Some(Self {
            picker_opts: self.picker_opts,
            scope: self.scope.clone(),
            full_metadata,
            use_filtered_full_metadata,
            pkg_mirror,
            base_meta_dir,
            cache_key,
            cache_use: self.cache_use,
        })
    }

    pub(super) async fn offline_age_metadata(
        &self,
        ctx: &PickPackageContext<'_, impl PackageMetaCache>,
    ) -> Option<Arc<Package>> {
        if self.cache_use.memory
            && let Some(entry) = ctx.metadata.meta_cache.get(&self.cache_key)
        {
            return Some(entry.meta);
        }
        crate::mirror::load_meta_async(self.pkg_mirror.as_deref()).await.map(Arc::new)
    }

    pub(super) async fn cached_pick<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        mirror_probe: &mut MirrorProbe,
    ) -> Result<Option<PickPackageResult>, PickPackageError> {
        if !self.cache_use.memory {
            return Ok(None);
        }
        let Some(cached) = ctx.metadata.meta_cache.get(&self.cache_key) else {
            return Ok(None);
        };
        let result = handle_cache_hit(ctx, self, spec, opts, cached, mirror_probe).await;
        if !ctx.cache_policy.network.forbids_registry() || matches!(result, Ok(None)) {
            return result;
        }
        self.with_offline_age_fallback(ctx, spec, opts, result).await
    }

    /// Run the release-age upgrade check over a packument, persisting and
    /// caching the upgraded document when one was fetched.
    pub(super) async fn upgraded_meta<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        meta: Arc<Package>,
    ) -> Result<Arc<Package>, PickPackageError> {
        let upgrade = self.upgrade_for_release_age(ctx, spec, opts, meta).await?;
        if !upgrade.upgraded() {
            // A cache hit re-runs the release-age upgrade check, so serving
            // this meta from memory can't bypass the upgrade.
            self.promote_unverified(ctx, opts, &upgrade.meta);
        } else if !opts.request.dry_run {
            // The upgrade fetched a registry-validated document; don't
            // downgrade it to an unverified marking.
            ctx.metadata.fetch_locker.mark_registry_verified(self.cache_key.clone());
            ctx.metadata.meta_cache.set(self.cache_key.clone(), Arc::clone(&upgrade.meta));
        }
        Ok(upgrade.meta)
    }

    /// [`maybe_upgrade_abbreviated_meta_for_release_age`] over `meta`, for
    /// this pick's metadata shape and cache key.
    pub(super) async fn upgrade_for_release_age<Cache: PackageMetaCache>(
        &self,
        ctx: &PickPackageContext<'_, Cache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        meta: Arc<Package>,
    ) -> Result<UpgradeOutcome, PickPackageError> {
        maybe_upgrade_abbreviated_meta_for_release_age(
            ctx,
            spec,
            opts,
            self.full_metadata,
            &self.cache_key,
            meta,
        )
        .await
    }
}

/// Whether the mirror at `path` was written more than `max_age` ago, or is
/// missing.
fn mirror_is_older_than(path: Option<&std::path::Path>, max_age: jiff::SignedDuration) -> bool {
    let Some(mtime) = path.and_then(super::mirror_persistence::get_file_mtime) else {
        return true;
    };
    jiff::Timestamp::now().duration_since(mtime) >= max_age
}

#[cfg(test)]
mod tests;

impl MissingTimeHandling {
    fn new<Cache: PackageMetaCache>(ctx: &PickPackageContext<'_, Cache>, registry: &str) -> Self {
        let ignore = ctx.allows_missing_time(registry);
        Self {
            ignore,
            undated_versions: if ignore {
                UndatedVersions::NeedFullMetadata
            } else {
                UndatedVersions::RequireVersionTime
            },
            warn: ctx.metadata.http.http_client.warning_handler(),
        }
    }
}
