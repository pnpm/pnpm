use super::{
    NPM_REGISTRY_RESOLVED_VIA,
    NpmResolver,
    detect_min_release_age_violation,
    guarded_pick::RegistryPick,
    registry_dependency::ResolvedRegistry,
    resolution_result::resolution_id,
    workspace_pick::{
        prefer_workspace_pick,
        workspace_fallback_for,
    },
};
use crate::{
    OfflineStoreView,
    pick_package::{
        PackageMetaCache,
        PickPackageError,
    },
    pick_package_from_meta::{
        RegistryPackageSpec,
        RegistryPackageSpecType,
        semver_range::semver_satisfies_loose,
    },
};
use node_semver::Version;
use pnpm_lockfile::{
    LockfileResolution,
    PkgName,
    PkgNameVer,
};
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    LockedPackagePolicy,
    ResolveError,
    ResolveOptions,
    ResolveResult,
    TrustPolicy,
    UpdateBehavior,
    WantedDependency,
    WorkspacePackages,
};
use pnpm_store_dir::{
    SharedReadonlyStoreIndex,
    StoreIndex,
    store_index_key,
};
use std::sync::Arc;

/// Answers from the store only for a locked version the walk keeps. A
/// reopened one, exact specs included, reads registry metadata as a fresh
/// resolution does: the `package.json` in the store can disagree with that
/// metadata, and `pnpm dedupe` must write what a fresh install writes.
pub(crate) async fn fast_path_pick(
    store_index: Option<&SharedReadonlyStoreIndex>,
    wanted_dependency: &WantedDependency,
    opts: &ResolveOptions,
    spec: &RegistryPackageSpec,
    workspace_packages_active: Option<&Arc<WorkspacePackages>>,
    key_prefix: Option<&str>,
) -> Result<Option<ResolveResult>, ResolveError> {
    if !opts.refresh.repick_current_version
        && let Some(result) =
            peek_manifest_from_store(store_index, wanted_dependency, opts, spec, key_prefix).await
    {
        return Ok(Some(result));
    }
    prefer_workspace_pick(workspace_packages_active, spec, wanted_dependency, opts)
}

/// Offline, the picker had no metadata to choose from.
fn lacks_offline_metadata(outcome: &Result<RegistryPick, ResolveError>) -> bool {
    outcome
        .as_ref()
        .is_err_and(|error| {
            matches!(error.downcast_ref(), Some(PickPackageError::NoOfflineMeta { .. }))
        })
}

impl<Cache: PackageMetaCache + 'static> NpmResolver<Cache> {
    /// What a registry lookup that picked nothing resolves to. Without
    /// offline metadata there is nothing to deduplicate against, so a repick
    /// keeps the locked version when the store holds its manifest, and a
    /// kept version resolves as [`locked_pick`] allows. Otherwise a
    /// workspace package may stand in, or the outcome's error surfaces.
    pub(super) async fn unpicked_fallback(
        &self,
        outcome: Result<RegistryPick, ResolveError>,
        wanted_dependency: &WantedDependency,
        registry: ResolvedRegistry<'_>,
        workspace_packages_active: Option<&Arc<WorkspacePackages>>,
        spec: &RegistryPackageSpec,
        opts: &ResolveOptions,
    ) -> Result<Option<ResolveResult>, ResolveError> {
        if lacks_offline_metadata(&outcome) {
            if opts.refresh.repick_current_version
                && let Some(result) = peek_manifest_from_store(
                    self.store_index(),
                    wanted_dependency,
                    opts,
                    spec,
                    registry.key_prefix,
                )
                .await
            {
                return Ok(Some(result));
            }
            if let Some(result) = locked_pick(wanted_dependency, opts, spec, registry.key_prefix) {
                return Ok(Some(result));
            }
        }
        workspace_fallback_for(
            outcome,
            wanted_dependency,
            registry.url,
            workspace_packages_active,
            spec,
            opts,
        )
    }

    pub(super) fn store_index(&self) -> Option<&SharedReadonlyStoreIndex> {
        self.store_view.as_ref().map(OfflineStoreView::index)
    }
}

/// `key_prefix` is the prefix the resolved id carries, as for a registry
/// pick: the locked id is not copied, so a package the lockfile keys
/// otherwise is re-keyed even when its manifest comes from the store.
pub(crate) async fn peek_manifest_from_store(
    store_index: Option<&SharedReadonlyStoreIndex>,
    wanted_dependency: &WantedDependency,
    opts: &ResolveOptions,
    spec: &RegistryPackageSpec,
    key_prefix: Option<&str>,
) -> Option<ResolveResult> {
    let store_index = store_index?;
    let current_pkg = reusable_locked_pkg(opts, spec)?;
    let manifest = fetch_cached_manifest(store_index, current_pkg).await?;
    if has_unrecorded_peers(&manifest, current_pkg) {
        return None;
    }
    locked_version_result(wanted_dependency, opts, spec, (current_pkg, key_prefix), manifest)
}

/// The locked package with the manifest the lockfile records for it, whose
/// dependencies are the ones its snapshot pins. It stands in for a package
/// whose own manifest cannot be read, such as an optional dependency the
/// store lacks because this platform skips it. A reopened version has
/// dependencies to pick again, which that manifest pins.
fn locked_pick(
    wanted_dependency: &WantedDependency,
    opts: &ResolveOptions,
    spec: &RegistryPackageSpec,
    key_prefix: Option<&str>,
) -> Option<ResolveResult> {
    if !opts.locked_manifest_stands_in || opts.refresh.repick_current_version {
        return None;
    }
    let current_pkg = reusable_locked_pkg(opts, spec)?;
    let manifest = current_pkg.manifest.as_deref()?.clone();
    locked_version_result(wanted_dependency, opts, spec, (current_pkg, key_prefix), manifest)
}

fn has_unrecorded_peers(manifest: &serde_json::Value, current_pkg: &CurrentPkg) -> bool {
    let Some(locked) = current_pkg.manifest.as_ref() else { return false };
    // Older lockfiles can omit peers supplied by an own dependency. The registry
    // distinguishes that case from a tarball whose peer declarations disagree.
    ["peerDependencies", "peerDependenciesMeta"]
        .into_iter()
        .filter_map(|field| manifest.get(field)?.as_object())
        .flat_map(|peers| peers.keys())
        .any(|name| {
            locked
                .get("peerDependencies")
                .and_then(|peers| peers.get(name))
                .is_none()
                && (manifest
                    .get("peerDependencies")
                    .and_then(|peers| peers.get(name))
                    .is_some()
                    || locked
                        .get("peerDependenciesMeta")
                        .and_then(|peers| peers.get(name))
                        .is_none())
        })
}

fn trusts_kept_package(opts: &ResolveOptions) -> bool {
    opts.locked_package_policy == LockedPackagePolicy::Trust && !opts.refresh.repick_current_version
}

fn reusable_locked_pkg<'a>(
    opts: &'a ResolveOptions,
    spec: &RegistryPackageSpec,
) -> Option<&'a CurrentPkg> {
    if opts.requires_original_manifest {
        return None;
    }
    let current_pkg = opts.refresh.current_pkg.as_ref()?;
    if opts.refresh.update != UpdateBehavior::Off {
        return None;
    }
    if opts.refresh.update_checksums {
        return None;
    }
    if spec.revision.is_some() {
        return None;
    }
    if requires_registry_policy_evidence(opts, current_pkg) {
        return None;
    }
    if let LockfileResolution::Tarball(tarball) = &current_pkg.resolution
        && tarball.is_git_hosted()
    {
        return None;
    }
    current_pkg.resolution.checkable_integrity()?;
    Some(current_pkg)
}

fn requires_registry_policy_evidence(opts: &ResolveOptions, current_pkg: &CurrentPkg) -> bool {
    if opts.policy.package_version_guard.is_some() {
        return true;
    }
    !trusts_kept_package(opts)
        && ((opts.policy.published_by.is_some() && current_pkg.published_at.is_none())
            || opts.policy.trust_policy == Some(TrustPolicy::NoDowngrade))
}

async fn fetch_cached_manifest(
    store_index: &SharedReadonlyStoreIndex,
    current_pkg: &CurrentPkg,
) -> Option<serde_json::Value> {
    let integrity = current_pkg.resolution.checkable_integrity()?.integrity();
    let key = store_index_key(&integrity.to_string(), current_pkg.id.as_str());
    let index = Arc::clone(store_index);
    let entry =
        tokio::task::spawn_blocking(move || StoreIndex::get_shared(&index, &key).ok().flatten())
            .await
            .ok()
            .flatten()?;
    entry.manifest
}

fn locked_version_result(
    wanted_dependency: &WantedDependency,
    opts: &ResolveOptions,
    spec: &RegistryPackageSpec,
    (current_pkg, key_prefix): (&CurrentPkg, Option<&str>),
    mut manifest: serde_json::Value,
) -> Option<ResolveResult> {
    let (Some(name), Some(version)) = (
        manifest.get("name").and_then(serde_json::Value::as_str),
        manifest.get("version").and_then(serde_json::Value::as_str),
    ) else {
        return None;
    };
    if name != spec.name || !matches_current_pkg(current_pkg, name, version) {
        return None;
    }
    if !version_satisfies_spec(version, spec) {
        return None;
    }
    let (Ok(pkg_name), Ok(semver_ver)) = (PkgName::parse(name), Version::parse(version)) else {
        return None;
    };
    let policy_violation = detect_min_release_age_violation(
        &pkg_name,
        version,
        current_pkg.published_at.as_deref(),
        &current_pkg.resolution,
        opts.policy.published_by.filter(|_| !trusts_kept_package(opts)),
        opts.policy.published_by_exclude.as_ref(),
    );
    let name_ver = PkgNameVer::new(pkg_name, semver_ver);
    preserve_locked_peer_metadata(&mut manifest, current_pkg);
    Some(ResolveResult {
        id: resolution_id(key_prefix, &name_ver),
        policy_violation,
        resolution: current_pkg.resolution.clone(),
        resolved_via: NPM_REGISTRY_RESOLVED_VIA.to_string(),
        normalized_bare_specifier: spec.normalized_bare_specifier.clone(),
        alias: wanted_dependency.alias.clone(),
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            name_ver: Some(name_ver),
            latest: None,
            published_at: current_pkg.published_at.clone(),
            manifest: Some(Arc::new(manifest)),
            non_deprecated_alternative: None,
        },
    })
}

fn preserve_locked_peer_metadata(manifest: &mut serde_json::Value, current_pkg: &CurrentPkg) {
    let (Some(manifest), Some(locked)) = (manifest.as_object_mut(), current_pkg.manifest.as_ref())
    else {
        return;
    };
    // Registry peer declarations recorded in the lockfile can differ from the tarball's.
    for field in ["peerDependencies", "peerDependenciesMeta"] {
        if let Some(value) = locked.get(field) {
            manifest.insert(field.to_string(), value.clone());
        } else {
            manifest.remove(field);
        }
    }
}

fn matches_current_pkg(current_pkg: &CurrentPkg, name: &str, version: &str) -> bool {
    format!("{name}@{version}") == current_pkg.id.as_str()
        || (current_pkg.name.as_deref() == Some(name)
            && current_pkg.version.as_deref() == Some(version))
}

fn version_satisfies_spec(version: &str, spec: &RegistryPackageSpec) -> bool {
    match spec.spec_type {
        RegistryPackageSpecType::Range => {
            spec.fetch_spec == "*" || semver_satisfies_loose(version, &spec.fetch_spec)
        }
        RegistryPackageSpecType::Version => version == spec.fetch_spec,
        RegistryPackageSpecType::Tag => true,
    }
}
