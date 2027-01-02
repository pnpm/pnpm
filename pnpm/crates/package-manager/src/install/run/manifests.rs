use super::super::{
    InstallError,
    SharedDevPreinstall,
    lifecycle::run_root_hook,
    workspace_state::{
        ProjectScriptsInputs,
        projects_running_own_scripts,
        selected_manifest_freshness_inputs,
    },
};
use crate::{
    ProjectMutation,
    install::state_options::ProjectScriptSelection,
};
use pnpm_config::Config;
use pnpm_executor::DEV_PREINSTALL_STAGE;
use pnpm_lockfile::{
    Lockfile,
    ProjectSnapshot,
};
use pnpm_package_manifest::{
    PackageManifest,
    has_injected_markers,
    remove_injected_markers,
};
use pnpm_reporter::{
    Reporter,
    SilentReporter,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// The project manifests as `packageExtensions`, the pnpmfile's
/// `readPackage`, and the removal of ignored `injected` markers rewrote
/// them. An empty layer means the layer below it
/// stands.
#[derive(Default)]
pub(crate) struct HookedManifests {
    extended: Vec<(PathBuf, PackageManifest)>,
    hooked: Vec<(PathBuf, PackageManifest)>,
    unmarked: Vec<(PathBuf, PackageManifest)>,
}
impl HookedManifests {
    // The optimistic repeat-install gate runs before this and hooks only
    // the manifests that changed since the last install.
    // `packageExtensions` runs ahead of the pnpmfile's `readPackage`,
    // the order the resolver applies them in. The freshness gates below
    // compare against these, because the lockfile they check was written
    // from the extended manifests too, a peer an extension injects into
    // a workspace project is auto-installed and recorded, so a check that
    // read the file on disk would see it as a dependency that vanished.
    pub(super) async fn hook<Reporter: self::Reporter>(
        config: &Config,
        workspace_root: &Path,
        declared: &[(PathBuf, &PackageManifest)],
        pnpmfile_hook: Option<&Arc<dyn pnpm_hooks::PnpmfileHooks>>,
        pre_hooked_paths: &HashSet<PathBuf>,
    ) -> Result<Self, InstallError> {
        let extended = extend_project_manifests(config, declared)?;
        let extended_view = manifests_view(declared, &extended);
        let read_package_log = pnpmfile_hook.map(|_| {
            crate::install_with_fresh_lockfile::hook_log_fn::<Reporter>(
                workspace_root,
                "readPackage",
            )
        });
        let every_project_manifest_is_pre_hooked = extended_view
            .iter()
            .all(|(_, manifest)| pre_hooked_paths.contains(manifest.path()));
        let hooked = hook_project_manifests(
            (pnpmfile_hook, read_package_log.as_ref()),
            &extended_view,
            pre_hooked_paths,
            every_project_manifest_is_pre_hooked,
        )
        .await?;
        let unmarked = if config.ignore_injected_markers {
            without_injected_markers(&manifests_view(&extended_view, &hooked))
        } else {
            Vec::new()
        };
        drop(extended_view);
        Ok(Self { extended, hooked, unmarked })
    }

    pub(super) fn view<'v>(
        &'v self,
        declared: &'v [(PathBuf, &'v PackageManifest)],
    ) -> std::borrow::Cow<'v, [(PathBuf, &'v PackageManifest)]> {
        let rewritten = [&self.unmarked, &self.hooked]
            .into_iter()
            .find(|layer| !layer.is_empty())
            .unwrap_or(&self.extended);
        manifests_view(declared, rewritten)
    }
}

/// `manifests` without their `injected` markers. Empty when none has one.
fn without_injected_markers(
    manifests: &[(PathBuf, &PackageManifest)],
) -> Vec<(PathBuf, PackageManifest)> {
    if !manifests.iter().any(|(_, manifest)| has_injected_markers(manifest.value())) {
        return Vec::new();
    }
    manifests
        .iter()
        .map(|(project_dir, manifest)| {
            let mut unmarked = (*manifest).clone();
            remove_injected_markers(unmarked.value_mut());
            (project_dir.clone(), unmarked)
        })
        .collect()
}

/// Take the dependencies that only a branch merge added, and `projects` do
/// not declare, out of a deploy's source lockfile. `None` when there are none.
///
/// Silent, because the deploy's install reports the `readPackage` hook's logs.
pub async fn reconcile_deploy_lockfile(
    config: &Config,
    lockfile_dir: &Path,
    lockfile: &Lockfile,
    pre_merge_importers: &HashMap<String, ProjectSnapshot>,
    projects: &[(PathBuf, &PackageManifest)],
    hooks: Option<&Arc<dyn pnpm_hooks::PnpmfileHooks>>,
) -> Result<Option<Lockfile>, InstallError> {
    let manifests = HookedManifests::hook::<SilentReporter>(
        config,
        lockfile_dir,
        projects,
        hooks,
        &HashSet::new(),
    )
    .await?;
    let inputs = manifest_freshness_inputs(lockfile_dir, &manifests.view(projects), None);
    Ok(crate::prune_merged_branch_lockfile::prune_merged_branch_lockfile(
        lockfile,
        pre_merge_importers,
        &inputs,
        config.auto_install_peers,
    ))
}

/// The pnpmfile whose checksum the freshness gates compare against a
/// lockfile's `pnpmfileChecksum`, resolved the way the install that records
/// one resolves it. Building the handle costs a `stat`; the Node worker only
/// starts if a gate has to ask whether the pnpmfile exports hooks.
pub(super) fn resolve_pnpmfile_hook(
    config: &Config,
    workspace_root: &Path,
    override_hook: Option<Arc<dyn pnpm_hooks::PnpmfileHooks>>,
) -> Result<Option<Arc<dyn pnpm_hooks::PnpmfileHooks>>, InstallError> {
    if let Some(hook) = override_hook {
        return Ok(Some(hook));
    }
    if config.ignore_pnpmfile {
        return Ok(None);
    }
    crate::load_install_pnpmfiles(config, workspace_root).map_err(InstallError::MissingPnpmfile)
}
/// Borrow the rewritten manifests when a pass produced any, keeping the
/// caller's own list otherwise.
pub(super) fn manifests_view<'v>(
    declared: &'v [(PathBuf, &'v PackageManifest)],
    rewritten: &'v [(PathBuf, PackageManifest)],
) -> std::borrow::Cow<'v, [(PathBuf, &'v PackageManifest)]> {
    if rewritten.is_empty() {
        return std::borrow::Cow::Borrowed(declared);
    }
    std::borrow::Cow::Owned(
        rewritten
            .iter()
            .map(|(project_dir, manifest)| (project_dir.clone(), manifest))
            .collect(),
    )
}
/// pnpm's `getContext` runs `readPackage` over every project manifest before
/// anything reads it, so a hook that rewrites a project's own specifier steers
/// the resolution, the freshness gates, and the importer entries the lockfile
/// records alike. Empty when no hook applies or every manifest was hooked
/// already.
pub(super) async fn hook_project_manifests(
    hook: (Option<&Arc<dyn pnpm_hooks::PnpmfileHooks>>, Option<&pnpm_hooks::HookLogFn>),
    project_manifests: &[(PathBuf, &PackageManifest)],
    pre_hooked_paths: &HashSet<PathBuf>,
    every_manifest_is_pre_hooked: bool,
) -> Result<Vec<(PathBuf, PackageManifest)>, InstallError> {
    let (Some(hook), Some(log)) = hook else { return Ok(Vec::new()) };
    if every_manifest_is_pre_hooked {
        return Ok(Vec::new());
    }
    futures_util::future::try_join_all(
        project_manifests
            .iter()
            .map(|(project_dir, manifest)| {
                let ctx = pnpm_hooks::HookContext { log: Arc::clone(log), dir: None };
                let pre_hooked = pre_hooked_paths.contains(manifest.path());
                async move { hook_one_manifest(hook, ctx, project_dir, manifest, pre_hooked).await }
            }),
    )
    .await
}
pub(crate) async fn hook_one_manifest(
    hook: &Arc<dyn pnpm_hooks::PnpmfileHooks>,
    ctx: pnpm_hooks::HookContext,
    project_dir: &Path,
    manifest: &PackageManifest,
    pre_hooked: bool,
) -> Result<(PathBuf, PackageManifest), InstallError> {
    if pre_hooked {
        return Ok((project_dir.to_path_buf(), manifest.clone()));
    }
    let value = hook
        .read_package(manifest.value().clone(), ctx)
        .await
        .map_err(InstallError::from)?;
    let mut hooked = manifest.clone();
    *hooked.value_mut() = (*value).clone();
    Ok((project_dir.to_path_buf(), hooked))
}
/// The `(importer_id, manifest)` pairs the freshness gates compare the
/// lockfile against.
pub(super) fn manifest_freshness_inputs<'a>(
    workspace_root: &Path,
    project_manifests: &[(PathBuf, &'a PackageManifest)],
    selection: Option<&crate::WorkspaceInstallSelection<'_>>,
) -> Vec<(String, &'a PackageManifest)> {
    let Some(selection) = selection else {
        return project_manifests
            .iter()
            .map(|(project_dir, manifest)| {
                (pnpm_workspace::importer_id_from_root_dir(workspace_root, project_dir), *manifest)
            })
            .collect();
    };
    selected_manifest_freshness_inputs(workspace_root, project_manifests, selection.install.dirs)
}
/// What decides whether the root project's pre-resolution hooks,
/// `pnpm:devPreinstall` and `preinstall`, run.
pub(super) struct RootHooksScope<'a> {
    pub(super) config: &'a Config,
    pub(super) workspace_root: &'a Path,
    pub(super) project_manifests: &'a [(PathBuf, &'a PackageManifest)],
    pub(super) resolve_only: bool,
    pub(super) ignore_manifest_check: bool,
    /// What decides whether the root fires its own scripts after linking.
    pub(super) scripts: ProjectScriptSelection<'a, 'a>,
    /// Set for a per-project install of a workspace whose projects keep their
    /// own lockfiles. Such an install runs the workspace root's
    /// `pnpm:devPreinstall` through it instead of its own project's.
    pub(super) dedicated_dev_preinstall: Option<&'a SharedDevPreinstall>,
}
/// Run the root project's pre-resolution hooks. Returns whether its
/// `preinstall` is taken care of, so the run after linking starts the
/// root at `install`.
///
/// pnpm reads `pnpm:devPreinstall` off the root project's in-memory
/// manifest and only shells out when it is defined. Falling back to the
/// executor's own read covers a root that isn't among the importers, as a
/// filtered install's is not, pnpm's `safeReadProjectManifestOnly`
/// fallback.
///
/// The root's `preinstall` runs here too, ahead of resolution, when the
/// run would fire the root's own lifecycle scripts after linking (the
/// mutated-importer rule of [`projects_running_own_scripts`]). Unlike
/// `pnpm:devPreinstall` it is not gated on `ignore_manifest_check`. A
/// `virtualStoreOnly` install links no project, so it runs no project
/// script at all.
pub(super) fn run_root_hooks<Reporter: self::Reporter>(
    scope: &RootHooksScope<'_>,
) -> Result<bool, InstallError> {
    if scope.config.ignore_scripts
        || scope.resolve_only
        || scope.scripts.rebuild.is_some()
    {
        return Ok(false);
    }
    let normalized_root = pnpm_fs::lexical_normalize(scope.workspace_root);
    let root_manifest = scope.project_manifests
        .iter()
        .find(|(project_dir, _)| pnpm_fs::lexical_normalize(project_dir) == normalized_root)
        .map(|(_, manifest)| *manifest);
    let root_defines = |stage: &str| {
        root_manifest.is_none_or(|manifest| matches!(manifest.script(stage, true), Ok(Some(_))))
    };
    run_dev_preinstall_if_needed::<Reporter>(scope, &root_defines)?;
    if !root_runs_preinstall(scope, &normalized_root) {
        return Ok(false);
    }
    if root_defines("preinstall") {
        run_root_hook(
            scope.config,
            scope.workspace_root,
            pnpm_executor::run_root_preinstall_hook::<Reporter>,
        )?;
    }
    Ok(true)
}

fn run_dev_preinstall_if_needed<Reporter: self::Reporter>(
    scope: &RootHooksScope<'_>,
    root_defines: &impl Fn(&str) -> bool,
) -> Result<(), InstallError> {
    if !scope.scripts.include_dev || scope.ignore_manifest_check {
        return Ok(());
    }
    let run_at = |config: &Config, root: &Path| {
        run_root_hook(config, root, pnpm_executor::run_dev_preinstall_hook::<Reporter>)
    };
    match scope.dedicated_dev_preinstall {
        Some(shared) => pnpm_deps_restorer::block_in_place_if_multi_thread(|| {
            shared.run_once(|| {
                let root = scope.config.workspace_dir.as_deref().unwrap_or(scope.workspace_root);
                // The install's config is anchored at its own project, which
                // may be a member. The hook needs the root's modules dir.
                let mut root_config = scope.config.clone();
                root_config.anchor_lockfile_paths(root);
                run_at(&root_config, root)
            })
        }),
        None if root_defines(DEV_PREINSTALL_STAGE) => {
            run_at(scope.config, scope.workspace_root).map(drop)
        }
        None => Ok(()),
    }
}
/// Whether the root project's `preinstall` is this run's to fire: a
/// removal runs the uninstall stages only, and `virtual_store_only` links
/// no project.
fn root_runs_preinstall(scope: &RootHooksScope<'_>, normalized_root: &Path) -> bool {
    !scope.config.virtual_store_only
        && scope.scripts.mutation != ProjectMutation::UninstallSome
        && root_runs_own_scripts(scope, normalized_root)
}
/// Whether the root project is among the projects whose own lifecycle
/// scripts this run fires: the projects the selection installs, or every
/// project when there is none, stand in for the set the run materializes.
fn root_runs_own_scripts(scope: &RootHooksScope<'_>, normalized_root: &Path) -> bool {
    let materialized_project_manifests =
        installed_project_manifests(scope.project_manifests, scope.scripts.workspace);
    projects_running_own_scripts(&ProjectScriptsInputs {
        mutation: scope.scripts.mutation,
        workspace_root: scope.workspace_root,
        active_project_dir: scope.scripts.manifest_dir,
        selected_dirs: scope.scripts.workspace.map(|selection| selection.selected_dirs),
        edited_dirs: scope.scripts.workspace.and_then(|selection| selection.edited_dirs),
        project_manifests: scope.project_manifests,
        materialized_project_manifests: &materialized_project_manifests,
    })
    .iter()
    .any(|(project_dir, _)| pnpm_fs::lexical_normalize(project_dir) == normalized_root)
}
/// The projects the selection installs, or every project when there is none.
pub(super) fn installed_project_manifests<'manifest>(
    project_manifests: &[(PathBuf, &'manifest PackageManifest)],
    selection: Option<&crate::WorkspaceInstallSelection<'_>>,
) -> Vec<(PathBuf, &'manifest PackageManifest)> {
    let Some(selection) = selection else { return project_manifests.to_vec() };
    let install_dirs = selection.install.dirs
        .iter()
        .map(|dir| pnpm_fs::lexical_normalize(dir))
        .collect::<HashSet<_>>();
    project_manifests
        .iter()
        .filter(|(project_dir, _)| install_dirs.contains(&pnpm_fs::lexical_normalize(project_dir)))
        .cloned()
        .collect()
}
/// `project_manifests` with the user's `packageExtensions` applied, matching
/// what the resolver hands the rest of the install. pnpm's built-in
/// compatibility set only extends dependency manifests, never a project's.
///
/// Empty when no extension applies, so the caller keeps using the manifests
/// it read from disk rather than a set of identical clones.
pub(super) fn extend_project_manifests(
    config: &Config,
    project_manifests: &[(PathBuf, &PackageManifest)],
) -> Result<Vec<(PathBuf, PackageManifest)>, InstallError> {
    let Some(extensions) = config.package_extensions.as_ref() else { return Ok(Vec::new()) };
    let extender = crate::PackageExtender::new(extensions)
        .map_err(InstallError::InvalidPackageExtensionSelector)?;
    // A workspace project is rarely named by an extension, so this usually
    // finds nothing and the caller keeps the manifests it read from disk.
    if !project_manifests
        .iter()
        .any(|(_, manifest)| extender.matches(manifest.value()))
    {
        return Ok(Vec::new());
    }
    Ok(project_manifests
        .iter()
        .map(|(project_dir, manifest)| {
            let mut extended = (*manifest).clone();
            extender.apply(extended.value_mut());
            (project_dir.clone(), extended)
        })
        .collect())
}
