use super::super::install::InstallArgs;
use crate::cli_args::{
    config_warnings::{
        warn_unapplied_package_configs,
        warn_unmatched_registry_options,
    },
    legacy_pnpm_field::warn_ignored_pnpm_manifest_fields,
    override_version_references::warn_deprecated_override_version_references,
    reporter::{
        ReporterType,
        reporter_emit,
    },
    yarn_workspaces_field::{
        converts_yarn_workspaces,
        create_workspace_yaml_from_yarn_workspaces,
        warn_about_workspaces_field,
        yarn_workspace_patterns,
    },
};
use miette::Context;
use pnpm_config::{
    Config,
    Host,
};
use pnpm_package_manifest::safe_read_package_json_from_dir;
use std::path::{
    Path,
    PathBuf,
};

/// Shared workspace-root and package-manager policy derivation.
pub(crate) fn derive_config_root(
    cfg: &mut Config,
    dir_ref: &Path,
    reporter: ReporterType,
) -> miette::Result<PathBuf> {
    let (config_root, root_manifest) = read_config_root_manifest(cfg, dir_ref)?;
    // pnpm warns from config-reading, so the notice lands ahead of any
    // install output. This is the install family's earliest point that
    // knows the root manifest's directory.
    warn_ignored_pnpm_manifest_fields(root_manifest.as_ref());
    create_workspace_yaml_from_yarn_workspaces(cfg, dir_ref, root_manifest.as_ref())?;
    warn_about_config_settings(cfg, reporter);
    Ok(config_root)
}

pub(crate) fn preview_config_root(
    cfg: &mut Config,
    dir: &Path,
    reporter: ReporterType,
) -> miette::Result<PathBuf> {
    let (root, manifest) = read_config_root_manifest(cfg, dir)?;
    warn_ignored_pnpm_manifest_fields(manifest.as_ref());
    if converts_yarn_workspaces(cfg, dir, manifest.as_ref()) {
        // Recursive selection reads the patterns from config. A single-project
        // install would look for the workspace manifest on disk.
        cfg.recursive = true;
        cfg.anchor_to_created_workspace(
            dir.to_path_buf(),
            yarn_workspace_patterns(manifest.as_ref()),
        );
    } else {
        warn_about_workspaces_field(cfg, manifest.as_ref());
    }
    warn_about_config_settings(cfg, reporter);
    Ok(root)
}

/// The config warnings of [`derive_config_root`] for a command that writes
/// a lockfile but never creates `pnpm-workspace.yaml`, such as `import`.
pub(crate) fn warn_about_config_root(
    cfg: &Config,
    dir_ref: &Path,
    reporter: ReporterType,
) -> miette::Result<()> {
    let (_, root_manifest) = read_config_root_manifest(cfg, dir_ref)?;
    warn_ignored_pnpm_manifest_fields(root_manifest.as_ref());
    warn_about_workspaces_field(cfg, root_manifest.as_ref());
    warn_about_config_settings(cfg, reporter);
    Ok(())
}

fn read_config_root_manifest(
    cfg: &Config,
    dir_ref: &Path,
) -> miette::Result<(PathBuf, Option<serde_json::Value>)> {
    let config_root = cfg.root_project_manifest_dir(dir_ref).to_path_buf();
    let root_manifest =
        safe_read_package_json_from_dir(&config_root).wrap_err("read package manager policy")?;
    Ok((config_root, root_manifest))
}

fn warn_about_config_settings(cfg: &Config, reporter: ReporterType) {
    warn_deprecated_override_version_references(cfg, reporter_emit(reporter));
    warn_unmatched_registry_options(cfg);
    warn_unapplied_package_configs(cfg);
}

fn apply_install_materialization_config(
    cfg: &mut Config,
    materialization: &crate::cli_args::install::InstallMaterializationArgs,
) {
    materialization.store.apply(cfg);
    if materialization.force {
        cfg.cli_settings.insert("force".to_string());
    }
    cfg.force = materialization.force || cfg.force;
}

fn apply_install_fetching_config(
    cfg: &mut Config,
    fetching: &crate::cli_args::install::InstallFetchArgs,
) {
    if let Some(network_concurrency) = fetching.concurrency {
        cfg.cli_settings.insert("networkConcurrency".to_string());
        cfg.network_concurrency = network_concurrency;
    }
    if let Some(fetch_timeout) = fetching.timeout {
        cfg.cli_settings.insert("fetchTimeout".to_string());
        cfg.fetch_timeout = fetch_timeout;
    }
    if let Some(fetch_warn_timeout_ms) = fetching.warn_timeout_ms {
        cfg.cli_settings.insert("fetchWarnTimeoutMs".to_string());
        cfg.fetch_warn_timeout_ms = fetch_warn_timeout_ms;
    }
    if let Some(fetch_min_speed_ki_bps) = fetching.min_speed_ki_bps {
        cfg.cli_settings.insert("fetchMinSpeedKiBps".to_string());
        cfg.fetch_min_speed_ki_bps = fetch_min_speed_ki_bps;
    }
    if let Some(user_agent) = fetching.user_agent.clone() {
        cfg.cli_settings.insert("userAgent".to_string());
        cfg.user_agent = user_agent;
    }
    if let Some(pnpr_server) = fetching.pnpr_server.clone() {
        cfg.cli_settings.insert("pnprServer".to_string());
        cfg.pnpr_server = Some(pnpr_server);
    }
}

fn apply_install_git_branch_lockfiles_config(
    cfg: &mut Config,
    lockfile_updates: &crate::cli_args::install::LockfileUpdateArgs,
) {
    // pnpm merges its CLI options into the config *before* deciding
    // `mergeGitBranchLockfiles`, so a pattern given on the command line
    // still gets matched against the current branch, and an explicit
    // `--merge-git-branch-lockfiles` settles the question without it.
    if lockfile_updates.merge_git_branch_lockfiles {
        cfg.cli_settings.insert("mergeGitBranchLockfiles".to_string());
        cfg.merge_git_branch_lockfiles = true;
    } else if !lockfile_updates.merge_git_branch_lockfiles_branch_pattern.is_empty() {
        cfg.cli_settings.insert("mergeGitBranchLockfilesBranchPattern".to_string());
        cfg.merge_git_branch_lockfiles_branch_pattern.clone_from(
            &lockfile_updates.merge_git_branch_lockfiles_branch_pattern,
        );
        cfg.apply_git_branch_lockfile_derivation::<Host>();
    }
}

pub(crate) fn apply_install_cli_config(cfg: &mut Config, args: &InstallArgs) {
    args.dependency_options.apply(cfg);
    cfg.cli.included_dependency_groups =
        Some(args.dependency_options.dependency_groups(cfg.optional).collect());
    args.network_cache.apply(cfg);
    args.lockfile_updates.dedupe.apply(cfg);
    args.scripts.apply(cfg);
    apply_install_materialization_config(cfg, &args.materialization);
    apply_install_fetching_config(cfg, &args.fetching);
    apply_install_git_branch_lockfiles_config(cfg, &args.lockfile_updates);
}

/// Whether the active directory has no manifest of its own and is none of
/// the workspace's projects, so the manifest at hand stands in for one.
pub(super) fn active_manifest_is_standin(
    active_dir: &Path,
    projects: &[pnpm_workspace::Project],
) -> miette::Result<bool> {
    let normalized_active_dir = pnpm_fs::lexical_normalize(active_dir);
    Ok(!active_dir.join("package.json").is_file()
        && pnpm_workspace::try_read_project_manifest(active_dir)
            .map_err(miette::Report::new)?
            .is_none()
        && !projects
            .iter()
            .any(|project| pnpm_fs::lexical_normalize(&project.root_dir) == normalized_active_dir))
}

/// Record `--no-runtime` as the `runtime: false` setting the command line
/// set, so `updateConfig` hooks read it and cannot override it.
pub(crate) fn record_no_runtime_flag(config: &mut Config) {
    config.skip_runtimes = true;
    config.explicit_settings.insert("runtime".to_string(), false.into());
    config.cli_settings.insert("runtime".to_string());
}
