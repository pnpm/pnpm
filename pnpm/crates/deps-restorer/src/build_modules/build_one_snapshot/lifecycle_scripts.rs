//! Running a package's lifecycle scripts in each of its copies.

use super::{
    super::{
        BuildModulesError,
        RebuildOptions,
        bin_dirs_in_all_parent_dirs,
    },
    BuildOneSnapshot,
    dependency_bins,
    linked_copies,
};
use pnpm_executor::{
    RunPostinstallHooks,
    run_postinstall_hooks,
};
use pnpm_lockfile::PackageKey;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    Reporter,
    SkippedOptionalDependencyLog,
    SkippedOptionalPackage,
    SkippedOptionalReason,
};
use std::path::{
    Path,
    PathBuf,
};

/// The package whose lifecycle scripts a build runs.
pub(super) struct ScriptRun<'a> {
    pub should_run_scripts: bool,
    pub optional: bool,
    pub name: &'a str,
    pub version: &'a str,
}

/// Runs the build scripts in every copy of the package, `pkg_dir` first, as
/// pnpm builds each node of the hoisted graph. A version conflict nests a
/// copy under each project that needs it, and a copy left unbuilt lacks what
/// the scripts generate. Only `pkg_dir` seeds the side-effects cache.
pub(super) fn run_scripts_in_every_copy<Reporter: self::Reporter>(
    context: &BuildOneSnapshot<'_>,
    snapshot_key: &PackageKey,
    pkg_dir: &Path,
    run: &ScriptRun<'_>,
) -> Result<Option<bool>, BuildModulesError> {
    if !run.should_run_scripts {
        return Ok(Some(false));
    }
    dependency_bins::refresh(context, snapshot_key)?;
    dependency_bins::record_mutation(context, snapshot_key)?;
    let other_copies = context
        .pkg_roots()
        .all(snapshot_key)
        .into_iter()
        .filter(|dir| dir != pkg_dir)
        .filter(|dir| dir.exists());
    let mut has_side_effects = false;
    for dir in std::iter::once(pkg_dir.to_path_buf()).chain(other_copies) {
        let extra_bin_paths = snapshot_extra_bin_paths(context, &dir);
        let Some(ran) =
            run_snapshot_scripts::<Reporter>(context, snapshot_key, &dir, &extra_bin_paths, run)?
        else {
            return Ok(None);
        };
        has_side_effects |= ran;
    }
    Ok(Some(has_side_effects))
}

/// Whether the lifecycle scripts left side effects behind. `None` means an
/// optional dependency's build failed and the snapshot is skipped.
fn run_snapshot_scripts<Reporter: self::Reporter>(
    context: &BuildOneSnapshot<'_>,
    snapshot_key: &PackageKey,
    pkg_dir: &Path,
    extra_bin_paths: &[PathBuf],
    run: &ScriptRun<'_>,
) -> Result<Option<bool>, BuildModulesError> {
    let result = prepare_build_files(context, snapshot_key, pkg_dir)
        .and_then(|()| {
            run_candidate_hooks::<Reporter>(
                context,
                snapshot_key,
                pkg_dir,
                extra_bin_paths,
                run.optional,
            )
            .map_err(BuildModulesError::LifecycleScript)
        });
    match result {
        Ok(ran) => Ok(Some(ran)),
        Err(err) => {
            if !run.optional || context.rebuild.is_some_and(RebuildOptions::rebuilds_edited_files) {
                return Err(err);
            }
            linked_copies::discard_after_build_failure(context, snapshot_key, &err)?;
            Reporter::emit(&LogEvent::SkippedOptionalDependency(SkippedOptionalDependencyLog {
                level: LogLevel::Debug,
                details: Some(err.to_string()),
                package: SkippedOptionalPackage::Installed {
                    id: pkg_dir.to_string_lossy().into_owned(),
                    name: run.name.to_string(),
                    version: run.version.to_string(),
                },
                parents: None,
                prefix: context.directories.lockfile_dir.to_string_lossy().into_owned(),
                reason: SkippedOptionalReason::BuildFailure,
            }));
            Ok(None)
        }
    }
}

fn prepare_build_files(
    context: &BuildOneSnapshot<'_>,
    snapshot_key: &PackageKey,
    pkg_dir: &Path,
) -> Result<(), BuildModulesError> {
    let layout = context.directories.layout;
    let error =
        |source| BuildModulesError::PrepareBuildFiles { path: pkg_dir.to_path_buf(), source };
    if !builds_in_project_slots(context)
        || !crate::shared_slot_files::is_marked(layout, snapshot_key).map_err(error)?
    {
        return Ok(());
    }
    pnpm_fs::detach_external_hardlinks(layout.package_store_dir(), pkg_dir).map_err(error)
}

/// Whether `context` builds packages in project-local virtual store slots.
pub(super) fn builds_in_project_slots(context: &BuildOneSnapshot<'_>) -> bool {
    context.directories.pkg_roots_by_key.is_none()
        && !context.directories.layout.enable_global_virtual_store()
}

/// Record that the project-local slot of `snapshot_key` holds its patch.
pub(super) fn record_patched(
    context: &BuildOneSnapshot<'_>,
    snapshot_key: &PackageKey,
) -> Result<(), BuildModulesError> {
    if !builds_in_project_slots(context) {
        return Ok(());
    }
    let layout = context.directories.layout;
    crate::slot_marker::SlotMarker::Unpatched
        .clear(layout, snapshot_key)
        .map_err(|source| BuildModulesError::RecordPatched {
            path: layout.slot_dir(snapshot_key),
            source,
        })
}

/// Mark a slot that a side-effects cache restore may fill with shared files.
pub(super) fn mark_restored_slot(
    context: &BuildOneSnapshot<'_>,
    snapshot_key: &PackageKey,
    pkg_dir: &Path,
) -> Result<(), BuildModulesError> {
    if !builds_in_project_slots(context) {
        return Ok(());
    }
    crate::shared_slot_files::mark_for_import(
        context.directories.layout,
        snapshot_key,
        context.directories.import_method,
    )
    .map_err(|source| BuildModulesError::MarkSharedFiles { path: pkg_dir.to_path_buf(), source })
}

pub(super) fn run_candidate_hooks<Reporter: self::Reporter>(
    context: &BuildOneSnapshot<'_>,
    snapshot_key: &PackageKey,
    pkg_dir: &Path,
    extra_bin_paths: &[PathBuf],
    optional: bool,
) -> Result<bool, pnpm_executor::LifecycleScriptError> {
    run_postinstall_hooks::<Reporter>(&RunPostinstallHooks {
        environment: pnpm_executor::ScriptEnvironment {
            init_cwd: context.directories.lockfile_dir,
            node_execpath: None,
            npm_execpath: None,
            node_gyp_path: pnpm_executor::bundled_node_gyp_entry(),
            user_agent: Some(context.scripts.user_agent),
            extra_env: context.scripts.extra_env,
        },
        execution: pnpm_executor::ScriptExecutionOptions {
            extra_bin_paths,
            node_gyp_bin: pnpm_executor::bundled_node_gyp_bin(),
            shell: context.scripts.shell,
            shell_emulator: context.scripts.shell_emulator,
            wd_bin_dir: None,
        },
        dep_path: &snapshot_key.to_string(),
        pkg_root: pkg_dir,
        root_modules_dir: context.directories.modules_dir,

        unsafe_perm: context.scripts.unsafe_perm,

        optional,
    })
}

/// The directories a snapshot's build scripts get on `PATH` besides the ones
/// the executor derives from `pkg_dir`. Hoisted gathers every ancestor's
/// `node_modules/.bin` up to `lockfile_dir`, so a script at a nested hoisted
/// location can resolve bins added by parents. Both linkers then add the
/// pinned runtime's `node`.
pub(super) fn snapshot_extra_bin_paths(
    context: &BuildOneSnapshot<'_>,
    pkg_dir: &Path,
) -> Vec<PathBuf> {
    let mut extra_bin_paths = if context.directories.gather_ancestor_bin_paths {
        bin_dirs_in_all_parent_dirs(pkg_dir.to_path_buf(), context.directories.lockfile_dir)
    } else {
        Vec::new()
    };
    extra_bin_paths.extend_from_slice(context.project_bin_dirs);
    extra_bin_paths
}
