//! Shared workspace-manifest persistence for installs and the
//! manifest-mutating commands (`add`, `update`, `remove`): merge freshly
//! resolved catalog entries and, under `catalog.unused: prune`, drop the
//! entries no workspace project references anymore. One write covers both.
//!
//! A second, post-install write runs the `minimumReleaseAgeExcludePrune`,
//! `trustPolicyExcludePrune`, and `permissions.unused: prune` passes: they
//! need the lockfile the install just wrote (the catalog write happens
//! before the install so the resolver reads the new entries back), so
//! they cannot ride along.

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use pnpm_lockfile::{
    EnvLockfile,
    LoadLockfileError,
    Lockfile,
    PackageKey,
    prune_env_lockfile,
    retain_config_dependencies,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
    PackageManifestError,
};
use pnpm_workspace::{
    FindWorkspaceDirError,
    FindWorkspaceProjectsError,
    FindWorkspaceProjectsOpts,
    Project,
    ReadWorkspaceManifestError,
    find_workspace_projects,
    read_workspace_manifest,
    workspace_package_patterns,
};
use pnpm_workspace_manifest_writer::{
    CatalogReferenceSources,
    PrunedExclusions,
    ResolvedPackageVersions,
    UpdateWorkspaceManifestError,
    UpdateWorkspaceManifestOptions,
    update_workspace_manifest,
    update_workspace_manifest_with_pruned_exclusions,
};
use std::path::{
    Path,
    PathBuf,
};

/// Failure modes of the workspace-manifest write (including the
/// project discovery the cleanup pass needs).
#[derive(Debug, Display, Error, Diagnostic)]
pub enum WriteWorkspaceCatalogsError {
    #[diagnostic(transparent)]
    FindWorkspaceDir(#[error(source)] FindWorkspaceDirError),

    #[diagnostic(transparent)]
    ReadWorkspaceManifest(#[error(source)] ReadWorkspaceManifestError),

    #[diagnostic(transparent)]
    FindWorkspaceProjects(#[error(source)] FindWorkspaceProjectsError),

    #[diagnostic(transparent)]
    LoadLockfile(#[error(source)] LoadLockfileError),

    #[diagnostic(transparent)]
    ReadLinkedManifest(#[error(source)] PackageManifestError),

    #[diagnostic(transparent)]
    Write(#[error(source)] UpdateWorkspaceManifestError),
}

/// Single-project variant: `current_manifest` (whose in-memory
/// dependency edits may not be on disk yet) stands in for its project
/// in the reference scan. The workspace dir is derived from the
/// manifest's directory when the caller has not already resolved one.
pub(crate) fn write_workspace_catalogs(
    config: &Config,
    workspace_dir: Option<&Path>,
    updated_catalogs: &Catalogs,
    kept_catalogs: Option<&Catalogs>,
    current_manifest: &PackageManifest,
) -> Result<(), WriteWorkspaceCatalogsError> {
    if updated_catalogs.is_empty() && !config.catalog_prune {
        return Ok(());
    }
    let workspace_dir = match workspace_dir {
        Some(dir) => dir.to_path_buf(),
        None => derive_workspace_dir(config, current_manifest)?,
    };
    let projects = if config.catalog_prune {
        load_cleanup_projects(&workspace_dir, config.managed_directories())?
    } else {
        Vec::new()
    };
    let all_projects = manifest_refs_with_current(&projects, current_manifest);
    update_workspace_manifest(
        &workspace_dir,
        &UpdateWorkspaceManifestOptions {
            updated_catalogs: Some(updated_catalogs),
            catalog_prune: config.catalog_prune,
            catalog_references: CatalogReferenceSources {
                all_projects: &all_projects,
                kept_catalogs,
            },
            ..Default::default()
        },
    )
    .map_err(WriteWorkspaceCatalogsError::Write)
}

/// Workspace variant: `projects` already carries every project with its
/// in-memory manifest edits, so the reference scan uses it directly.
pub(crate) fn write_workspace_catalogs_selected(
    config: &Config,
    workspace_dir: &Path,
    updated_catalogs: &Catalogs,
    kept_catalogs: Option<&Catalogs>,
    projects: &[Project],
) -> Result<(), WriteWorkspaceCatalogsError> {
    if updated_catalogs.is_empty() && !config.catalog_prune {
        return Ok(());
    }
    let all_projects: Vec<&PackageManifest> = projects
        .iter()
        .map(|project| &project.manifest)
        .collect();
    update_workspace_manifest(
        workspace_dir,
        &UpdateWorkspaceManifestOptions {
            updated_catalogs: Some(updated_catalogs),
            catalog_prune: config.catalog_prune,
            catalog_references: CatalogReferenceSources {
                all_projects: &all_projects,
                kept_catalogs,
            },
            ..Default::default()
        },
    )
    .map_err(WriteWorkspaceCatalogsError::Write)
}

/// The catalog entries `lockfile` records.
pub(crate) fn lockfile_catalogs(lockfile: &Lockfile) -> Option<Catalogs> {
    let catalogs = lockfile.catalogs.as_ref()?;
    Some(
        catalogs
            .iter()
            .map(|(catalog_name, entries)| {
                let entries = entries
                    .iter()
                    .map(|(alias, entry)| (alias.clone(), entry.specifier.clone()))
                    .collect();
                (catalog_name.clone(), entries)
            })
            .collect(),
    )
}

/// The catalog entries of the lockfile at `lockfile_path`, which
/// `catalog.unused: prune` keeps so a frozen install still matches that lockfile.
/// `None` when pruning is off, when `lockfile` is false (the file
/// would be stale), or when there is no lockfile.
pub(crate) fn written_lockfile_catalogs(
    config: &Config,
    lockfile_path: Option<&Path>,
) -> Result<Option<Catalogs>, WriteWorkspaceCatalogsError> {
    if !config.catalog_prune || !config.lockfile {
        return Ok(None);
    }
    let Some(lockfile_path) = lockfile_path else { return Ok(None) };
    Lockfile::load_from_path(lockfile_path)
        .map_err(WriteWorkspaceCatalogsError::LoadLockfile)
        .map(|lockfile| lockfile.as_ref().and_then(lockfile_catalogs))
}

fn derive_workspace_dir(
    config: &Config,
    current_manifest: &PackageManifest,
) -> Result<PathBuf, WriteWorkspaceCatalogsError> {
    let manifest_dir = current_manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir")
        .to_path_buf();
    let workspace_dir =
        crate::workspace_root::configured_or_discovered_workspace_dir(config, &manifest_dir)
            .map_err(WriteWorkspaceCatalogsError::FindWorkspaceDir)?
            .unwrap_or(manifest_dir);
    Ok(workspace_dir)
}

/// Workspace policy edits and the project lockfiles that established them.
#[derive(Default)]
pub struct PrunedInstallExclusions {
    pub(crate) lockfiles: std::collections::BTreeMap<PathBuf, String>,
    pub(crate) edits: PrunedExclusions,
}

impl PrunedInstallExclusions {
    #[must_use]
    pub fn enabled(config: &Config) -> bool {
        (config.minimum_release_age_exclude_prune
            && config.minimum_release_age_exclude.is_some())
            || (config.trust_policy_exclude_prune && config.trust_policy_exclude.is_some())
            || (config.prunes_unused_permissions()
                && (!config.allow_builds.is_empty() || !config.allow_skills.is_empty()))
    }

    /// The wanted lockfile the install in `root` wrote: the branch
    /// lockfile when one is configured and not merged. Its digest is
    /// recorded when `record_digest` is set.
    fn load_installed_lockfile(
        &mut self,
        config: &Config,
        root: &Path,
        record_digest: bool,
    ) -> Result<Option<Lockfile>, LoadLockfileError> {
        let path = root.join(config.wanted_lockfile_name());
        Ok(Lockfile::load_wanted_with_digest(&path)?
            .map(|(lockfile, digest)| {
                if record_digest {
                    self.lockfiles.insert(root.to_owned(), digest);
                }
                lockfile
            }))
    }
}

/// Post-install pass under `minimumReleaseAgeExcludePrune` /
/// `trustPolicyExcludePrune` / `permissions.unused: prune`: prune the
/// entries the lockfile written by the just-finished install no longer
/// records.
///
/// The pass may only drop an entry it can prove nothing resolves, so it
/// needs a lockfile covering every project the exclude lists govern,
/// only a shared one does. Under dedicated per-project lockfiles
/// (`sharedWorkspaceLockfile: false` with no `lockfileDir` pinning them
/// back together) every entry a sibling project needs would look
/// unresolved, so the pass no-ops; the commands that install every
/// selected project one by one run [`prune_against_project_lockfiles`]
/// once they are done. It also no-ops when the settings are
/// off, when lockfile persistence is disabled (`lockfile: false`, the
/// on-disk lockfile would be stale), and when no lockfile exists,
/// mirroring the `all_projects` guard of the catalog cleanup.
pub(crate) fn post_install_prune(
    config: &Config,
    workspace_dir: Option<&Path>,
    current_manifest: &PackageManifest,
) -> Result<PrunedInstallExclusions, WriteWorkspaceCatalogsError> {
    if !config.lockfile || !config.shares_one_lockfile() {
        return Ok(PrunedInstallExclusions::default());
    }
    let workspace_dir = match workspace_dir {
        Some(dir) => dir.to_path_buf(),
        None => derive_workspace_dir(config, current_manifest)?,
    };
    let package_names = permission_kept_project_names(config, &workspace_dir)?;
    prune_from_project_lockfiles(config, &workspace_dir, [workspace_dir.as_path()], &package_names)
}

/// The workspace project names whose permission entries a
/// `permissions.unused: prune` pass keeps; empty when the pass is off.
fn permission_kept_project_names(
    config: &Config,
    workspace_dir: &Path,
) -> Result<Vec<String>, WriteWorkspaceCatalogsError> {
    if !config.prunes_unused_permissions() {
        return Ok(Vec::new());
    }
    Ok(load_cleanup_projects(workspace_dir, config.managed_directories())?
        .iter()
        .filter_map(workspace_package_name)
        .collect())
}

/// The name a workspace project's manifest declares, when it declares
/// one: `workspace:` and `link:` dependencies appear in importer entries,
/// not in lockfile snapshots, so their permission entries would look
/// unused to the prune.
fn workspace_package_name(project: &Project) -> Option<String> {
    project.manifest
        .value()
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string)
}

/// The post-install exclude prune for a workspace with a lockfile per project
/// (`sharedWorkspaceLockfile: false`). The caller runs it once, after a
/// command has installed every workspace project, never while any of them
/// is still installing and never after a filtered run, whose unselected
/// projects' lockfiles may lag behind their manifests.
///
/// Every workspace project's lockfile is read back and their resolved
/// versions are merged, so an entry is pruned only when no lockfile in the
/// workspace records it. A project with no lockfile has recorded nothing
/// to prove with, so the pass no-ops rather than drop an entry that
/// project may need.
pub fn prune_against_project_lockfiles(
    config: &Config,
    workspace_dir: &Path,
) -> Result<PrunedInstallExclusions, WriteWorkspaceCatalogsError> {
    if !config.lockfile || config.shares_one_lockfile() {
        return Ok(PrunedInstallExclusions::default());
    }
    let projects = load_cleanup_projects(workspace_dir, config.managed_directories())?;
    if projects.is_empty() {
        return Ok(PrunedInstallExclusions::default());
    }
    let package_names: Vec<String> = projects
        .iter()
        .filter_map(workspace_package_name)
        .collect();
    let mut project_dirs: Vec<PathBuf> = projects
        .into_iter()
        .map(|project| project.root_dir)
        .collect();
    let normalized_root = pnpm_fs::lexical_normalize(workspace_dir);
    if pnpm_package_manifest::project_manifest_path(workspace_dir).is_file()
        && !project_dirs
            .iter()
            .any(|dir| pnpm_fs::lexical_normalize(dir) == normalized_root)
    {
        project_dirs.push(workspace_dir.to_path_buf());
    }
    prune_from_project_lockfiles(
        config,
        workspace_dir,
        project_dirs.iter().map(PathBuf::as_path),
        &package_names,
    )
}

fn prune_from_project_lockfiles<'a>(
    config: &Config,
    workspace_dir: &Path,
    project_dirs: impl IntoIterator<Item = &'a Path>,
    workspace_package_names: &[String],
) -> Result<PrunedInstallExclusions, WriteWorkspaceCatalogsError> {
    let mut resolved = ResolvedPackageVersions::new();
    for name in workspace_package_names {
        resolved.entry(name.clone()).or_default();
    }
    let mut pruned = PrunedInstallExclusions::default();
    let record_digests = PrunedInstallExclusions::enabled(config);
    for project_dir in project_dirs {
        let root = config.lockfile_dir_for(project_dir);
        let loaded = pruned.load_installed_lockfile(config, root, record_digests);
        let Some(lockfile) = loaded.map_err(WriteWorkspaceCatalogsError::LoadLockfile)? else {
            return Ok(PrunedInstallExclusions::default());
        };
        record_lockfile_packages(config, root, &lockfile, &mut resolved)
            .map_err(WriteWorkspaceCatalogsError::ReadLinkedManifest)?;
    }
    pruned.edits = prune_unresolved_entries(config, workspace_dir, resolved)?;
    Ok(pruned)
}

fn prune_unresolved_entries(
    config: &Config,
    workspace_dir: &Path,
    mut resolved: ResolvedPackageVersions,
) -> Result<PrunedExclusions, WriteWorkspaceCatalogsError> {
    record_config_dependency_versions(config, workspace_dir, &mut resolved)?;
    update_workspace_manifest_with_pruned_exclusions(
        workspace_dir,
        &UpdateWorkspaceManifestOptions {
            prune_minimum_release_age_excludes: config.minimum_release_age_exclude_prune,
            prune_trust_policy_excludes: config.trust_policy_exclude_prune,
            prune_unused_permissions: config.prunes_unused_permissions(),
            resolved_package_versions: Some(&resolved),
            ..Default::default()
        },
    )
    .map_err(WriteWorkspaceCatalogsError::Write)
}

fn record_config_dependency_versions(
    config: &Config,
    workspace_dir: &Path,
    resolved: &mut ResolvedPackageVersions,
) -> Result<(), WriteWorkspaceCatalogsError> {
    if (config.minimum_release_age_exclude_prune
        || config.trust_policy_exclude_prune
        || config.prunes_unused_permissions())
        && let Some(mut env) = EnvLockfile::read(config.root_project_manifest_dir(workspace_dir))
            .map_err(WriteWorkspaceCatalogsError::LoadLockfile)?
    {
        retain_config_dependencies(&mut env, |name| {
            config.config_dependencies
                .as_ref()
                .is_some_and(|dependencies| dependencies.contains_key(name))
        });
        prune_env_lockfile(&mut env);
        record_resolved_package_versions(env.snapshots.keys(), resolved);
    }
    Ok(())
}

/// Pruning can run after a lockfile-only install. Use the lockfile bytes the
/// materialized tree was validated against to decide which settings still apply.
pub(crate) fn installed_prune_versions(
    config: &Config,
    lockfile_root: &Path,
    digest: &str,
    covers_projects: impl FnOnce(&Lockfile) -> bool,
) -> Option<ResolvedPackageVersions> {
    let workspace = config.workspace_dir.as_deref().unwrap_or(lockfile_root);
    let path = lockfile_root.join(config.wanted_lockfile_name());
    let content = std::fs::read_to_string(&path).ok()?;
    if pnpm_crypto_hash::create_short_hash(&content) != digest {
        return None;
    }
    let installed = Lockfile::parse(&content, &path).ok()??;
    if !covers_projects(&installed) {
        return None;
    }
    let mut versions: ResolvedPackageVersions = permission_kept_project_names(config, workspace)
        .ok()?
        .into_iter()
        .map(|name| (name, std::collections::BTreeSet::new()))
        .collect();
    record_config_dependency_versions(config, workspace, &mut versions).ok()?;
    record_lockfile_packages(config, lockfile_root, &installed, &mut versions).ok()?;
    Some(versions)
}

/// Records the packages the lockfile in `lockfile_dir` resolves. Under
/// `permissions.unused: prune` this includes the packages its importers
/// link (`link:` versions), which have no snapshot yet stay installed: by
/// alias, and by the name the linked directory's manifest declares.
fn record_lockfile_packages(
    config: &Config,
    lockfile_dir: &Path,
    lockfile: &Lockfile,
    resolved: &mut ResolvedPackageVersions,
) -> Result<(), PackageManifestError> {
    record_resolved_package_versions(
        lockfile.snapshots.iter().flat_map(|snapshots| snapshots.keys()),
        resolved,
    );
    if !config.prunes_unused_permissions() {
        return Ok(());
    }
    for (importer_id, importer) in &lockfile.importers {
        let linked = importer.dependencies_by_groups([
            DependencyGroup::Prod,
            DependencyGroup::Dev,
            DependencyGroup::Optional,
        ]);
        for (alias, spec) in linked {
            let Some(target) = spec.version.as_link_target() else { continue };
            resolved.entry(alias.to_string()).or_default();
            let target_dir = lockfile_dir.join(importer_id).join(target);
            let name = pnpm_package_manifest::safe_read_project_manifest_from_dir(&target_dir)?
                .and_then(|manifest| {
                    manifest
                        .get("name")?
                        .as_str()
                        .map(ToString::to_string)
                });
            if let Some(name) = name {
                resolved.entry(name).or_default();
            }
        }
    }
    Ok(())
}

/// Adds each snapshot key to `resolved` with its resolved version.
/// A registry-qualified slot (`<name>@<registryName>:<version>`)
/// registers the version after the prefix. `PkgVerPeer::version_semver`
/// treats it as opaque for reuse/preference paths, but here the version
/// within the named registry is exactly what a versioned exclude entry
/// names. Packages resolved from a non-semver source (git, tarball,
/// `file:`) register only their name: their presence can still be
/// confirmed (a bare-name exclude entry survives), but no exact version
/// can (a versioned entry is pruned). A `crate:` tool also registers its
/// version under `crate:<name>`, the name its exclude entries use.
fn record_resolved_package_versions<'a>(
    keys: impl IntoIterator<Item = &'a PackageKey>,
    resolved: &mut ResolvedPackageVersions,
) {
    for key in keys {
        if let Some(version) = key.suffix.crate_version() {
            resolved
                .entry(format!("crate:{}", key.name))
                .or_default()
                .insert(version.to_string());
        }
        let versions = resolved.entry(key.name.to_string()).or_default();
        let version = key.suffix
            .version_semver()
            .or_else(|| key.suffix.registry_qualified().map(|(_, version)| version));
        if let Some(version) = version {
            versions.insert(version.to_string());
        }
    }
}

/// Every project manifest under `workspace_dir`, read from disk. An
/// absent `pnpm-workspace.yaml` yields no projects, which disables the
/// cleanup pass; there is no workspace manifest to clean either.
fn load_cleanup_projects(
    workspace_dir: &Path,
    ignored_directories: Vec<PathBuf>,
) -> Result<Vec<Project>, WriteWorkspaceCatalogsError> {
    let Some(workspace_manifest) = read_workspace_manifest(workspace_dir)
        .map_err(WriteWorkspaceCatalogsError::ReadWorkspaceManifest)?
    else {
        return Ok(Vec::new());
    };
    let opts = FindWorkspaceProjectsOpts {
        patterns: Some(workspace_package_patterns(&workspace_manifest)),
        ignored_directories,
    };
    find_workspace_projects(workspace_dir, &opts)
        .map_err(WriteWorkspaceCatalogsError::FindWorkspaceProjects)
}

/// `projects` with `current` standing in for its on-disk manifest, and
/// appended when discovery did not surface its project at all.
fn manifest_refs_with_current<'a>(
    projects: &'a [Project],
    current: &'a PackageManifest,
) -> Vec<&'a PackageManifest> {
    let mut refs: Vec<&PackageManifest> = Vec::with_capacity(projects.len() + 1);
    let mut replaced = false;
    for project in projects {
        if project.manifest.path() == current.path() {
            refs.push(current);
            replaced = true;
        } else {
            refs.push(&project.manifest);
        }
    }
    if !replaced {
        refs.push(current);
    }
    refs
}

#[cfg(test)]
mod tests;
