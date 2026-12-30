use super::{
    DependenciesGraph,
    HoistedDepGraphError,
    walk::WalkState,
};
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    PackageKey,
};
use pnpm_package_is_installable::{
    InstallabilityOptions,
    InstallabilityVerdict,
    PackageInstallabilityManifest,
    WantedEngine,
    package_is_installable,
};
use std::{
    fs,
    path::Path,
};

/// Read an installed manifest only from a real package directory and regular file.
pub(crate) fn installed_package_manifest(modules: &Path, dir: &Path) -> Option<serde_json::Value> {
    let parent = dir.parent()?;
    if parent != modules && !fs::symlink_metadata(parent).is_ok_and(|entry| entry.is_dir()) {
        return None;
    }
    if !fs::symlink_metadata(dir).is_ok_and(|entry| entry.is_dir()) {
        return None;
    }
    let manifest_path = pnpm_package_manifest::project_manifest_path(dir);
    if !fs::symlink_metadata(&manifest_path).is_ok_and(|entry| entry.is_file()) {
        return None;
    }
    pnpm_package_manifest::PackageManifest::from_path(manifest_path)
        .ok()
        .map(|manifest| manifest.value().clone())
}
pub(crate) fn needs_approved_git_prepare(
    key: &PackageKey,
    policy: &crate::AllowBuildPolicy,
    manifest: &serde_json::Value,
    dir: &Path,
) -> bool {
    pnpm_git_fetcher::package_requires_prepare(manifest, dir)
        && matches!(
            pnpm_git_fetcher::resolve_package_build_permission(
                &|dep_path| policy.check(dep_path),
                &key.without_peer().pkg_id(),
                manifest,
            ),
            Ok(true),
        )
}
pub(super) fn package_present_at(
    modules: &Path,
    dir: &Path,
    resolved: &super::walk::ResolvedReference<'_>,
    rebuild: Option<super::HoistedRebuild<'_>>,
) -> bool {
    let Some(manifest) = installed_package_manifest(modules, dir) else { return false };
    let expected_version = resolved.metadata.version
        .clone()
        .or_else(|| {
            (!matches!(resolved.metadata.resolution, LockfileResolution::Directory(_))).then(|| {
                resolved.pkg_key.suffix.version().to_string()
            })
        });
    expected_version
        .as_deref()
        .is_none_or(|version| {
            manifest.get("version").and_then(serde_json::Value::as_str) == Some(version)
        })
        && !rebuild.is_some_and(|rebuild| {
            rebuild.selection.selects_git_package(&resolved.pkg_key, &resolved.metadata.resolution)
                && needs_approved_git_prepare(&resolved.pkg_key, rebuild.policy, &manifest, dir)
        })
}
/// Whether the current lockfile resolves the package at `dir`
/// differently from the wanted one.
///
/// A dep path carries the package's name and version, so the same key
/// can survive a change of tarball URL, integrity or revision, and the
/// manifest version on disk still matches. The contents are meant to
/// change, so the directory has to be imported again.
///
/// Both install paths reach this: each is handed the current lockfile.
/// `false` when there is no previous graph to compare against, which is
/// an install with no current lockfile or one whose `packages:` map is
/// empty. The recorded location and the manifest version stay the only
/// evidence there, as they are for pnpm's `skipFetch`.
pub(super) fn resolution_changed_at(
    prev_graph: Option<&DependenciesGraph>,
    dir: &Path,
    wanted: &LockfileResolution,
) -> bool {
    prev_graph.is_some_and(|graph| {
        graph
            .get(dir)
            .is_some_and(|node| &node.package.resolution != wanted)
    })
}
/// Whether the installability filter rules this package out on this
/// host. Applied only when `!opts.include_incompatible_packages`. An
/// optional dep on an unsupported platform is silently skipped; a
/// required one is an error.
pub(super) fn installability_skip(
    state: &WalkState<'_>,
    pkg_key: &PackageKey,
    metadata: &pnpm_lockfile::PackageMetadata,
    snapshot: Option<&pnpm_lockfile::SnapshotEntry>,
) -> Result<bool, HoistedDepGraphError> {
    if state.opts.include_incompatible_packages {
        return Ok(false);
    }
    let mut manifest = manifest_for_installability(pkg_key, metadata);
    let optional = snapshot.is_some_and(|snapshot| snapshot.optional);
    if state.opts.installability.engine_strict
        && crate::installability::snapshot_is_patched(pkg_key, snapshot)
    {
        manifest.engines = None;
    }
    let install_opts = InstallabilityOptions {
        engine_strict: state.opts.installability.engine_strict,
        optional,
        current_node_version: &state.opts.installability.current_node_version,
        pnpm_version: None,
        current_os: &state.opts.installability.current_os,
        current_cpu: &state.opts.installability.current_cpu,
        current_libc: &state.opts.installability.current_libc,
        supported_architectures: state.opts.installability
            .supported_architectures
            .as_ref(),
    };
    match package_is_installable(&pkg_key.to_string(), &manifest, &install_opts) {
        Ok(
            InstallabilityVerdict::Installable | InstallabilityVerdict::ProceedWithWarning { .. },
        ) => Ok(false),
        Ok(InstallabilityVerdict::SkipOptional { .. }) => Ok(true),
        Err(source) => Err(HoistedDepGraphError::Installability(source)),
    }
}
/// Look up the metadata side of a snapshot. Pacquet stores
/// `packages` and `snapshots` separately; the walker needs the
/// metadata for resolution / `has_bin` / bundledDependencies.
pub(super) fn lookup_package_metadata<'a>(
    lockfile: &'a Lockfile,
    key: &PackageKey,
) -> Option<&'a pnpm_lockfile::PackageMetadata> {
    let packages = lockfile.packages.as_ref()?;
    // `packages:` keys are peer-stripped (`react-dom@19.2.7`), while a
    // hoister reference carries the full peer suffix
    // (`react-dom@19.2.7(react@19.2.7)`). Try the exact key first
    // (peerless references (the common case) hit immediately), then
    // fall back to the stripped key so peered snapshots resolve their
    // metadata instead of being silently dropped from the graph along
    // with their whole subtree.
    packages
        .get(key)
        .or_else(|| {
            if key.suffix.peer().is_empty() {
                return None;
            }
            packages.get(&key.without_peer())
        })
}
/// Project the platform / engines axes from a `PackageMetadata`
/// onto the [`PackageInstallabilityManifest`] shape
/// [`package_is_installable`] consumes. Extracted into its own
/// helper so the walker body stays small.
pub(super) fn manifest_for_installability(
    pkg_key: &PackageKey,
    metadata: &pnpm_lockfile::PackageMetadata,
) -> PackageInstallabilityManifest {
    let engines = metadata.engines
        .as_ref()
        .map(|engines| WantedEngine {
            node: engines.get("node").cloned(),
            pnpm: engines.get("pnpm").cloned(),
        });
    PackageInstallabilityManifest {
        name: pkg_key.name.to_string(),
        engines,
        cpu: metadata.cpu.clone(),
        os: metadata.os.clone(),
        libc: metadata.libc.as_deref().map(<[String]>::to_vec),
    }
}
/// Lockfile-relative path string (`dir` relative to `lockfile_dir`).
/// Returns an empty string when `dir == lockfile_dir`.
///
/// Backslashes are normalized to forward slashes so the value is
/// portable across platforms, `.modules.yaml.hoistedLocations`
/// is read on whatever OS the next install runs on, and
/// `pnpm-lock.yaml` already uses forward slashes for the same
/// reason. pacquet normalizes here for cross-platform consistency
/// with the rest of pnpm's serialised formats.
pub(super) fn path_relative_to_lockfile_dir(dir: &Path, lockfile_dir: &Path) -> String {
    dir.strip_prefix(lockfile_dir)
        .map(Path::to_string_lossy)
        .map(|replace| replace.replace('\\', "/"))
        .unwrap_or_else(|_| dir.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::installed_package_manifest;
    use std::fs;

    #[test]
    fn reads_alternate_manifest_formats() {
        for basename in ["package.json5", "package.yaml"] {
            let root = tempfile::tempdir().unwrap();
            let modules = root.path().join("node_modules");
            let dir = modules.join("tool");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(basename), r#"{"name":"tool","version":"1.0.0"}"#).unwrap();

            let manifest = installed_package_manifest(&modules, &dir).unwrap();
            assert_eq!(
                manifest.get("name").and_then(|value| value.as_str()),
                Some("tool"),
                "{basename}",
            );
        }
    }
}
