pub(super) use projects::{
    ProjectScriptsInputs,
    build_root_importer_project_manifests_list,
    build_selected_project_manifests_list,
    mutated_project_dirs,
    projects_running_own_scripts,
    selected_manifest_freshness_inputs,
};
pub(crate) use projects::{
    build_project_manifests_list,
    replace_project_manifest,
};
pub(crate) use write::{
    CarriedSettings,
    StateProjects,
    StateWrite,
    recorded_workspace_state,
};

mod projects;

#[cfg(test)]
mod tests;

mod write;

use super::{
    BTreeMap,
    Catalogs,
    Clock,
    Config,
    InstallError,
    NodeLinker,
    PackageManifest,
    Path,
    PathBuf,
    ProjectEntry,
    WorkspaceState,
    manifest_string_field,
};
use crate::{
    install_state::last_validated_timestamp,
    workspace_root::configured_or_discovered_workspace_dir,
};
use pnpm_deps_restorer::ImporterModulesDirs;
use pnpm_reporter::Reporter;
use pnpm_workspace_state::update_workspace_state_in_modules;

/// The installed tree whose policy a workspace-wide prune can establish.
pub struct InstalledWorkspaceState {
    root: PathBuf,
    state: WorkspaceState,
}

impl InstalledWorkspaceState {
    #[must_use]
    pub fn from_project(root: &Path, config: &Config) -> Option<Self> {
        let modules = config.workspace_state_modules_dir(root);
        let state = pnpm_workspace_state::load_workspace_state_in_modules(&modules).ok()??;
        Some(Self { root: root.to_owned(), state })
    }

    pub fn record_pruned_exclusions<Reporter: self::Reporter>(
        self,
        config: &Config,
        pruned: &crate::PrunedInstallExclusions,
    ) {
        let Self { root, mut state } = self;
        let Some(digest) = pruned.lockfiles.get(&root) else { return };
        if pruned.edits.minimum_release_age.is_none()
            && pruned.edits.trust_policy.is_none()
            && pruned.edits.allow_builds.is_none()
            && pruned.edits.permissions.is_none()
        {
            return;
        }
        let modules = config.workspace_state_modules_dir(&root);
        let Ok(Some(published)) = pnpm_workspace_state::load_workspace_state_in_modules(&modules)
        else {
            return;
        };
        if state == published {
            record_pruned_exclusions(&mut state, config, digest, &pruned.edits);
            if state.settings != published.settings {
                update_workspace_state_or_warn::<Reporter>(&root, &state, config);
            }
        }
    }
}

/// A workspace-wide policy edit covers every recorded project only when their
/// validation records all refer to the lockfile used to prune it.
fn record_pruned_exclusions(
    state: &mut WorkspaceState,
    config: &Config,
    digest: &str,
    pruned: &pnpm_workspace_manifest_writer::PrunedExclusions,
) {
    let Some(validation) = &state.validation else { return };
    if validation.lockfile.as_deref() != Some(digest)
        || !validation.lockfiles.is_empty()
        || !state.pnpmfiles.is_empty()
    {
        return;
    }
    for (setting, change, overridden, inherited) in [
        (
            &mut state.settings.minimum_release_age_exclude,
            &pruned.minimum_release_age,
            &config.boot_overrides.minimum_release_age_exclude,
            &config.boot_inherited.minimum_release_age_exclude,
        ),
        (
            &mut state.settings.trust_policy_exclude,
            &pruned.trust_policy,
            &config.boot_overrides.trust_policy_exclude,
            &config.boot_inherited.trust_policy_exclude,
        ),
    ] {
        if let Some(change) = change
            && overridden.is_none()
            && (change.after.is_some() || inherited.is_none())
            && setting.as_ref() == Some(&change.before)
        {
            setting.clone_from(&change.after);
        }
    }
    patch_allow_builds(
        &mut state.settings.allow_builds,
        pruned.allow_builds.as_ref(),
        pruned.permissions.as_ref(),
        config,
    );
    patch_allow_skills(&mut state.settings.allow_skills, pruned.permissions.as_ref(), config);
}

/// Record the decided entries a `permissions.unused: prune` pass removed.
/// The recorded map holds the effective decisions the run was configured
/// with: the file's `allowBuilds` block with the `permissions` decisions
/// laid over it, so an entry `permissions` keeps supplying after the
/// prune stays, and an environment or command-line `allowBuilds`, which
/// replaces the block wholesale, leaves the recorded map untouched. The
/// recorded map holds decisions only, so the placeholder entries the same
/// write may have pruned are no change here. Unlike the exclude lists,
/// `allowBuilds` is not a boot setting, so there is no boot override to
/// preserve.
fn patch_allow_builds(
    setting: &mut Option<std::collections::BTreeMap<String, serde_json::Value>>,
    change: Option<&pnpm_workspace_manifest_writer::PrunedAllowBuilds>,
    permissions: Option<&pnpm_workspace_manifest_writer::PrunedPermissions>,
    config: &Config,
) {
    if change.is_none() && permissions.is_none() {
        return;
    }
    if config.allow_builds_override {
        return;
    }
    let surviving_permissions: std::collections::HashMap<String, bool> = config
        .allow_builds_from_permissions
        .iter()
        .filter(|(name, _)| !permissions.is_some_and(|pruned| pruned.build.contains_key(*name)))
        .map(|(name, allowed)| (name.clone(), *allowed))
        .collect();
    let recorded: std::collections::BTreeMap<String, bool> = setting
        .iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), value.as_bool()?)))
        .collect();
    let (before, after) = match change {
        Some(change) => (
            effective_allow_builds(&change.before, &config.allow_builds_from_permissions),
            effective_allow_builds(
                &change.after.clone().unwrap_or_default(),
                &surviving_permissions,
            ),
        ),
        // The block was not touched; the prune only removed `permissions`
        // entries from the effective map.
        None => {
            let before: std::collections::BTreeMap<String, bool> = config
                .allow_builds
                .iter()
                .map(|(k, v)| (k.clone(), *v))
                .collect();
            let mut after = before.clone();
            if let Some(pruned) = permissions {
                for name in pruned.build.keys() {
                    after.remove(name);
                }
            }
            (before, after)
        }
    };
    if recorded != before {
        return;
    }
    *setting = (!after.is_empty()).then_some(
        after
            .into_iter()
            .map(|(name, allowed)| (name, serde_json::Value::Bool(allowed)))
            .collect(),
    );
}

/// Record the `skills` decisions a `permissions.unused: prune` pass
/// removed, the `allowSkills` counterpart of [`patch_allow_builds`]. The
/// update is refused when the recorded map is not the one the run was
/// configured with.
fn patch_allow_skills(
    setting: &mut Option<std::collections::BTreeMap<String, serde_json::Value>>,
    permissions: Option<&pnpm_workspace_manifest_writer::PrunedPermissions>,
    config: &Config,
) {
    let Some(permissions) = permissions else { return };
    if permissions.skills.is_empty() {
        return;
    }
    let before: std::collections::BTreeMap<String, serde_json::Value> = config
        .allow_skills
        .iter()
        .filter_map(|(name, decision)| {
            serde_json::to_value(decision)
                .ok()
                .map(|value| (name.clone(), value))
        })
        .collect();
    if setting.as_ref() != Some(&before) {
        return;
    }
    let mut after = before;
    for name in permissions.skills.keys() {
        after.remove(name);
    }
    *setting = (!after.is_empty()).then_some(after);
}

/// The decisions a run records for a file holding `allow_builds`: the
/// `permissions` decisions laid over the `allowBuilds` block, the same
/// merge the config loader applies.
fn effective_allow_builds(
    allow_builds: &std::collections::BTreeMap<String, bool>,
    permissions: &std::collections::HashMap<String, bool>,
) -> std::collections::BTreeMap<String, bool> {
    let mut effective = allow_builds.clone();
    effective.extend(
        permissions
            .iter()
            .map(|(name, allowed)| (name.clone(), *allowed)),
    );
    effective
}

/// Persist `.pnpm-workspace-state-v1.json`, warning instead of failing
/// the command when the write is lost.
///
/// The state file is a cache: the next command's content check
/// re-derives everything in it, so a lost write must not fail an
/// install whose `node_modules` and lockfile are already committed
/// ([#14550](https://github.com/pnpm/pnpm/issues/14550)).
pub(crate) fn update_workspace_state_or_warn<Reporter: self::Reporter>(
    workspace_root: &Path,
    state: &WorkspaceState,
    config: &Config,
) {
    let modules_dir = config.workspace_state_modules_dir(workspace_root);
    if let Err(error) = update_workspace_state_in_modules(&modules_dir, state) {
        tracing::warn!(
            target: "pnpm::install",
            ?error,
            "Failed to write the workspace state",
        );
        pnpm_reporter::emit_global_warning::<Reporter>(&format!(
            "Failed to write the workspace state: {error}",
        ));
    }
}

/// Remove the current lockfile and `.pnpm-workspace-state-v1.json`, which
/// vouch for a tree an install has replaced without recording it. The next
/// install then relinks. A lost removal warns, as
/// [`update_workspace_state_or_warn`] does for a lost write, and names the
/// file to delete.
pub(crate) fn forget_installed_state<Reporter: self::Reporter>(
    workspace_root: &Path,
    config: &Config,
) {
    let paths = [
        config.install_state_dir.join(pnpm_lockfile::Lockfile::CURRENT_FILE_NAME),
        workspace_state_path(workspace_root, config),
    ];
    for path in paths {
        if let Err(error) = remove_if_present(&path) {
            pnpm_reporter::emit_global_warning::<Reporter>(&format!(
                "Failed to remove {}, delete it before the next install: {error}",
                path.display(),
            ));
        }
    }
}

/// Removes `.pnpm-workspace-state-v1.json` before a run changes
/// `node_modules`. A run that stops before it records the tree again leaves
/// no state behind, so the next install links the whole tree instead of
/// reporting it up to date. Every pass that changes the tree calls
/// [`Self::before_tree_change`] first; once the file is gone, the call finds
/// nothing to remove.
#[derive(Clone, Copy)]
pub(crate) struct StateInvalidation<'a> {
    pub(crate) workspace_root: &'a Path,
    pub(crate) config: &'a Config,
    /// `false` for a run that changes no tree or does not record the
    /// workspace state.
    pub(crate) enabled: bool,
}

impl StateInvalidation<'_> {
    pub(crate) fn before_tree_change(self) -> Result<(), InstallError> {
        if !self.enabled {
            return Ok(());
        }
        let path = workspace_state_path(self.workspace_root, self.config);
        let Err(error) = remove_if_present(&path) else { return Ok(()) };
        match std::fs::metadata(&path) {
            Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => Ok(()),
            // Readers load only a file, so anything else in its place vouches for nothing.
            Ok(metadata) if !metadata.is_file() => Ok(()),
            _ => Err(InstallError::RemoveWorkspaceState { path, error }),
        }
    }
}

fn workspace_state_path(workspace_root: &Path, config: &Config) -> PathBuf {
    config
        .workspace_state_modules_dir(workspace_root)
        .join(pnpm_workspace_state::WORKSPACE_STATE_FILENAME)
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match pnpm_fs::remove_file_with_retry(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The directory `pnpm-lock.yaml` lives in, which is what importer ids,
/// reporter prefixes and the workspace-state file are all named relative
/// to. A pinned `lockfileDir` wins outright; otherwise dedicated
/// per-project lockfiles (`sharedWorkspaceLockfile: false`) anchor it at
/// the active project rather than the workspace root, mirroring pnpm's
/// `lockfileDir ?? (sharedWorkspaceLockfile ? workspaceDir : projectDir)`.
///
/// Unlike [`Config::lockfile_dir_for`], this also *discovers* the
/// workspace root when the config carries none.
///
/// Every caller that names something by importer id has to derive it the
/// same way the install does, or the two disagree about which importer an
/// entry belongs to.
pub(crate) fn lockfile_root_dir(
    config: &Config,
    manifest_dir: &Path,
) -> Result<PathBuf, pnpm_workspace::FindWorkspaceDirError> {
    if let Some(lockfile_dir) = &config.lockfile_dir {
        return Ok(lockfile_dir.clone());
    }
    if !config.shared_workspace_lockfile {
        return Ok(manifest_dir.to_path_buf());
    }
    Ok(configured_or_discovered_workspace_dir(config, manifest_dir)?
        .unwrap_or_else(|| manifest_dir.to_path_buf()))
}

/// [`lockfile_root_dir`] for a caller that has already resolved the
/// workspace dir, so the ancestor walk is not repeated.
pub(crate) fn lockfile_root_for(
    config: &Config,
    workspace_dir: Option<&Path>,
    manifest_dir: &Path,
) -> PathBuf {
    if let Some(lockfile_dir) = &config.lockfile_dir {
        return lockfile_dir.clone();
    }
    if !config.shared_workspace_lockfile {
        return manifest_dir.to_path_buf();
    }
    workspace_dir.map(Path::to_path_buf).unwrap_or_else(|| manifest_dir.to_path_buf())
}

/// Build the `name → version → WorkspacePackage` lookup the npm
/// resolver consults for `workspace:` specs. Returns `None` when
/// `projects` is `None` (no workspace) so any `workspace:` spec the
/// manifest happens to carry surfaces
/// [`pnpm_resolving_npm_resolver::ResolveFromWorkspaceError::WorkspacePackagesNotLoaded`].
///
/// The map is a name/version index of per-project `WorkspacePackage`
/// entries (`{ rootDir, manifest }`) consumed by the resolver.
/// Projects whose manifest lacks a name are skipped. A missing or null
/// version is indexed as `0.0.0`; malformed non-string versions are skipped.
/// The first project with a given name and version holds the entry; later
/// ones are listed in its
/// [`duplicates`](pnpm_resolving_resolver_base::WorkspacePackage::duplicates).
#[must_use]
pub fn build_workspace_packages_map(
    projects: Option<&[pnpm_workspace::Project]>,
) -> Option<pnpm_resolving_resolver_base::WorkspacePackages> {
    let projects = projects?;
    let mut map: pnpm_resolving_resolver_base::WorkspacePackages =
        std::collections::BTreeMap::new();
    for project in projects {
        insert_workspace_package(
            &mut map,
            &project.root_dir,
            &project.manifest,
            project.dependency_manifest.as_ref().unwrap_or(&project.manifest),
        );
    }
    Some(map)
}

/// [`build_workspace_packages_map`] over `(root_dir, manifest)` pairs, with
/// the projects' dependency manifests (see
/// [`super::dependency_manifests_by_dir`]) in place of their importer
/// manifests where they have one.
pub(crate) fn build_workspace_packages_map_from_manifests(
    projects: &[(PathBuf, &PackageManifest)],
    dependency_manifests: Option<&super::ProjectManifestsByDir<'_>>,
) -> pnpm_resolving_resolver_base::WorkspacePackages {
    let mut map = std::collections::BTreeMap::new();
    for (root_dir, manifest) in projects {
        let dependency_manifest = dependency_manifests
            .and_then(|by_dir| {
                by_dir
                    .get(&pnpm_fs::lexical_normalize(root_dir))
                    .copied()
            })
            .unwrap_or(manifest);
        insert_workspace_package(&mut map, root_dir, manifest, dependency_manifest);
    }
    map
}

pub(crate) fn workspace_packages_for_freshness(
    config: &Config,
    is_workspace_install: bool,
    projects: &[(PathBuf, &PackageManifest)],
    dependency_manifests: Option<&super::ProjectManifestsByDir<'_>>,
) -> Option<pnpm_resolving_resolver_base::WorkspacePackages> {
    (is_workspace_install
        && config.exclude_links_from_lockfile
        && config.link_workspace_packages.enabled_at_depth(0))
    .then(|| build_workspace_packages_map_from_manifests(projects, dependency_manifests))
}

#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "the root dir is copied only for a manifest with a name and a string version, and callers borrow it from the project list"
    )
)]
fn insert_workspace_package(
    map: &mut pnpm_resolving_resolver_base::WorkspacePackages,
    root_dir: &Path,
    identity_manifest: &PackageManifest,
    dependency_manifest: &PackageManifest,
) {
    let Some(name) = manifest_string_field(identity_manifest, "name") else { return };
    let version = match identity_manifest.value().get("version") {
        None => "0.0.0".to_string(),
        Some(value) if value.is_null() => "0.0.0".to_string(),
        Some(value) => {
            let Some(version) = value.as_str() else { return };
            version.to_string()
        }
    };
    let package = pnpm_resolving_resolver_base::WorkspacePackage {
        root_dir: root_dir.to_path_buf(),
        manifest: dependency_manifest.value().clone(),
        duplicates: Vec::new(),
    };
    match map
        .entry(name)
        .or_default()
        .entry(version)
    {
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(package);
        }
        std::collections::btree_map::Entry::Occupied(mut entry) => {
            entry.get_mut().duplicates.push(package);
        }
    }
}

/// Build the `projects` map for [`WorkspaceState`] from the
/// in-memory `(root_dir, manifest)` list the caller already
/// assembled.
///
/// Pure in-memory: no file I/O, no read-failure warnings, no lockfile
/// or importer traversal. Every project (root and siblings alike)
/// reuses the [`PackageManifest`] reference already loaded for the
/// install dispatch.
pub(super) fn build_projects_map(
    project_manifests: &[(std::path::PathBuf, &PackageManifest)],
) -> BTreeMap<String, ProjectEntry> {
    project_manifests
        .iter()
        .map(|(project_dir, manifest)| {
            let entry = ProjectEntry {
                name: manifest_string_field(manifest, "name"),
                version: manifest_string_field(manifest, "version"),
                has_modules_dir: false,
            };
            (project_dir.to_string_lossy().into_owned(), entry)
        })
        .collect()
}

/// Assemble workspace state from the settings established by the run.
pub(crate) fn build_workspace_state<Sys: Clock>(
    workspace_root: &Path,
    config: &Config,
    node_linker: NodeLinker,
    settings: pnpm_workspace_state::WorkspaceStateSettings,
    project_manifests: crate::DeclaredManifests<'_>,
    filesystem_now_ms: Option<i64>,
) -> WorkspaceState {
    let project_manifests = project_manifests.as_slice();
    let mut state = WorkspaceState {
        last_validated_timestamp: last_validated_timestamp::<Sys>(
            workspace_root,
            config,
            project_manifests,
            filesystem_now_ms,
        ),
        projects: build_projects_map(project_manifests),
        pnpmfiles: crate::install_state::current_pnpmfiles(workspace_root, config),
        filtered_install: false,
        config_dependencies: config.config_dependencies.clone(),
        validation: None,
        settings,
    };
    if node_linker == NodeLinker::Hoisted {
        record_hoisted_modules_dirs(
            &mut state.projects,
            project_manifests,
            &ImporterModulesDirs::from_config(config, workspace_root),
        );
    }
    state
}

/// Whether every `packages:` key of `lockfile` is the one the declared
/// registry prefixes call for, so the state may record them. A missing
/// lockfile verifies nothing.
pub(crate) fn registry_keys_current(
    config: &Config,
    lockfile: Option<&pnpm_lockfile::Lockfile>,
) -> bool {
    lockfile.is_some_and(|lockfile| {
        pnpm_lockfile::check_lockfile_registry_keys(lockfile, &config.registry_context()).is_ok()
    })
}

/// The `autoDedupe` an install records in the workspace state.
///
/// When [`Config::lockfile_records_resolution_settings`], the lockfile records
/// `autoDedupe` and its freshness check holds that value to the config, so
/// every install that kept the lockfile records the config's value.
/// Otherwise only a resolving install establishes the dedupe baseline, and
/// `established` is what this write knows of it.
pub(crate) fn recorded_auto_dedupe(config: &Config, established: Option<bool>) -> Option<bool> {
    if config.lockfile && config.lockfile_records_resolution_settings() {
        return config.auto_dedupe.then_some(true);
    }
    established
}

/// Set [`ProjectEntry::has_modules_dir`] for each project the hoisted
/// install left with its own modules directory.
fn record_hoisted_modules_dirs(
    projects: &mut BTreeMap<String, ProjectEntry>,
    project_manifests: &[(PathBuf, &PackageManifest)],
    modules_dirs: &ImporterModulesDirs,
) {
    for (root_dir, _) in project_manifests {
        if let Some(entry) = projects.get_mut(&*root_dir.to_string_lossy()) {
            entry.has_modules_dir = modules_dirs.of(root_dir).is_dir();
        }
    }
}
