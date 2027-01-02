//! pnpm's built-in read-package hook chain: `packageExtensions` (the
//! compatibility DB plus the user's), `addMissingPeerTypes`, legacy deploy's workspace
//! injection, `pnpm.overrides`, and `ignoredOptionalDependencies`.
//!
//! Owns the *transform* half of the resolve inputs. The seeds, options,
//! and reuse decisions the same resolve consumes live in
//! [`super::resolve`].

use super::{
    InstallWithFreshLockfileError,
    lockfile_build::{
        compose_manifest_hooks,
        parse_config_overrides,
        resolved_overrides_map,
    },
};
use crate::{
    InvalidPackageExtensionSelector,
    VersionsOverrider,
    apply_deploy_manifest_hook,
    install::apply_deploy_manifest_hook_to_arc,
};
use indexmap::IndexMap;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use pnpm_matcher::{
    Matcher,
    create_matcher,
};
use pnpm_package_extensions::DependencyManifestExtensions;
use pnpm_package_manifest::{
    PackageManifest,
    has_injected_markers,
    remove_injected_markers,
};
use pnpm_resolving_deps_resolver::{
    DependencyOverrider,
    ManifestHook,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::Arc,
};

/// pnpm's built-in read-package hook chain for the manifests fresh
/// resolution consumes, plus the pieces later phases read off it.
///
/// The order matches `createReadPackageHook`: packageExtensions first
/// (followed by `addMissingPeerTypes`, so it also covers peers an extension
/// adds), then the pnpmfile and deploy hook, then overrides, then the
/// `ignoredOptionalDependencies` removal. The hooks stay separate because
/// the resolver interleaves the pnpmfile's `readPackage` between them:
/// packageExtensions → readPackage → deploy → overrides → ignored optionals.
/// This prevents a hook that replaces the manifest from erasing the deploy
/// injection, the overrides, or the removal.
pub(super) struct ManifestTransforms {
    pub parsed_overrides: Option<Vec<pnpm_config_parse_overrides::VersionOverride>>,
    /// `parsed_overrides` in the form the resolver attributes missing
    /// versions with.
    pub override_entries: Option<Arc<[pnpm_resolving_deps_resolver::OverrideEntry]>>,
    pub resolved_overrides: Option<IndexMap<String, String>>,
    pub package_extensions_checksum: Option<String>,
    pub versions_overrider: Option<Arc<VersionsOverrider>>,
    pub hooks: ManifestHooks,
    /// Importer manifests with every transform already applied. Empty
    /// when nothing transforms them, in which case the caller keeps
    /// resolving against the originals.
    pub effective_importer_manifests: BTreeMap<String, PackageManifest>,
}

pub(super) fn build_manifest_transforms(
    config: &Config,
    catalogs: &Catalogs,
    lockfile_dir: &Path,
    importer_manifests: &BTreeMap<String, &PackageManifest>,
    deploy_manifest_hook: bool,
    overrides_root_dir: Option<&Path>,
) -> Result<ManifestTransforms, InstallWithFreshLockfileError> {
    let parsed_overrides = parse_config_overrides(config, catalogs)?;
    let versions_overrider = parsed_overrides
        .as_ref()
        .map(|parsed| {
            Arc::new(
                VersionsOverrider::new(
                    parsed,
                    overrides_root_dir.unwrap_or_else(|| {
                        config.root_project_manifest_dir(lockfile_dir)
                    }),
                )
                .with_catalogs(catalogs),
            )
        });
    let transforms =
        ImporterTransforms::new(config, versions_overrider.clone(), deploy_manifest_hook)
            .map_err(InstallWithFreshLockfileError::InvalidPackageExtensionSelector)?;
    let effective_importer_manifests = transforms.apply_to_all(importer_manifests);
    Ok(ManifestTransforms {
        resolved_overrides: parsed_overrides.as_deref().map(resolved_overrides_map),
        override_entries: parsed_overrides.as_deref().map(override_entries),
        package_extensions_checksum: super::compute_package_extensions_checksum(config),
        parsed_overrides,
        versions_overrider,
        hooks: transforms.into_hooks(),
        effective_importer_manifests,
    })
}

/// `manifest` as a fresh resolution in `lockfile_dir` reads it, before any
/// pnpmfile hook.
pub(crate) fn effective_importer_manifest(
    config: &Config,
    catalogs: &Catalogs,
    lockfile_dir: &Path,
    manifest: &PackageManifest,
) -> Result<PackageManifest, InstallWithFreshLockfileError> {
    let importers = BTreeMap::from([(String::new(), manifest)]);
    let deploy_manifest_hook = false;
    let overrides_root_dir = None;
    let transforms = build_manifest_transforms(
        config,
        catalogs,
        lockfile_dir,
        &importers,
        deploy_manifest_hook,
        overrides_root_dir,
    )?;
    Ok(transforms.effective_importer_manifests
        .into_values()
        .next()
        .unwrap_or_else(|| manifest.clone()))
}

/// The manifests a `--no-save` run writes the lockfile's importer specifiers
/// from, rewritten through `pnpm.overrides` the way the resolve's own
/// manifests are. The frozen-lockfile gate applies the same overrides to
/// what is on disk before comparing, so specifiers left as declared would
/// fail the very lockfile that wrote them.
pub(super) fn apply_overrides_to_specifier_manifests(
    manifests: Option<BTreeMap<String, PackageManifest>>,
    overrider: Option<&VersionsOverrider>,
) -> Option<BTreeMap<String, PackageManifest>> {
    let mut manifests = manifests?;
    if let Some(overrider) = overrider.filter(|overrider| !overrider.is_empty()) {
        for manifest in manifests.values_mut() {
            let manifest_dir = manifest
                .path()
                .parent()
                .map(Path::to_path_buf);
            overrider.apply(manifest, manifest_dir.as_deref());
        }
    }
    Some(manifests)
}

/// The hooks [`build_manifest_transforms`] gives the resolver, for a lockfile
/// check that reads a manifest the way the resolver does.
pub(crate) fn resolver_manifest_hooks(
    config: &Config,
    versions_overrider: Option<Arc<VersionsOverrider>>,
) -> Result<ManifestHooks, InvalidPackageExtensionSelector> {
    Ok(ImporterTransforms::new(config, versions_overrider, false)?.into_hooks())
}

/// What a fresh resolution in `lockfile_dir` applies to the manifest of each
/// dependency, for a command that predicts what the resolution picks.
pub fn dependency_manifest_hooks(
    config: &Config,
    catalogs: &Catalogs,
    lockfile_dir: &Path,
    pnpmfile_hook: Option<Arc<dyn pnpm_hooks::PnpmfileHooks>>,
) -> Result<pnpm_resolving_deps_resolver::ManifestTransformHooks, InstallWithFreshLockfileError> {
    let overrider = parse_config_overrides(config, catalogs)?
        .map(|parsed| {
            VersionsOverrider::new(&parsed, config.root_project_manifest_dir(lockfile_dir))
                .with_catalogs(catalogs)
        })
        .map(Arc::new);
    Ok(resolver_manifest_hooks(config, overrider)
        .map_err(InstallWithFreshLockfileError::InvalidPackageExtensionSelector)?
        .with_pnpmfile(pnpmfile_hook))
}

/// Everything that rewrites an importer's manifest before the resolve reads
/// it. An empty overrider is dropped at construction: it would rewrite
/// nothing and install hooks that rewrite nothing.
struct ImporterTransforms {
    dependency_extensions: Arc<DependencyManifestExtensions>,
    versions_overrider: Option<Arc<VersionsOverrider>>,
    ignore_injected_markers: bool,
    deploy_manifest_hook: bool,
    ignored_optional_matcher: Matcher,
}

/// The read-package hooks the resolver runs on every manifest, and the
/// bare-specifier override for dependencies a manifest does not declare.
pub(crate) struct ManifestHooks {
    pub manifest_hook: Option<ManifestHook>,
    pub overrides_hook: Option<ManifestHook>,
    pub override_bare_specifier: Option<Arc<DependencyOverrider>>,
}

impl ManifestHooks {
    /// The resolver's hooks, with `pnpmfile_hook` run between these two.
    pub(crate) fn with_pnpmfile(
        &self,
        pnpmfile_hook: Option<Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    ) -> pnpm_resolving_deps_resolver::ManifestTransformHooks {
        pnpm_resolving_deps_resolver::ManifestTransformHooks {
            manifest_hook: self.manifest_hook.clone(),
            overrides_hook: self.overrides_hook.clone(),
            pnpmfile_hook,
            optional_platform_filter: None,
        }
    }
}

impl ImporterTransforms {
    fn new(
        config: &Config,
        versions_overrider: Option<Arc<VersionsOverrider>>,
        deploy_manifest_hook: bool,
    ) -> Result<Self, InvalidPackageExtensionSelector> {
        Ok(Self {
            dependency_extensions: Arc::new(DependencyManifestExtensions::from_config(config)?),
            versions_overrider: versions_overrider.filter(|overrider| !overrider.is_empty()),
            ignore_injected_markers: config.ignore_injected_markers,
            deploy_manifest_hook,
            ignored_optional_matcher: create_matcher(
                config.ignored_optional_dependencies.as_deref().unwrap_or_default(),
            ),
        })
    }

    fn is_active(&self) -> bool {
        self.dependency_extensions.configured().is_some()
            || self.versions_overrider.is_some()
            || self.ignore_injected_markers
            || self.deploy_manifest_hook
            || !self.ignored_optional_matcher.is_empty()
    }

    /// Every importer's manifest with the transforms applied.
    fn apply_to_all(
        &self,
        importer_manifests: &BTreeMap<String, &PackageManifest>,
    ) -> BTreeMap<String, PackageManifest> {
        if !self.is_active() {
            return BTreeMap::new();
        }
        // Every importer's transform is independent (a clone of its own
        // manifest plus in-place rewrites) so a workspace-scale set fans
        // out across rayon. The rebuilt `BTreeMap` restores the ordering
        // regardless of completion order.
        use rayon::prelude::*;
        importer_manifests
            .par_iter()
            .map(|(id, manifest)| (id.clone(), transform_importer_manifest(manifest, self)))
            .collect()
    }

    fn manifest_hook(&self) -> Option<ManifestHook> {
        (!self.dependency_extensions.is_empty()).then(|| {
            let extensions = Arc::clone(&self.dependency_extensions);
            Arc::new(move |manifest| extensions.apply(manifest)) as ManifestHook
        })
    }

    fn override_bare_specifier(&self) -> Option<Arc<DependencyOverrider>> {
        self.versions_overrider
            .as_ref()
            .map(|overrider| {
                let overrider = Arc::clone(overrider);
                Arc::new(move |name: &str, range: &str, pkg_dir: &Path| {
                    overrider.override_for_undeclared_dependency(name, range, pkg_dir)
                }) as Arc<DependencyOverrider>
            })
    }

    /// The removal of `injected` markers, the deploy hook, the overrides and
    /// the `ignoredOptionalDependencies` removal, in that order.
    fn into_overrides_hook(self) -> Option<ManifestHook> {
        let overrides_hook: Option<ManifestHook> = self.versions_overrider.map(|overrider| {
            Arc::new(move |manifest| overrider.apply_to_arc(manifest, None)) as ManifestHook
        });
        let deploy_manifest_hook: Option<ManifestHook> = self
            .deploy_manifest_hook
            .then(|| Arc::new(apply_deploy_manifest_hook_to_arc) as ManifestHook);
        let ignored_optional_matcher = self.ignored_optional_matcher;
        let ignored_optional_hook = (!ignored_optional_matcher.is_empty()).then(|| {
            Arc::new(move |mut manifest: Arc<Value>| {
                let ignored = ignored_optional_names(&manifest, &ignored_optional_matcher);
                if !ignored.is_empty() {
                    remove_ignored_dependencies(Arc::make_mut(&mut manifest), &ignored);
                }
                manifest
            }) as ManifestHook
        });
        let injected_markers_hook = self.ignore_injected_markers.then(|| {
            Arc::new(|mut manifest: Arc<Value>| {
                if has_injected_markers(&manifest) {
                    remove_injected_markers(Arc::make_mut(&mut manifest));
                }
                manifest
            }) as ManifestHook
        });
        [injected_markers_hook, deploy_manifest_hook, overrides_hook, ignored_optional_hook]
            .into_iter()
            .fold(None, compose_manifest_hooks)
    }

    fn into_hooks(self) -> ManifestHooks {
        ManifestHooks {
            manifest_hook: self.manifest_hook(),
            override_bare_specifier: self.override_bare_specifier(),
            overrides_hook: self.into_overrides_hook(),
        }
    }
}

fn transform_importer_manifest(
    manifest: &PackageManifest,
    transforms: &ImporterTransforms,
) -> PackageManifest {
    let mut cloned = manifest.clone();
    if let Some(extender) = transforms.dependency_extensions.configured() {
        extender.apply(cloned.value_mut());
    }
    if transforms.ignore_injected_markers {
        remove_injected_markers(cloned.value_mut());
    }
    if transforms.deploy_manifest_hook {
        apply_deploy_manifest_hook(cloned.value_mut());
    }
    if let Some(overrider) = transforms.versions_overrider.as_deref() {
        let manifest_dir = cloned
            .path()
            .parent()
            .map(Path::to_path_buf);
        overrider.apply(&mut cloned, manifest_dir.as_deref());
    }
    let ignored = ignored_optional_names(cloned.value(), &transforms.ignored_optional_matcher);
    if !ignored.is_empty() {
        remove_ignored_dependencies(cloned.value_mut(), &ignored);
    }
    cloned
}

/// The `optionalDependencies` entries `ignoredOptionalDependencies` matches.
///
/// Callers query this before mutating, so a shared manifest with no match
/// skips the copy-on-write clone, the common case across the thousands of
/// dependency manifests one resolve reads.
fn ignored_optional_names(manifest: &Value, matcher: &Matcher) -> Vec<String> {
    if matcher.is_empty() {
        return Vec::new();
    }
    manifest
        .get("optionalDependencies")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(serde_json::Map::keys)
        .filter(|name| matcher.matches(name))
        .cloned()
        .collect()
}

/// Drop `ignored` from `optionalDependencies` and from `dependencies` alike.
/// A package listed in both fields is optional, so ignoring it has to clear
/// both declarations or the required one would pull it back in.
fn remove_ignored_dependencies(manifest: &mut Value, ignored: &[String]) {
    for field in ["optionalDependencies", "dependencies"] {
        if let Some(dependencies) = manifest.get_mut(field).and_then(Value::as_object_mut) {
            for name in ignored {
                dependencies.remove(name);
            }
        }
    }
}

fn override_entries(
    overrides: &[pnpm_config_parse_overrides::VersionOverride],
) -> Arc<[pnpm_resolving_deps_resolver::OverrideEntry]> {
    overrides
        .iter()
        .map(|entry| pnpm_resolving_deps_resolver::OverrideEntry {
            selector: entry.selector.clone(),
            parent_name: entry.parent_pkg.as_ref().map(|parent| parent.name.clone()),
            parent_range: entry.parent_pkg
                .as_ref()
                .and_then(|parent| parent.bare_specifier.clone()),
            name: entry.target_pkg.name.clone(),
            selector_range: entry.target_pkg.bare_specifier.clone(),
            new_bare_specifier: entry.new_bare_specifier.clone(),
        })
        .collect()
}
