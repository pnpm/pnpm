use super::super::{
    InstallError,
    StateInvalidation,
    modules_state::refuse_drifted_modules_dir,
};
use pnpm_config::{
    Config,
    NodeLinker,
};
use pnpm_lockfile::Lockfile;
use pnpm_modules_yaml::IncludedDependencies;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
};

pub(super) fn is_safe_modules_purge_target(modules_dir: &Path, workspace_root: &Path) -> bool {
    modules_dir != workspace_root && modules_dir.starts_with(workspace_root)
}
/// The modules directory a drifted layout has to be rebuilt from.
pub(super) struct InconsistentModulesDir<'a> {
    pub(super) config: &'a Config,
    pub(super) workspace_root: &'a Path,
    pub(super) modules_manifest: Option<&'a pnpm_modules_yaml::Modules>,
    pub(super) node_linker: NodeLinker,
    pub(super) installs_only: bool,
    pub(super) filtered_install: bool,
    pub(super) invalidation: StateInvalidation<'a>,
}
/// Returns whether the install still treats the tree as inconsistent.
/// `false` when [`refuse_drifted_modules_dir`] accepts the drift, as upstream
/// `checkCompatibility` accepts a sibling `v3` store: the tree is kept, so
/// the install merges into its recorded state.
pub(super) fn purge_inconsistent_modules_dir<ReporterImpl: Reporter>(
    context: &InconsistentModulesDir<'_>,
) -> Result<bool, InstallError> {
    // Only a plain install (upstream `forceNewModules = installsOnly`) of
    // every project purges. A project the install skips is not relinked, and
    // its dependencies live in the purged directory or link into it.
    if !context.installs_only || context.filtered_install {
        refuse_drifted_modules_dir(context.modules_manifest, context.config, context.node_linker)?;
        return Ok(false);
    }
    let (is_safe, target_dir) = purge_target(context.config, context.workspace_root);
    if !is_safe {
        tracing::warn!(
            ?context.config.modules_dir,
            "refusing to remove inconsistent modules directory outside the project root",
        );
        return Ok(true);
    }
    if let Some(target) = target_dir {
        warn_modules_dir_recreated::<ReporterImpl>(context);
        context.invalidation.before_tree_change()?;
        purge_modules_dir_entries(&target, context.config, context.modules_manifest)?;
    }
    Ok(true)
}
/// The reason is the error a mutation would have failed with, without its
/// advice to run `pnpm install`, which is what is happening. A drift that
/// mutations accept, such as a tree linked from the sibling `v3` store, still
/// gets a reason, as a plain install recreates the tree all the same.
fn warn_modules_dir_recreated<ReporterImpl: Reporter>(context: &InconsistentModulesDir<'_>) {
    let reason =
        refuse_drifted_modules_dir(context.modules_manifest, context.config, context.node_linker)
            .err()
            .map(|error| purge_reason(&error))
            .unwrap_or_else(|| {
                "Its recorded layout differs from the current settings.".to_string()
            });
    ReporterImpl::emit(&LogEvent::Pnpm(PnpmLog {
        level: LogLevel::Warn,
        message: format!(
            r#"The modules directory at "{}" has to be recreated. {reason}"#,
            context.config.modules_dir.display(),
        ),
        prefix: context.workspace_root.to_string_lossy().into_owned(),
    }));
}

fn purge_reason(error: &InstallError) -> String {
    let message = error.to_string();
    message
        .strip_suffix(r#" Run "pnpm install" to recreate the modules directory."#)
        .map(str::to_string)
        .unwrap_or_else(|| message.clone())
}
/// The canonicalized directory the purge may sweep, and whether sweeping it is
/// safe at all. Deleting from the validated path closes the
/// time-of-check/time-of-use gap a symlink swap would otherwise open.
pub(super) fn purge_target(config: &Config, workspace_root: &Path) -> (bool, Option<PathBuf>) {
    if !config.modules_dir.exists() {
        return (true, None);
    }
    match (std::fs::canonicalize(&config.modules_dir), std::fs::canonicalize(workspace_root)) {
        (Ok(modules_canon), Ok(root_canon)) => {
            (is_safe_modules_purge_target(&modules_canon, &root_canon), Some(modules_canon))
        }
        _ => (false, None),
    }
}
pub(super) fn purge_modules_dir_entries(
    target: &Path,
    config: &Config,
    modules_manifest: Option<&pnpm_modules_yaml::Modules>,
) -> Result<(), InstallError> {
    let read_error = |error| InstallError::ReadModulesDir { path: target.to_path_buf(), error };
    let entries = match std::fs::read_dir(target) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(read_error(error)),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(read_error(error)),
        };
        purge_modules_entry(&entry, config, modules_manifest)?;
    }
    Ok(())
}
/// A hidden entry pnpm does not own is the user's, and is left alone.
pub(super) fn purge_modules_entry(
    entry: &std::fs::DirEntry,
    config: &Config,
    modules_manifest: Option<&pnpm_modules_yaml::Modules>,
) -> Result<(), InstallError> {
    let file_name = entry.file_name();
    let file_name_str = file_name.to_string_lossy();
    if file_name_str.starts_with('.')
        && !is_pnpm_owned_entry(&file_name_str, config, modules_manifest)
    {
        return Ok(());
    }
    let entry_path = entry.path();
    if let Err(error) = pnpm_fs::remove_dirent(&entry_path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(InstallError::RemoveModulesDir { path: entry_path, error });
    }
    Ok(())
}
pub(super) fn is_pnpm_owned_entry(
    file_name: &str,
    config: &Config,
    modules_manifest: Option<&pnpm_modules_yaml::Modules>,
) -> bool {
    file_name == ".bin"
        || file_name == ".modules.yaml"
        || file_name == pnpm_workspace_state::WORKSPACE_STATE_FILENAME
        || file_name == ".pnpm-workspace-state-v1.json"
        || config.install_state_dir
            .file_name()
            .is_some_and(|name| name == file_name)
        || modules_manifest.is_some_and(|manifest| {
            recorded_virtual_store_name(manifest, config).is_some_and(|name| name == file_name)
        })
}
/// The `node_modules`-relative name the recorded virtual store occupies, when
/// it is inside the modules directory at all.
pub(super) fn recorded_virtual_store_name(
    manifest: &pnpm_modules_yaml::Modules,
    config: &Config,
) -> Option<std::ffi::OsString> {
    let mut recorded = PathBuf::from(&manifest.virtual_store_dir);
    if recorded.is_relative() {
        recorded = config.modules_dir.join(recorded);
    }
    if !recorded.starts_with(&config.modules_dir) {
        return None;
    }
    recorded.file_name().map(std::ffi::OsStr::to_os_string)
}
/// What decides whether direct links excluded by this run have to be pruned.
pub(super) struct ExcludedGroupPrune<'a> {
    pub(crate) eligibility: crate::install::state_options::PruneEligibility,
    pub(crate) tree: crate::install::state_options::ModulesTreeContext<'a>,
    pub(super) invalidation: StateInvalidation<'a>,
    pub(super) modules_manifest: Option<&'a pnpm_modules_yaml::Modules>,
    pub(super) current_lockfile: Option<&'a Lockfile>,
    pub(super) requested_importer_ids: Option<&'a HashSet<String>>,
    pub(super) manifest_links: ManifestLinkProjects<'a>,
}
pub(super) struct ManifestLinkProjects<'a> {
    pub(super) manifests: &'a [(PathBuf, &'a pnpm_package_manifest::PackageManifest)],
    pub(super) workspace_links: Option<crate::WorkspaceLinks<'a>>,
}
/// Remove direct links from dependency groups excluded by this run.
/// Unfiltered installs can use the global `included` value recorded in
/// `.modules.yaml`; filtered installs may retain importers materialized with
/// different group sets, so they conservatively prune every excluded group
/// from only the selected workspace-link closure.
pub(super) fn prune_excluded_direct_deps(
    context: &ExcludedGroupPrune<'_>,
) -> Result<(), InstallError> {
    if context.eligibility.resolve_only
        || context.eligibility.is_inconsistent
        || (context.tree.config.virtual_store_only
            && context.tree.node_linker == NodeLinker::Hoisted)
    {
        return Ok(());
    }
    let Some(modules) = context.modules_manifest else { return Ok(()) };
    if !context.eligibility.filtered_install && modules.included == context.tree.included {
        return Ok(());
    }
    context.invalidation.before_tree_change()?;
    let selected_prune_importer_ids = selected_prune_importer_ids(context);
    let previously_included = previously_included(context, modules);
    if let Some(current) = context.current_lockfile {
        crate::prune_direct_deps_excluded_by_groups(
            current,
            previously_included,
            context.tree.included,
            context.tree.workspace_root,
            context.tree.config,
            selected_prune_importer_ids.as_ref(),
        )
        .map_err(InstallError::PruneDirectDeps)?;
    }
    crate::prune_manifest_link_deps(&crate::PruneManifestLinkDeps {
        modules_dirs: &pnpm_deps_restorer::ImporterModulesDirs::from_config(
            context.tree.config,
            context.tree.workspace_root,
        ),
        project_manifests: context.manifest_links.manifests,
        importers: context.current_lockfile.map(|current| &current.importers),
        workspace_links: context.manifest_links.workspace_links,
        previously_included,
        new_included: context.tree.included,
        prunable_importer_ids: selected_prune_importer_ids.as_ref(),
    })
    .map_err(InstallError::PruneDirectDeps)
}

fn previously_included(
    context: &ExcludedGroupPrune<'_>,
    modules: &pnpm_modules_yaml::Modules,
) -> IncludedDependencies {
    if context.eligibility.filtered_install {
        IncludedDependencies {
            dependencies: true,
            dev_dependencies: true,
            optional_dependencies: true,
        }
    } else {
        modules.included
    }
}

fn selected_prune_importer_ids(context: &ExcludedGroupPrune<'_>) -> Option<HashSet<String>> {
    let requested = context.requested_importer_ids?;
    Some(match context.current_lockfile {
        Some(current) => {
            crate::materialization_closure(
                current,
                context.tree.workspace_root,
                requested,
                &crate::GroupSelection::following_every_edge(context.tree.included),
                &crate::SkippedSnapshots::new(),
            )
            .importer_ids
        }
        None => requested.clone(),
    })
}
