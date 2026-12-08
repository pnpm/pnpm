//! Global package install command handlers (`add -g`, `update -g`,
//! `remove -g`).
//!
//! Each space-separated CLI param is its own isolated install group (a
//! comma splits a group; local paths / URLs are kept whole). A group
//! installs into a fresh directory under the global packages dir, then a
//! hash symlink and the global bins are pointed at it.

pub(crate) mod crates;
pub mod rust;

pub(crate) use build_policy::{
    apply_global_build_policy,
    global_approval_store,
    warn_about_legacy_global_settings,
};
pub use builds::approve_global_builds;
pub(crate) use install::global_group_config;
pub use legacy::migrate_legacy_global_packages;
pub(crate) use pnpm_fs::is_subdir;
pub(crate) use pnpm_global::scan_global_packages;
pub use remove::{
    handle_global_remove,
    remove_global_groups,
    remove_global_package_groups_locked,
};
pub(crate) use skills::links_of_other_groups;

pub use selectors::{
    has_pnpm_cli_dependency,
    selects_pnpm_cli,
};

mod activation;

use self::activation::{
    ActivationBinSets,
    ArtifactCleanupError,
    FsRename,
    activate_global_install_with_extra_bin_names,
    get_actual_bin_names,
    hash_linked_packages,
    replace_global_bin_slots,
};
use crate::{
    State,
    cli_args::{
        add::{
            AddGroups,
            AddRequest,
            add_packages,
            apply_allow_build,
        },
        approve_builds::{
            ApprovalStore,
            ApproveBuildsArgs,
            GlobalPackagesStore,
            clear_decided_ignored_builds,
            exclude_disallowed_builds,
            load_global_packages_config,
            load_legacy_global_settings,
        },
        global_bin_lock::acquire_global_bin_lock,
        ignored_builds::{
            IgnoredBuildsScan,
            get_automatically_ignored_builds,
        },
        rebuild::run_rebuild,
        shim::{
            record_package_manager_shims,
            virtual_shim_bins_to_restore,
            virtual_shim_owner,
            virtual_shim_restoration_owners,
        },
    },
    engine_pm::selector::{
        rust_toolchain_request,
        tool_install_selector,
    },
    package_specifier::CrateGroup,
    shim_dispatch::{
        PNPM_SHIM_NAMES,
        ShimTarget,
        install_native_shim,
        is_native_executable,
        link_pnpm_shims,
        migrate_legacy_shims,
        remove_native_shim,
    },
};

use cleanup::discard_install_dir_on_error;
use crates::CrateUpdate;
use derive_more::{
    Display,
    Error,
};
use install::{
    GlobalInstallTarget,
    GroupActivation,
    GroupInstall,
    run_group_install,
};
use miette::{
    Context,
    Diagnostic,
    IntoDiagnostic,
};
use node_semver::Version;
use pnpm_cmd_shim::{
    Host as CmdShimHost,
    LinkBinsOptions,
    PackageBinSource,
    choose_bins,
    link_bins_of_packages_with_excludes,
    remove_bin as remove_cmd_shim,
};
use pnpm_config::{
    CatalogMode,
    Config,
    GlobalShims,
    WorkspaceSettings,
    check_global_bin_dir,
};
use pnpm_fs::{
    remove_symlink_dir,
    symlink_dir,
};
use pnpm_global::{
    GlobalPackageInfo,
    check_global_bin_conflicts,
    clean_orphaned_install_dirs,
    create_global_cache_key,
    create_install_dir,
    find_global_package,
    get_hash_link,
    get_installed_bin_names,
    installed_versions,
    is_global_install_subdir,
    read_direct_dependencies,
    read_installed_packages,
};
use pnpm_lockfile::Lockfile;
use pnpm_package_is_installable::SupportedArchitectures;
use pnpm_package_manifest::DependencyGroup;
use pnpm_package_name::is_valid_old_npm_package_name;
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
    SummaryLog,
};
use pnpm_resolving_local_resolver::local_file_path;
use pnpm_resolving_parse_wanted_dependency::parse_wanted_dependency;

use remove::{
    FsGlobalRemoval,
    GlobalPackageBinSnapshot,
    cleanup_replaced_global_installs,
    collect_existing_global_installs,
    snapshot_global_package,
};
use selectors::{
    SelectorGroup,
    groups_matching_params,
    infer_local_package_alias,
    parse_npm_spec_body,
    replacement_aliases,
    should_replace_existing_package,
    split_into_groups,
    take_rust_toolchains,
    tool_install_selectors,
};
use tag_selectors::tag_checked_selectors;
use update_selectors::{
    apply_pins,
    apply_runtime_range_bumps,
    is_registry_version_spec,
    missing_file_source_warning,
    moves_past_declared_range,
    needs_runtime_range_bump,
    update_selectors,
};

use shims::{
    ReplacedGlobalBinPlan,
    bin_names_of_other_groups,
    check_virtual_shim_conflicts,
    link_global_bins,
    plan_replaced_global_bins,
    restore_virtual_shims,
    unprotected_bin_names,
    virtual_shims_to_restore,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
        HashSet,
    },
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Errors specific to global package management, carrying the
/// `ERR_PNPM_`-prefixed codes.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum GlobalError {
    #[display("Unable to find the global bin directory")]
    #[diagnostic(
        code(ERR_PNPM_NO_GLOBAL_BIN_DIR),
        help(
            r#"Run "pnpm setup" to create it automatically, or set the global-bin-dir setting, or the PNPM_HOME env variable. The global bin directory should be in the PATH."#
        )
    )]
    NoGlobalBinDir,

    /// The global packages directory could not be resolved (no `PNPM_HOME`
    /// and no determinable data dir), matching pnpm's `prefix` handler.
    #[display("The global package directory could not be resolved.")]
    #[diagnostic(code(ERR_PNPM_MISSING_GLOBAL_PACKAGE_DIR))]
    MissingGlobalPackageDir,

    #[display(r#"Use the "pnpm self-update" command to install or update pnpm"#)]
    #[diagnostic(code(ERR_PNPM_GLOBAL_PNPM_INSTALL))]
    GlobalPnpmInstall,

    #[display("Cannot remove '{param}': not found in global packages")]
    #[diagnostic(code(ERR_PNPM_GLOBAL_PKG_NOT_FOUND))]
    PkgNotFound { param: String },

    #[display(r#"Invalid package name "{name}"."#)]
    #[diagnostic(code(ERR_PNPM_INVALID_PACKAGE_NAME))]
    InvalidPackageName { name: String },

    #[display(
        r#"Cannot install {packages}: binary "{bin}" is reserved by the project-aware shim for "{shim_package}""#
    )]
    #[diagnostic(
        code(ERR_PNPM_GLOBAL_BIN_CONFLICT),
        help(r#"Remove the shim first with "pnpm shim rm {shim_package}"."#)
    )]
    VirtualShimBinConflict { packages: String, bin: String, shim_package: String },

    #[display(
        r#"Cannot install crate:{name}: binary "{bin}" is already in the global bin directory"#
    )]
    #[diagnostic(
        code(ERR_PNPM_GLOBAL_BIN_CONFLICT),
        help("Remove the global package that provides it first.")
    )]
    CrateBinConflict { name: String, bin: String },
}

/// Replace the global bin slots `bin_names` as one recoverable operation,
/// for a command outside `pnpm add -g` and `pnpm remove -g`. Returns the
/// warning for a backup that could not be removed.
pub(crate) fn replace_bin_slots(
    global_bin_dir: &Path,
    bin_names: &HashSet<String>,
    replace_bins: impl FnOnce() -> miette::Result<()>,
) -> miette::Result<Option<String>> {
    replace_global_bin_slots::<CmdShimHost>(global_bin_dir, bin_names, replace_bins)
        .map(|leftover| leftover.map(|leftover| leftover.to_string()))
}

/// Resolve the global packages and global bin directories, erroring with
/// `NO_GLOBAL_BIN_DIR` when the pnpm home can't be determined.
pub(crate) fn global_dirs(config: &Config) -> Result<(PathBuf, PathBuf), GlobalError> {
    let bin = config.global_bin.clone().ok_or(GlobalError::NoGlobalBinDir)?;
    let pkg_dir = config.global_pkg_dir.clone().ok_or(GlobalError::NoGlobalBinDir)?;
    Ok((pkg_dir, bin))
}

/// Validate the global bin dir is on `PATH` and writable, required for
/// mutating commands. Mirrors pnpm's config reader: the directory is
/// created first, so a fresh `PNPM_HOME` whose `bin` is already on `PATH`
/// but not yet on disk works on the first global command.
fn check_bin_dir(global_bin_dir: &Path) -> miette::Result<()> {
    fs::create_dir_all(global_bin_dir)
        .map_err(|error| {
            let bin_dir = global_bin_dir.display();
            miette::miette!("failed to create the global bin directory {bin_dir}: {error}")
        })?;
    check_global_bin_dir(global_bin_dir, std::env::var("PATH").ok().as_deref(), true)
        .map_err(miette::Report::new)
}

/// `pnpm add -g`. Installs each group, links its bins into the global bin
/// directory, and records a cache-keyed hash symlink.
pub async fn handle_global_add<Reporter: self::Reporter + 'static>(
    base_config: &'static Config,
    params: &[AddRequest],
    crates: &[CrateGroup],
    range_spec_style: RangeSpecStyle,
    supported_architectures: Option<SupportedArchitectures>,
    allow_build: &[String],
    cwd: &Path,
) -> miette::Result<()> {
    // Both of the rules below apply to what actually gets installed, so
    // they run on the tokens a comma-separated group splits into rather
    // than on the group: `pnpm,lodash` is a request to install pnpm.
    let groups = split_into_groups(params, cwd);
    // Each selector is read as its package name, so versioned forms like
    // `pnpm@9` or `@pnpm/exe@1` can't bypass the self-install guard.
    if selects_pnpm_cli(groups.iter().flat_map(SelectorGroup::tokens)) {
        return Err(GlobalError::GlobalPnpmInstall.into());
    }
    let (rust_channels, groups) = take_rust_toolchains(groups)?;
    let groups = tool_install_selectors(groups);

    let (global_pkg_dir, global_bin_dir) = global_dirs(base_config)?;
    check_bin_dir(&global_bin_dir)?;
    warn_about_legacy_global_settings::<Reporter>(base_config, &global_pkg_dir)?;
    let target = GlobalInstallTarget {
        base_config,
        global_pkg_dir: &global_pkg_dir,
        global_bin_dir: &global_bin_dir,
    };
    for channel in rust_channels {
        rust::add_global_rust::<Reporter>(base_config, &global_bin_dir, channel).await?;
    }
    for group in crates {
        let rustup = match &group.rustup {
            Some(request) => Some(target.install_rustup::<Reporter>(request).await?),
            None => None,
        };
        for specifier in &group.crates {
            target.add_crate::<Reporter>(specifier, rustup.as_ref()).await?;
        }
    }
    if groups.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(&global_pkg_dir)
        .into_diagnostic()
        .wrap_err("create the global packages directory")?;
    clean_orphaned_install_dirs(&global_pkg_dir);

    target.add_groups::<Reporter>(&groups, range_spec_style, supported_architectures, allow_build)
        .await
}

/// `pnpm update -g`. Reinstalls each matching group (within its existing
/// range, or to the version `--latest` / `--tag` names), then swaps its hash
/// symlink to the new dir.
pub async fn handle_global_update<Reporter: self::Reporter + 'static>(
    base_config: &'static Config,
    params: &[String],
    selected_hashes: Option<&HashSet<String>>,
    mode: GlobalUpdateMode<'_>,
    range_spec_style: RangeSpecStyle,
    supported_architectures: Option<SupportedArchitectures>,
) -> miette::Result<()> {
    let (global_pkg_dir, global_bin_dir) = global_dirs(base_config)?;
    check_bin_dir(&global_bin_dir)?;
    warn_about_legacy_global_settings::<Reporter>(base_config, &global_pkg_dir)?;
    clean_orphaned_install_dirs(&global_pkg_dir);

    let target = GlobalInstallTarget {
        base_config,
        global_pkg_dir: &global_pkg_dir,
        global_bin_dir: &global_bin_dir,
    };
    let tools = update_tools::<Reporter>(&target, params, selected_hashes, mode).await?;
    let Some(params) = tools.remaining else { return Ok(()) };
    let params = params.as_slice();

    let Some(all) = updatable_global_packages(&global_pkg_dir, tools.updated)? else {
        return Ok(());
    };
    let Some(mut to_update) = groups_matching_params(all, params) else {
        return Ok(());
    };
    if let Some(selected_hashes) = selected_hashes {
        to_update.retain(|pkg| selected_hashes.contains(&pkg.hash));
    }

    let up_to_date = target.update_groups::<Reporter>(
        &to_update,
        mode,
        range_spec_style,
        supported_architectures,
    )
    .await?;
    emit_global_update_result::<Reporter>(&global_pkg_dir, up_to_date);
    Ok(())
}

/// What the half of `pnpm update -g` that is not npm groups did.
struct ToolsUpdate {
    /// Whether a crate or the Rust toolchain was installed to update.
    updated: bool,
    /// The params left for the rest of the update. `None` when the command
    /// named only what was already updated.
    remaining: Option<Vec<String>>,
}

/// Update the crates and the Rust toolchain. [`ToolsUpdate::remaining`] is
/// for the npm groups.
async fn update_tools<Reporter: self::Reporter + 'static>(
    target: &GlobalInstallTarget<'_>,
    params: &[String],
    selected_hashes: Option<&HashSet<String>>,
    mode: GlobalUpdateMode<'_>,
) -> miette::Result<ToolsUpdate> {
    let groups_selected = selected_hashes.is_some();
    let crates = update_crates::<Reporter>(target, params, selected_hashes, mode).await?;
    let Some(params) = crates.remaining else { return Ok(crates) };
    let (rust_updated, remaining) =
        rust::update_from_params::<Reporter>(target.global_bin_dir, &params, groups_selected)
            .await?;
    Ok(ToolsUpdate { updated: crates.updated || rust_updated, remaining })
}

/// Update the crates `params` name, or every crate when they name nothing
/// and no group is selected. [`ToolsUpdate::remaining`] is the params that
/// name no crate.
async fn update_crates<Reporter: self::Reporter + 'static>(
    target: &GlobalInstallTarget<'_>,
    params: &[String],
    selected_hashes: Option<&HashSet<String>>,
    mode: GlobalUpdateMode<'_>,
) -> miette::Result<ToolsUpdate> {
    let (names, others) = crates::split_crate_params(params)?;
    let update = match mode {
        GlobalUpdateMode::DeclaredRange => CrateUpdate::WithinRequirement,
        GlobalUpdateMode::Latest => CrateUpdate::Latest,
        // A crate has no dist-tags.
        GlobalUpdateMode::Tag(_) if names.is_empty() => {
            return Ok(ToolsUpdate { updated: false, remaining: Some(others) });
        }
        GlobalUpdateMode::Tag(_) => {
            return Err(miette::miette!("--tag cannot update a crate: a crate has no dist-tags"));
        }
    };
    let installed = if !names.is_empty() {
        crates::requested_crates(target.global_pkg_dir, &names, |param| {
            miette::miette!("{param} is not installed globally")
        })?
    } else if params.is_empty() && selected_hashes.is_none() {
        target.installed_crates()?
    } else {
        Vec::new()
    };
    for installed in &installed {
        target.update_crate::<Reporter>(installed, update).await?;
    }
    let remaining = (names.is_empty() || !others.is_empty()).then_some(others);
    Ok(ToolsUpdate { updated: !installed.is_empty(), remaining })
}

/// What `update -g` moves each dependency of a group to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GlobalUpdateMode<'a> {
    /// The highest version inside the range the group records.
    DeclaredRange,
    /// The version behind the `latest` dist-tag (`--latest`).
    Latest,
    /// The version behind the given dist-tag (`--tag <tag>`).
    Tag(&'a str),
}

impl<'a> GlobalUpdateMode<'a> {
    /// clap rejects `--latest` together with `--tag`, so at most one is set.
    pub(crate) const fn from_flags(latest: bool, tag: Option<&'a str>) -> Self {
        match tag {
            Some(tag) => Self::Tag(tag),
            None if latest => Self::Latest,
            None => Self::DeclaredRange,
        }
    }

    /// The same target as the version an outdated query compares against.
    pub(crate) const fn target_version(self) -> crate::cli_args::outdated::TargetVersion<'a> {
        use crate::cli_args::outdated::TargetVersion;
        match self {
            Self::DeclaredRange => TargetVersion::WithinRange,
            Self::Latest => TargetVersion::Latest,
            Self::Tag(tag) => TargetVersion::Tag(tag),
        }
    }
}

/// The global groups `pnpm update -g` may reinstall, or `None` after saying
/// there are none. Saying nothing is left to a run that updated the Rust
/// toolchain.
fn updatable_global_packages(
    global_pkg_dir: &Path,
    rust_updated: bool,
) -> miette::Result<Option<Vec<GlobalPackageInfo>>> {
    let scanned =
        scan_global_packages(global_pkg_dir).into_diagnostic().wrap_err("scan global packages")?;
    if scanned.is_empty() {
        if !rust_updated {
            pnpm_diagnostics::println!("No global packages found");
        }
        return Ok(None);
    }
    // `pnpm self-update` owns the pnpm CLI's global install: it is what points
    // the pnpm home's bins at a release. Reinstalling that group here would
    // resolve pnpm from the `latest` dist-tag and relink the bins, silently
    // rolling the running pnpm back to whatever `latest` points at.
    let all: Vec<GlobalPackageInfo> = scanned
        .into_iter()
        .filter(|pkg| !has_pnpm_cli_dependency(pkg))
        .collect();
    if all.is_empty() {
        pnpm_diagnostics::println!(
            r#"No global packages to update. Run "pnpm self-update" to update pnpm itself."#,
        );
        return Ok(None);
    }
    Ok(Some(all))
}

/// The global installs `pnpm ls -g` lists beside the npm packages.
pub(crate) fn global_tools(config: &Config) -> miette::Result<Vec<pnpm_global::GlobalTool>> {
    let mut tools = rust::global_tools(config);
    tools.extend(crates::global_tools(config)?);
    Ok(tools)
}

/// Whether `params` name the Rust toolchain, and the params left for the
/// npm groups.
fn split_rust_param(params: &[String]) -> (bool, Vec<String>) {
    let (rust, others): (Vec<&String>, Vec<&String>) = params
        .iter()
        .partition(|param| *param == rust::RUST_PARAM);
    (!rust.is_empty(), others.into_iter().cloned().collect())
}

fn emit_global_update_result<Reporter: self::Reporter>(global_pkg_dir: &Path, up_to_date: bool) {
    if up_to_date {
        Reporter::emit(&LogEvent::Pnpm(PnpmLog {
            level: LogLevel::Info,
            message: "Already up to date".to_string(),
            prefix: String::new(),
        }));
    }
    emit_global_summary::<Reporter>(global_pkg_dir);
}

/// Close a global command that installs several groups with one summary.
fn emit_global_summary<Reporter: self::Reporter>(global_pkg_dir: &Path) {
    let prefix = global_pkg_dir.to_string_lossy().into_owned();
    Reporter::emit(&LogEvent::Summary(SummaryLog {
        level: LogLevel::Debug,
        prefix,
        new_projects: None,
        project_names: None,
    }));
}

/// Surface a non-fatal problem on the `pnpm:global` channel, matching
/// the TypeScript CLI's `globalWarn`.
fn warn_global<Reporter: self::Reporter>(message: String) {
    Reporter::emit(&LogEvent::Global(GlobalLog { level: LogLevel::Warn, message }));
}

/// Build the registry map (`{ default, ...scoped }`) hashed into the
/// global cache key.
fn registries_with_default(config: &Config) -> Vec<(String, String)> {
    let mut registries = vec![("default".to_string(), config.registry.clone())];
    registries.extend(
        config.registries_by_scope
            .iter()
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    registries
}

#[cfg(test)]
mod tests;

mod install;

mod skills;

mod remove;

mod shims;

mod selectors;

mod update_selectors;

mod tag_selectors;

mod builds;

mod build_policy;

mod cleanup;

mod groups;

mod legacy;
