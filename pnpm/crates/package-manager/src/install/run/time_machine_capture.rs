use super::{
    RunExecution,
    workspace::InstallScope,
};
#[cfg(target_os = "macos")]
use std::path::PathBuf;

#[cfg(target_os = "macos")]
pub(super) fn capture_time_machine_exclusions(
    execution: &RunExecution<'_>,
    scope: &InstallScope<'_>,
    exclusions: &mut super::super::time_machine::TimeMachineExclusions,
) {
    let config = execution.install.context.config;
    if execution.install.execution.lockfile_only
        || execution.install.execution.dry_run
        || (!config.macos_backup.exclude_modules_dir && !config.macos_backup.exclude_store_dir)
    {
        return;
    }
    let project_dirs = if config.macos_backup.exclude_modules_dir {
        // A filtered non-hoisted install can follow dependency edges into
        // unselected workspace importers, including edges introduced by
        // package hooks. Capture every workspace root before the install;
        // `apply` keeps only directories the install actually created.
        project_dirs_to_capture(scope)
    } else {
        Vec::new()
    };
    *exclusions = super::super::time_machine::TimeMachineExclusions::capture(
        config,
        execution.install.execution,
        &execution.workspace.dirs.workspace_root,
        &project_dirs,
    );
}

#[cfg(target_os = "macos")]
fn project_dirs_to_capture(scope: &InstallScope<'_>) -> Vec<PathBuf> {
    scope.project_manifests
        .iter()
        .map(|(dir, _)| dir.clone())
        .collect()
}

#[cfg(not(target_os = "macos"))]
pub(super) fn capture_time_machine_exclusions(
    _: &RunExecution<'_>,
    _: &InstallScope<'_>,
    exclusions: &mut super::super::time_machine::TimeMachineExclusions,
) {
    *exclusions = super::super::time_machine::TimeMachineExclusions::empty();
}

#[cfg(all(test, target_os = "macos"))]
#[path = "time_machine_capture/tests.rs"]
mod tests;
