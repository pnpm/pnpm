//! Pre-install fast path: when nothing has changed since the last
//! install, skip the entire pipeline.
//!
//! The install logs "Already up to date" when nothing has changed,
//! before any of the install setup runs. The check compares the content
//! digests [`validation`] recorded in
//! `<workspace_root>/node_modules/.pnpm-workspace-state-v1.json` with the
//! manifests and the lockfile, without parsing the lockfile or touching the
//! verifier cache or resolver state while every project is still proven
//! installed. A lockfile modified after the last validation is scanned with
//! a bounded buffer for merge conflict markers before the shortcut may
//! continue.

pub(crate) mod conflict_markers;
pub(crate) mod deps_status;
pub(crate) mod freshness;
pub(crate) mod manifest_agreement;
pub(crate) use conflict_markers::{
    LockfileConflictCheckFailure,
    first_lockfile_requiring_conflict_safe_install,
};
pub use deps_status::{
    RunDepsStatus,
    check_deps_status_before_run,
};
pub(crate) use manifest_agreement::{
    ManifestStat,
    held_projects_match_lockfile,
    require_recorded_registry_routes,
};
pub(crate) use modules_dirs::project_id;
pub use up_to_date::{
    GateWorkspace,
    UpToDateFastPathCheck,
    UpToDateWorkspace,
    check_deps_status_before_run_at,
    deps_install_root,
    install_already_up_to_date,
    install_already_up_to_date_from_records,
    install_already_up_to_date_per_project,
};

use crate::install_state::{
    Decision,
    InstallInputs,
    LocalFileDependencyStatus,
    OptimisticRepeatInstallCheck,
    Scope,
    catalogs_cache_matches,
    current_pnpmfiles,
    file_mtime,
    file_mtime_from_metadata,
    filesystem_now_ms_in_modules,
    first_setting_drift,
    has_local_file_override,
    has_local_file_package_extension,
    local_file_dependency_status,
    local_file_deps,
    lockfile_modified_since,
    manifest_has_required_peers,
    manifest_has_runtime_deps,
    materialized_shape_matches,
    modified_at_or_after,
    recorded_elsewhere,
    records_registry_keys_of,
    settings::ComparedRegistryRoutes,
    validation,
};

mod current_lockfile;
mod modules_dirs;
mod project_structure;
mod relocation;
mod settle;
mod up_to_date;
use freshness::{
    Gate,
    GatePolicy,
    MissingWantedLockfile,
    NewerPatch,
    RecordedGroups,
    Stale,
};
use modules_dirs::{
    SelectedReach,
    direct_dependency_link_dangling,
    first_project_missing_modules_dir,
    first_selected_project_missing_modules_dir,
    reached_project_dirs,
};
use project_structure::project_structure_matches;
use settle::{
    current_lockfile_file_has_content,
    wanted_lockfile_file_has_content,
};

use std::{
    collections::HashSet,
    fs,
    io::{
        ErrorKind,
        Read,
    },
    path::{
        Path,
        PathBuf,
    },
};

use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_config::{
    Config,
    LinkWorkspacePackages,
    NodeLinker,
};
use pnpm_lockfile::{
    ImporterDepVersion,
    Lockfile,
    ProjectSnapshot,
};
use pnpm_modules_yaml::Host;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_workspace_state::{
    WorkspaceState,
    load_workspace_state,
};

/// Run the workspace-state freshness fast path. Returns
/// [`Decision::UpToDate`] when the install can short-circuit.
///
/// Always returns `Decision::Skipped` when
/// `config.optimistic_repeat_install` is `false`.
#[must_use]
pub fn check_optimistic_repeat_install(check: &OptimisticRepeatInstallCheck<'_>) -> Decision {
    check_optimistic_repeat_install_in(check, Scope::Workspace)
}

/// [`check_optimistic_repeat_install`] for an install covering `scope`.
pub(crate) fn check_optimistic_repeat_install_in(
    check: &OptimisticRepeatInstallCheck<'_>,
    scope: Scope<'_>,
) -> Decision {
    if let Some(reason) = config_blocks_fast_path(check.config) {
        return Decision::Skipped { reason };
    }
    // No workspace state means no previous install has completed
    // (or the file was deleted); there's no `lastValidatedTimestamp`
    // to compare against.
    let Ok(Some(state)) = load_workspace_state(check.workspace_root) else {
        return Decision::Skipped { reason: "no workspace state on disk" };
    };
    check_optimistic_repeat_install_with_state(check, &state, scope)
}

pub(crate) fn check_optimistic_repeat_install_with_state(
    check: &OptimisticRepeatInstallCheck<'_>,
    state: &WorkspaceState,
    scope: Scope<'_>,
) -> Decision {
    let relocated = relocation::relocated_state(
        state,
        check.workspace_root,
        check.project_manifests.as_slice(),
        check.config,
        check.catalogs,
    );
    let moved = relocated.is_some();
    let state = relocated.as_ref().unwrap_or(state);
    let policy = GatePolicy {
        gate: Gate::Install,
        ignored_settings: &[],
        registry_routes: if selected_routes_resolved(check, state, scope) {
            ComparedRegistryRoutes::Installed
        } else {
            ComparedRegistryRoutes::Resolved
        },
        check_local_file_deps: true,
        check_dangling_direct_links: true,
        missing_wanted_lockfile: MissingWantedLockfile::Restore,
        newer_patch: NewerPatch::Refuse,
        recorded_groups: RecordedGroups::Current,
    };
    let inputs = InstallInputs { check, state, moved };
    match freshness::decide(&inputs, &policy, scope) {
        Ok(()) => Decision::UpToDate,
        Err(stale) => Decision::Skipped { reason: skip_reason(&stale) },
    }
}

fn selected_routes_resolved(
    check: &OptimisticRepeatInstallCheck<'_>,
    state: &WorkspaceState,
    scope: Scope<'_>,
) -> bool {
    matches!(scope, Scope::Selected(_))
        && state.settings.selected_registry_routes_resolved
        && check.config.shares_one_lockfile()
}

/// The diagnostic reason the fast path is skipped for.
fn skip_reason(stale: &Stale) -> &'static str {
    match stale {
        Stale::UnrecordedFilteredState => "the previous install was filtered",
        Stale::LockfileConflict { .. } => {
            "a changed lockfile contains or cannot be checked for merge conflict markers"
        }
        Stale::LocalFileDep(reason) | Stale::MoveRefused(reason) | Stale::Content(reason) => reason,
        Stale::SettingChanged(_) => "settings drift",
        Stale::ConfigDependencies => "config dependencies drift",
        Stale::CatalogsCache => "catalogs cache outdated",
        Stale::ProjectStructure => "workspace project list changed",
        Stale::MissingModulesDir(_) => "project has dependencies but no node_modules directory",
        Stale::DanglingDirectLink => {
            "a direct dependency link is missing or points to a missing target"
        }
        Stale::MissingBranchLockfile => "the branch lockfile is missing",
        Stale::Pnpmfile(_) => "a pnpmfile changed since the last validation",
        Stale::Unprovable => "the lockfile cannot be read",
        Stale::NothingInstalled => "current lockfile missing",
        Stale::ProjectNotInstalled(_) => "a project with dependencies was never installed",
        Stale::NoLockfile => "wanted lockfile missing",
    }
}

/// The configuration alone can rule the fast path out, before anything is
/// read from disk.
pub(crate) fn config_blocks_fast_path(config: &Config) -> Option<&'static str> {
    if config.node_linker == pnpm_config::NodeLinker::Loaded {
        return Some("CAS installation requires manifest verification");
    }
    if !config.optimistic_repeat_install {
        return Some("optimistic_repeat_install disabled");
    }
    if config.prune_direct_dependencies {
        return Some("prune_direct_dependencies enabled");
    }
    // The merge has to run, and it rewrites the wanted lockfile and
    // deletes the per-branch ones; neither of which any fast path does.
    if config.merge_git_branch_lockfiles {
        return Some("the git branch lockfiles have to be merged");
    }
    None
}

/// A local file dependency's contents can change with nothing in the manifest
/// or the lockfile moving, so any of them rules the fast path out: one a
/// manifest declares, and one the last validation recorded from its
/// lockfile, which a hook may have added.
fn local_file_blocks_fast_path(
    check: &OptimisticRepeatInstallCheck<'_>,
    state: &WorkspaceState,
) -> Option<&'static str> {
    const LOCAL_FILE_DEPENDENCY: &str =
        "a dependency is a local file dependency and its contents may have changed";
    if recorded_local_dependency_changed(check, state) {
        return Some(LOCAL_FILE_DEPENDENCY);
    }
    let &OptimisticRepeatInstallCheck {
        config,
        catalogs,
        layout: crate::RepeatInstallLayout { included, .. },
        ..
    } = check;
    let Ok(parsed_overrides) = crate::install::parse_config_overrides(config, catalogs) else {
        return Some("pnpm.overrides cannot be parsed");
    };
    let overrides = parsed_overrides
        .as_deref()
        .unwrap_or(&[]);
    match local_file_dependency_status(check, overrides) {
        Ok(LocalFileDependencyStatus::Current) => {}
        Ok(LocalFileDependencyStatus::UnvouchedInjected)
            if manifest_agreement::recorded_directories_are_current(check) => {}
        Ok(_) => return Some(LOCAL_FILE_DEPENDENCY),
        Err(reason) => return Some(reason),
    }
    if has_local_file_override(overrides) {
        return Some(
            "an override maps to a local file dependency and its contents may have changed",
        );
    }
    if has_local_file_package_extension(config, included, catalogs, overrides) {
        return Some(
            "a package extension injects a local file dependency and its contents may have changed",
        );
    }
    None
}

/// Whether a local dependency the last validation recorded may have changed,
/// per [`validation::local_dependency_changed`].
fn recorded_local_dependency_changed(
    check: &OptimisticRepeatInstallCheck<'_>,
    state: &WorkspaceState,
) -> bool {
    state.validation
        .as_ref()
        .is_some_and(|validation| {
            validation::local_dependency_changed(validation, &workspace_dirs(check))
        })
}

/// Whether the last validation recorded a local directory dependency that is
/// no workspace project.
fn records_local_directory(
    check: &OptimisticRepeatInstallCheck<'_>,
    state: &WorkspaceState,
) -> bool {
    state.validation
        .as_ref()
        .is_some_and(|validation| {
            validation::records_local_directory(validation, &workspace_dirs(check))
        })
}

fn workspace_dirs(check: &OptimisticRepeatInstallCheck<'_>) -> std::collections::HashSet<PathBuf> {
    check
        .bin_projects()
        .iter()
        .map(|(dir, _)| pnpm_fs::lexical_normalize(dir))
        .collect()
}

fn manifest_string_field(manifest: &PackageManifest, key: &str) -> Option<String> {
    manifest
        .value()
        .get(key)
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
}

/// Whether the file at `path` may have changed at or after `cutoff_ms`. Only
/// a state without validation records, which has no content digests, is
/// judged this way. A file that can't be stat'd is treated as not modified, leaving a
/// genuinely missing one to surface on the full install path.
fn patch_modified_since(path: &Path, cutoff_ms: i64) -> bool {
    file_mtime(path).is_some_and(|mtime| modified_at_or_after(mtime, cutoff_ms))
}

/// The first project `scope` holds that needs a modules directory and lacks
/// one.
fn first_held_project_missing_modules_dir(
    check: &OptimisticRepeatInstallCheck<'_>,
    state: &WorkspaceState,
    scope: Scope<'_>,
) -> Option<String> {
    match held_selection(state, scope) {
        Some((selected, reach)) => {
            first_selected_project_missing_modules_dir(check, state, selected, reach)
        }
        None => first_project_missing_modules_dir(check, state),
    }
}

/// The projects `scope` holds to the modules directory checks, lexically
/// normalized, or `None` for every project.
fn held_project_dirs(
    check: &OptimisticRepeatInstallCheck<'_>,
    state: &WorkspaceState,
    scope: Scope<'_>,
) -> Option<HashSet<PathBuf>> {
    held_selection(state, scope)
        .map(|(selected, reach)| reached_project_dirs(check, state, selected, reach))
}

/// The selection `scope` holds, or `None` for every project. A state that
/// leaves some project unproven, such as one a filtered install wrote, holds
/// only the selected projects.
fn held_selection<'a>(
    state: &WorkspaceState,
    scope: Scope<'a>,
) -> Option<(&'a [&'a Path], SelectedReach)> {
    match scope {
        Scope::Selected(selected) if state.filtered_install => {
            Some((selected, SelectedReach::SelectedOnly))
        }
        Scope::Command(selected) if state.filtered_install => {
            Some((selected, SelectedReach::WithWorkspaceDeps))
        }
        _ => None,
    }
}

/// How the pnpmfiles changed since the last validation, in pnpm's issue
/// wording: the recorded list must match the current one, and every recorded
/// pnpmfile must still exist with the content it was validated with.
fn pnpmfiles_drift(
    workspace_root: &Path,
    config: &Config,
    state: &WorkspaceState,
) -> Option<String> {
    let current = current_pnpmfiles(workspace_root, config);
    if current != state.pnpmfiles {
        return Some("The list of pnpmfiles changed.".to_string());
    }
    let recorded = state.validation.as_ref();
    let digests = validation::FileDigests::new(recorded);
    current
        .iter()
        .find_map(|path| {
            let removed = || format!(r#"pnpmfile at "{path}" was removed"#);
            let modified = || format!(r#"pnpmfile at "{path}" was modified"#);
            let then = recorded.and_then(|recorded| recorded.files.get(path));
            let Some(then) = then else {
                // A state without validation records has no digests.
                let mtime = file_mtime(Path::new(path))
                    .map(Ok)
                    .unwrap_or_else(|| Err(removed()));
                return match mtime {
                    Err(removed) => Some(removed),
                    Ok(mtime) => {
                        modified_at_or_after(mtime, state.last_validated_timestamp).then(modified)
                    }
                };
            };
            match digests.of(Path::new(path)) {
                validation::FileDigest::Absent => Some(removed()),
                validation::FileDigest::Unreadable => Some(modified()),
                validation::FileDigest::Present(now) => (then.digest != now.digest).then(modified),
            }
        })
}

#[cfg(test)]
mod tests;
