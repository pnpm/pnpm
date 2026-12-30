use crate::install_state::ProjectManifestsByDir;
use pnpm_package_manifest::{
    PROJECT_MANIFEST_BASENAMES,
    PackageManifest,
};
use pnpm_resolving_local_resolver::{
    LocalDirectory,
    LocalDirectoryUse,
    PublishingProjectSearch,
    directory_name_manifest,
    local_directory_manifest,
};
use std::{
    borrow::Cow,
    path::{
        Path,
        PathBuf,
    },
};

/// Each project's manifest as another importer's injected dependency reads
/// it: the project's entry in `dependency_manifests` when it has one, else
/// its importer manifest.
pub(crate) fn project_manifests_by_dir<'a>(
    manifests: impl IntoIterator<Item = &'a PackageManifest>,
    dependency_manifests: Option<&ProjectManifestsByDir<'a>>,
) -> ProjectManifestsByDir<'a> {
    let mut by_dir: ProjectManifestsByDir<'a> = manifests
        .into_iter()
        .filter_map(|manifest| {
            let dir = manifest.path().parent()?;
            Some((pnpm_fs::lexical_normalize(dir), manifest))
        })
        .collect();
    if let Some(dependency_manifests) = dependency_manifests {
        by_dir.extend(
            dependency_manifests
                .iter()
                .map(|(dir, manifest)| (dir.clone(), *manifest)),
        );
    }
    by_dir
}

/// The dependency manifests `projects` carry (see
/// [`pnpm_workspace::Project::dependency_manifest`]), keyed by project
/// directory. `None` when no project carries one, which is every install the
/// Node-API binding did not hand such a manifest to.
pub(crate) fn dependency_manifests_by_dir(
    projects: Option<&[pnpm_workspace::Project]>,
) -> Option<ProjectManifestsByDir<'_>> {
    let by_dir: ProjectManifestsByDir<'_> = projects?
        .iter()
        .filter_map(|project| {
            let manifest = project.dependency_manifest.as_ref()?;
            Some((pnpm_fs::lexical_normalize(&project.root_dir), manifest))
        })
        .collect();
    (!by_dir.is_empty()).then_some(by_dir)
}

/// A local directory dependency's directory and where its manifest may come
/// from.
pub(in crate::install::lockfile_freshness) struct InjectedDirectory<'a> {
    pub(in crate::install::lockfile_freshness) dir: &'a Path,
    /// `dir` as the lockfile records it, relative to `lockfile_dir`.
    pub(in crate::install::lockfile_freshness) recorded: &'a str,
    pub(in crate::install::lockfile_freshness) lockfile_dir: &'a Path,
    /// Bounds the publishing project that describes `dir`, as it bounds the
    /// resolver's search.
    pub(in crate::install::lockfile_freshness) workspace_root: &'a Path,
    pub(in crate::install::lockfile_freshness) manifests_by_dir: &'a ProjectManifestsByDir<'a>,
}

/// The manifest of the project that `recorded` names as publishing from a
/// directory outside itself, else the one [`local_directory_manifest`]
/// describes the dependency with, before any hook, else the directory's name. `None` when a manifest fails
/// to read, or when nothing describes the directory and it does not exist.
pub(in crate::install::lockfile_freshness) fn unhooked_manifest(
    injected: &InjectedDirectory<'_>,
) -> Option<PackageManifest> {
    if let Some(manifest) = outside_publisher_manifest(injected) {
        return Some(PackageManifest::from_value(
            injected.dir.join("package.json"),
            manifest.into_owned(),
        ));
    }
    let directory = LocalDirectory {
        dir: injected.dir,
        usage: LocalDirectoryUse::Copied,
        workspace_root: injected.workspace_root,
        project_manifest: &|dir| {
            injected.manifests_by_dir.get(dir).map(|manifest| manifest.value())
        },
        publishing_project_search: PublishingProjectSearch::Anywhere,
    };
    let manifest = match local_directory_manifest(&directory).ok()? {
        Some(manifest) => manifest,
        None if injected.dir.is_dir() => directory_name_manifest(injected.dir),
        None => return None,
    };
    Some(PackageManifest::from_value(injected.dir.join("package.json"), manifest))
}

/// The manifest of the project whose directory `recorded` leaves to reach the
/// directory the project publishes from. [`local_directory_manifest`] looks
/// for a publishing project only above the directory.
fn outside_publisher_manifest<'a>(
    injected: &InjectedDirectory<'a>,
) -> Option<Cow<'a, serde_json::Value>> {
    let (project, _) =
        pnpm_resolving_npm_resolver::split_outside_publish_directory(injected.recorded)?;
    let project_dir = pnpm_fs::lexical_normalize(&injected.lockfile_dir.join(project));
    if !pnpm_fs::is_subdir(injected.workspace_root, &project_dir) {
        return None;
    }
    let manifest = match injected.manifests_by_dir.get(&project_dir) {
        Some(manifest) => Cow::Borrowed(manifest.value()),
        None => Cow::Owned(
            pnpm_package_manifest::safe_read_project_manifest_from_dir(&project_dir).ok()??,
        ),
    };
    links_publish_directory(&project_dir, &manifest, injected.dir).then_some(manifest)
}

/// Whether other projects get `normalized_target` in place of the project at
/// `project_dir`.
fn links_publish_directory(
    project_dir: &Path,
    manifest: &serde_json::Value,
    normalized_target: &Path,
) -> bool {
    pnpm_package_manifest::linked_publish_directory(manifest).is_some()
        && pnpm_package_manifest::publishes_from_directory(project_dir, manifest, normalized_target)
}

/// The manifest of the loaded project called `name` that publishes from
/// `target_dir`, wherever in the workspace the project is.
pub(super) fn named_publisher_manifest<'a>(
    dirs: &super::spec::SpecDirs<'a>,
    target_dir: &Path,
    name: &str,
) -> Option<Cow<'a, serde_json::Value>> {
    let normalized = pnpm_fs::lexical_normalize(target_dir);
    if !pnpm_fs::is_subdir(dirs.workspace_root, &normalized) {
        return None;
    }
    let target_exists = std::fs::symlink_metadata(&normalized).is_ok();
    dirs.manifests_by_dir
        .iter()
        .filter(|(_, manifest)| {
            manifest
                .value()
                .get("name")
                .and_then(serde_json::Value::as_str)
                == Some(name)
        })
        .filter(|(dir, manifest)| links_publish_directory(dir, manifest.value(), &normalized))
        .filter(|(dir, _)| !target_exists || existing_target_stays_inside(dirs, dir, &normalized))
        .find_map(|(dir, _)| project_or_disk_manifest(dirs, dir))
}

pub(super) fn workspace_path_matches_target(
    dirs: &super::spec::SpecDirs<'_>,
    resolved_spec: &Path,
    resolved_target: &Path,
) -> bool {
    if resolved_spec == resolved_target {
        return true;
    }
    project_or_disk_manifest(dirs, resolved_spec)
        .is_some_and(|manifest| {
            pnpm_package_manifest::publishes_from_directory(
                resolved_spec,
                &manifest,
                resolved_target,
            )
        })
}

/// The manifest of the workspace project at `target_dir` or publishing from
/// `target_dir`: the one already loaded for it, else the ancestor project
/// whose `publishConfig.directory` is `target_dir`, else its manifest file,
/// read only when it stays inside the workspace.
pub(super) fn target_manifest<'a>(
    dirs: &super::spec::SpecDirs<'a>,
    target_dir: &Path,
) -> Option<Cow<'a, serde_json::Value>> {
    let normalized = pnpm_fs::lexical_normalize(target_dir);
    if dirs.manifests_by_dir.contains_key(&normalized) {
        return project_or_disk_manifest(dirs, target_dir);
    }
    publishing_project_manifest(dirs, &normalized)
        .or_else(|| project_or_disk_manifest(dirs, target_dir))
}

fn project_or_disk_manifest<'a>(
    dirs: &super::spec::SpecDirs<'a>,
    target_dir: &Path,
) -> Option<Cow<'a, serde_json::Value>> {
    let normalized = pnpm_fs::lexical_normalize(target_dir);
    if let Some(manifest) = dirs.manifests_by_dir.get(&normalized) {
        // A workspace project is trusted wherever its directory resolves, as
        // resolution reads it there. A project passed in memory may have no
        // manifest file. One whose manifest file links outside the project's
        // directory is not trusted, as the disk read below does not trust it.
        let canonical_dir = dirs.canonical_paths.canonicalize(target_dir).ok()?;
        let escapes = match manifest_file(dirs.canonical_paths, target_dir) {
            Ok(Some(file)) => !pnpm_fs::is_subdir(&canonical_dir, &file.canonical),
            Ok(None) => false,
            Err(_) => true,
        };
        return (!escapes).then_some(Cow::Borrowed(manifest.value()));
    }
    let canonical_root =
        target_dir_within_workspace(dirs.canonical_paths, dirs.workspace_root, target_dir).ok()?;
    let file = manifest_file(dirs.canonical_paths, target_dir).ok()??;
    if !pnpm_fs::is_subdir(&canonical_root, &file.canonical) {
        return None;
    }
    let content = std::fs::read_to_string(&file.canonical).ok()?;
    pnpm_package_manifest::parse_project_manifest(&file.path, &content).ok().map(Cow::Owned)
}

struct ManifestFile {
    /// Where the directory holds it, which names its format.
    path: PathBuf,
    canonical: PathBuf,
}

/// The first of [`PROJECT_MANIFEST_BASENAMES`] that `dir` holds, as
/// [`pnpm_package_manifest::safe_read_project_manifest_from_dir`] picks it: a
/// link that leads nowhere is passed over. An error when one cannot be
/// resolved.
fn manifest_file(
    canonical_paths: &pnpm_fs::CanonicalPaths,
    dir: &Path,
) -> std::io::Result<Option<ManifestFile>> {
    for basename in PROJECT_MANIFEST_BASENAMES {
        let path = dir.join(basename);
        match canonical_paths.canonicalize(&path) {
            Ok(canonical) => return Ok(Some(ManifestFile { path, canonical })),
            Err(error) if pnpm_fs::is_not_found(&error) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

pub(super) fn publishing_project_manifest<'a>(
    dirs: &super::spec::SpecDirs<'a>,
    normalized_target: &Path,
) -> Option<Cow<'a, serde_json::Value>> {
    if !pnpm_fs::is_subdir(dirs.workspace_root, normalized_target) {
        return None;
    }
    let target_exists = std::fs::symlink_metadata(normalized_target).is_ok();
    for candidate in normalized_target.ancestors().skip(1) {
        if !pnpm_fs::is_subdir(dirs.workspace_root, candidate) {
            return None;
        }
        if target_exists && !existing_target_stays_inside(dirs, candidate, normalized_target) {
            continue;
        }
        if let Some(manifest) = project_or_disk_manifest(dirs, candidate)
            && pnpm_package_manifest::publishes_from_directory(
                candidate,
                &manifest,
                normalized_target,
            )
        {
            return Some(manifest);
        }
    }
    None
}

/// Whether an existing publish target stays inside the workspace or, when
/// `candidate` is a loaded project, inside that project's own directory, as
/// [`project_or_disk_manifest`] trusts a loaded project wherever it resolves.
fn existing_target_stays_inside(
    dirs: &super::spec::SpecDirs<'_>,
    candidate: &Path,
    normalized_target: &Path,
) -> bool {
    let within = |boundary| {
        target_dir_within_workspace(dirs.canonical_paths, boundary, normalized_target).is_ok()
    };
    within(dirs.workspace_root)
        || (dirs.manifests_by_dir.contains_key(candidate) && within(candidate))
}

/// The canonical `workspace_root`, when `target_dir` lies inside it both as
/// written and with symlinks resolved.
fn target_dir_within_workspace(
    canonical_paths: &pnpm_fs::CanonicalPaths,
    workspace_root: &Path,
    target_dir: &Path,
) -> Result<PathBuf, ()> {
    if !pnpm_fs::is_subdir(workspace_root, target_dir) {
        return Err(());
    }
    let canonical_root = canonical_paths
        .canonicalize(workspace_root)
        .map_err(|_| ())?;
    let canonical_target = canonical_paths
        .canonicalize(target_dir)
        .map_err(|_| ())?;
    if !pnpm_fs::is_subdir(&canonical_root, &canonical_target) {
        return Err(());
    }
    Ok(canonical_root)
}

/// Whether `key` is a `<name>@file://...` directory entry synthesized by
/// `pnpm deploy`, whose snapshot already carries the source workspace's
/// resolved catalog entries, overrides, extensions, hooks, and peer bindings.
///
/// Requires `dep_spec.version` to use the `<name>@file://...` alias shape and
/// distinguishes a two-slash `file://server/share/...` deploy URL from an
/// ordinary Windows UNC `file:` dependency whose `resolution.directory` is the
/// same `//server/share/...` string.
pub(in crate::install::lockfile_freshness) fn is_deploy_file_url_key(
    dep_spec: &pnpm_lockfile::ResolvedDependencySpec,
    key: &pnpm_lockfile::PackageKey,
    directory: &str,
) -> bool {
    matches!(dep_spec.version, pnpm_lockfile::ImporterDepVersion::Alias(_))
        && is_deploy_file_url(key, directory)
}

/// The key half of [`is_deploy_file_url_key`], for a directory package whose
/// parent is a package, which records it by key alone.
pub(in crate::install::lockfile_freshness) fn is_deploy_file_url(
    key: &pnpm_lockfile::PackageKey,
    directory: &str,
) -> bool {
    matches!(
        key.suffix.version(),
        pnpm_lockfile::VersionPart::File(path)
            if !pnpm_local_spec::is_tarball_filename(path)
                && (path.starts_with("///") || (path.starts_with("//") && path != directory)),
    )
}
