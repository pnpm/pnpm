#![cfg_attr(target_family = "wasm", recursion_limit = "256")]
#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

pub use add::*;
pub use agent_skills::{
    AGENT_SKILL_LINK_PREFIX,
    AgentSkillsError,
    AgentSkillsState,
    ResyncAgentSkillsError,
    SkillApprovalError,
    SkillApprovalOptions,
    SyncAgentSkills,
    agent_skills_dir_from_env,
    detected_agent_dirs,
    prune_agent_skill_links,
    resync_global_agent_skills,
    resync_installed_agent_skills,
    skill_approval_options,
    sync_agent_skills,
};
pub use build_resolution_verifiers::*;
pub use build_snapshot::*;
pub use catalog_cleanup::{
    PrunedInstallExclusions,
    WriteWorkspaceCatalogsError,
    prune_against_project_lockfiles,
};
pub use catalog_mode::*;
pub use command_lockfile::CommandLockfile;
pub use dependencies_graph_to_lockfile::*;
pub use direct_dependency_filter::{
    DirectDependencyFilter,
    DirectDependencyRule,
    UnmatchedDependencySelector,
};
pub use fast_update_lockfile::prune_unreachable_packages;
pub(crate) use hoisted_selection::{
    selected_materialization_closure,
    selected_materialization_ids,
};
pub use install::*;
pub use install_state::*;
pub use install_with_fresh_lockfile::*;
pub use link_manifest_link_deps::*;
pub use linked_peer_dependencies::linked_peer_dependencies_warning;
pub use lockfile_diff::*;
pub use manifest_spec_bumps::{
    AppliedSpecBumps,
    ManifestSpecBumps,
};
pub use minimum_release_age::{
    MinimumReleaseAgeError,
    PolicyExcludes,
    persist_loose_release_age_picks,
};
pub use optimistic_repeat_install::*;
pub use overrides::*;
pub use patch::*;
pub use pnpm_deps_restorer::*;
pub use pnpm_local_spec::is_host_filesystem_specifier;
pub use pnpm_package_extensions::{
    InvalidPackageExtensionSelector,
    PackageExtender,
};
pub use pnpm_patching::{
    PatchCommitError,
    PkgFilesForDiff,
    diff_folders,
    prepare_pkg_files_for_diff,
};
pub use pnpm_resolving_local_resolver::LocalFilesystemPolicy;
pub use prefetch_downloads::{
    DownloadOutcome,
    PrefetchDownloads,
};
pub use prefetching_resolver::*;
pub use projects_graph_view::GraphPkg;
pub use rayon_pool::*;
pub use remove::*;
pub use resolution_observer::*;
pub use resolution_policy::{
    PickPolicy,
    create_configured_package_resolver,
    create_configured_registry_resolver,
};
pub use resolve_latest::ResolveLatestError;
pub use runtime_on_fail::{
    apply_runtime_on_fail,
    apply_runtime_on_fail_to_projects,
};
#[cfg(feature = "runtime-provisioning")]
pub use runtime_specifier::updated_node_runtime_specifier;
pub(crate) use store_verification::StoreVerification;
pub use tarball_prefetch::*;
pub use update::*;
pub use update_project_manifest::*;
pub use update_project_manifest_object::*;
pub use workspace_cycles::{
    CyclicWorkspaceDependenciesError,
    install_scope_cycles,
    report_workspace_cycles,
    workspace_cycles,
};

mod add;
mod agent_skills;
mod build_resolution_verifiers;
mod build_snapshot;
mod catalog_cleanup;
mod catalog_mode;
mod check_custom_resolver_force_resolve;
mod command_lockfile;
mod dependencies_graph_to_lockfile;
mod direct_dependency_filter;
mod early_materializer;
mod fast_update_catalog_versions;
mod fast_update_catalogs;
mod fast_update_compose;
mod fast_update_ignored_optional_dependencies;
mod fast_update_importers;
mod fast_update_lockfile;
mod fast_update_overrides;
mod fast_update_patched_dependencies;
mod fast_update_settings;
mod hoisted_selection;
mod install;
mod install_entry;
mod install_state;
mod install_with_fresh_lockfile;
mod link_manifest_link_deps;
mod linked_peer_dependencies;
mod lockfile_diff;
mod lockfile_patched_deps;
mod manifest_spec_bumps;
mod minimum_release_age;
mod optimistic_repeat_install;
mod overrides;
mod patch;
mod peer_dependency_issues;
mod prefetch_downloads;
mod prefetching_resolver;
mod projects_graph_view;
mod prune_merged_branch_lockfile;
mod prune_virtual_store;
mod rayon_pool;
mod remove;
mod resolution_observer;
mod resolution_policy;
mod resolve_latest;
mod runtime_on_fail;
mod runtime_specifier;
mod store_fetch;
mod store_verification;
mod tarball_prefetch;
mod update;
mod update_project_manifest;
mod update_project_manifest_object;
mod warn_on_stale_convergence_overrides;
mod workspace_cycles;
mod workspace_root;

/// The dependency groups a project installs directly (`dependencies`,
/// `devDependencies`, `optionalDependencies`) in the order pnpm's
/// `updateProjectManifest` walks them. This is also the install `include`
/// set for runs whose `dependency_groups` carries no user filter intent
/// (`add`, `remove`, `update`): those mutations pick a manifest group to
/// save into separately, and the install itself must keep resolving and
/// materializing every group.
pub(crate) const DIRECT_GROUPS: [pnpm_package_manifest::DependencyGroup; 3] = [
    pnpm_package_manifest::DependencyGroup::Prod,
    pnpm_package_manifest::DependencyGroup::Dev,
    pnpm_package_manifest::DependencyGroup::Optional,
];

/// Every ordinary direct group plus explicitly selected peer declarations.
/// Update uses this resolve scope for `--peer`; peers still only materialize
/// when `autoInstallPeers` allows it.
pub(crate) const DIRECT_AND_PEER_GROUPS: [pnpm_package_manifest::DependencyGroup; 4] = [
    pnpm_package_manifest::DependencyGroup::Prod,
    pnpm_package_manifest::DependencyGroup::Dev,
    pnpm_package_manifest::DependencyGroup::Optional,
    pnpm_package_manifest::DependencyGroup::Peer,
];

pub fn included_direct_groups(
    include_optional: bool,
) -> impl Iterator<Item = pnpm_package_manifest::DependencyGroup> {
    DIRECT_GROUPS
        .into_iter()
        .filter(move |group| {
            include_optional || *group != pnpm_package_manifest::DependencyGroup::Optional
        })
}

pub(crate) fn package_manifest_prefix(manifest: &pnpm_package_manifest::PackageManifest) -> String {
    manifest
        .path()
        .parent()
        .unwrap_or_else(|| manifest.path())
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn emit_initial_package_manifest<Reporter: pnpm_reporter::Reporter>(
    manifest: &pnpm_package_manifest::PackageManifest,
) {
    Reporter::emit(&pnpm_reporter::LogEvent::PackageManifest(pnpm_reporter::PackageManifestLog {
        level: pnpm_reporter::LogLevel::Debug,
        message: pnpm_reporter::PackageManifestMessage::Initial {
            prefix: package_manifest_prefix(manifest),
            initial: manifest.value().clone(),
        },
    }));
}

/// Settle the wanted lockfiles whose Git conflict markers the loader merged
/// away: a frozen install is refused, any other reports one `pnpm:lockfile`
/// line per file. Returns whether there were any.
pub fn settle_merged_lockfile_conflicts<Reporter: pnpm_reporter::Reporter>(
    merged_conflict_files: usize,
    frozen_lockfile: bool,
    (lockfile_dir, prefix): (&std::path::Path, &str),
) -> Result<bool, InstallError> {
    if frozen_lockfile && merged_conflict_files > 0 {
        return Err(InstallError::LockfileMergeConflict {
            lockfile_dir: lockfile_dir.to_path_buf(),
        });
    }
    for _ in 0..merged_conflict_files {
        Reporter::emit(&pnpm_reporter::LogEvent::Lockfile(pnpm_reporter::LockfileLog {
            level: pnpm_reporter::LogLevel::Info,
            message: format!(
                "Merge conflict detected in {} and successfully merged",
                pnpm_lockfile::Lockfile::FILE_NAME,
            ),
            prefix: prefix.to_owned(),
        }));
    }
    Ok(merged_conflict_files > 0)
}

#[cfg(test)]
mod tests;

/// Load the pnpmfiles an install whose lockfile sits in `lockfile_dir` runs.
/// A workspace project with its own lockfile also runs the workspace root's
/// (see [`pnpm_hooks::finder::load_workspace_project_pnpmfiles`]).
pub fn load_install_pnpmfiles(
    config: &pnpm_config::Config,
    lockfile_dir: &std::path::Path,
) -> Result<
    Option<std::sync::Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    pnpm_hooks::finder::MissingPnpmfileError,
> {
    let selection = pnpmfile_selection(config);
    match workspace_root_of_own_lockfile_project(config, lockfile_dir) {
        Some(workspace_root) => pnpm_hooks::finder::load_workspace_project_pnpmfiles(
            lockfile_dir,
            workspace_root,
            selection,
        ),
        None => pnpm_hooks::finder::load_pnpmfiles(lockfile_dir, selection),
    }
}

#[cfg(feature = "runtime-provisioning")]
pub(crate) type SharedToolResolver =
    std::sync::Arc<pnpm_tool_registry_resolver::ToolRegistryResolver>;
#[cfg(not(feature = "runtime-provisioning"))]
pub(crate) type SharedToolResolver = std::sync::Arc<dyn pnpm_resolving_resolver_base::Resolver>;

/// The pnpmfiles [`load_install_pnpmfiles`] would load, without loading them.
#[must_use]
pub fn find_install_pnpmfiles(
    config: &pnpm_config::Config,
    lockfile_dir: &std::path::Path,
) -> Vec<std::path::PathBuf> {
    let selection = pnpmfile_selection(config);
    let mut paths = pnpm_hooks::finder::find_pnpmfiles(lockfile_dir, selection);
    if let Some(workspace_root) = workspace_root_of_own_lockfile_project(config, lockfile_dir) {
        for path in pnpm_hooks::finder::find_pnpmfiles(workspace_root, selection) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

/// The workspace root when `lockfile_dir` is a workspace project's own
/// lockfile directory (`sharedWorkspaceLockfile: false`).
fn workspace_root_of_own_lockfile_project<'a>(
    config: &'a pnpm_config::Config,
    lockfile_dir: &std::path::Path,
) -> Option<&'a std::path::Path> {
    if config.shares_one_lockfile() {
        return None;
    }
    let workspace_root = config.workspace_dir.as_deref()?;
    (pnpm_fs::lexical_normalize(workspace_root) != pnpm_fs::lexical_normalize(lockfile_dir))
        .then_some(workspace_root)
}

/// The pnpmfiles an install runs, as configured. Every entry point that loads
/// hooks or asks whether any exist reads the same settings.
#[must_use]
pub fn pnpmfile_selection(
    config: &pnpm_config::Config,
) -> pnpm_hooks::finder::PnpmfileSelection<'_> {
    pnpm_hooks::finder::PnpmfileSelection {
        configured: config.pnpmfile.as_deref(),
        global: config.global_pnpmfile.as_deref(),
        config_dependencies: config.config_dependencies
            .as_ref()
            .map(|dependencies| dependencies as &dyn pnpm_hooks::finder::ConfigDependencyNames),
    }
}
