use super::{
    GlobalError,
    install::group_install_state_dir,
    remove::GlobalPackageBinSnapshot,
    scan_global_packages,
};
use crate::{
    cli_args::shim::{
        record_package_manager_shims,
        virtual_shim_bins_to_restore,
        virtual_shim_owner,
        virtual_shim_restoration_owners,
    },
    shim_dispatch::{
        PNPM_SHIM_NAMES,
        ShimTarget,
        discard_retired,
        install_native_shim,
        is_native_executable,
        link_pnpm_shims,
        migrate_legacy_shims,
        remove_native_shim,
        retire_executables,
        serves_pnpm_shims,
    },
};
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_cmd_shim::{
    FsEnsureExecutableBits,
    Host as CmdShimHost,
    LinkBinsOptions,
    PackageBinSource,
    choose_bins,
    get_bins_from_package_manifest,
    link_bins_of_packages_with_excludes,
};
use pnpm_config::{
    Config,
    GlobalShims,
};
use pnpm_deps_restorer::hoisted_node_paths;
use pnpm_global::{
    get_installed_bin_names,
    read_installed_packages,
};
use pnpm_tool_protocol::{
    RegistryToolRequest,
    is_tool_specifier,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// Link `pkgs`' bins into the global bin dir. The commands of an `aqua:` or
/// `gh-release:` tool become executables. Bins of a package that
/// [`is_context_aware`] become context-aware shims, everything else gets direct
/// shims.
pub(super) fn link_global_bins(
    config: &Config,
    hash_link: &Path,
    pkgs: &[PackageBinSource],
    dependencies: &[(String, String)],
    global_bin_dir: &Path,
    bins_to_skip: &std::collections::HashSet<String>,
) -> miette::Result<()> {
    // A package manager installed globally opts into project-aware
    // dispatch, so it defers to whatever version a project pins and stays
    // the fallback for projects that pin nothing, the arrangement a
    // globally installed runtime already has. The entry is recorded before
    // the split below, so the bins this very run writes are the
    // dispatching flavor.
    let names = pkgs
        .iter()
        .filter_map(|pkg| pkg.manifest.get("name")?.as_str());
    let newly_enabled = record_package_manager_shims(config, names)?;

    migrate_legacy_shims(global_bin_dir).into_diagnostic().wrap_err("migrate the global shims")?;
    let pnpm_bins = link_pnpm_cli(pkgs, global_bin_dir, bins_to_skip)?;
    let bins_to_skip = &bins_to_skip
        .union(&pnpm_bins)
        .cloned()
        .collect();
    let (tool_bins, packages) =
        link_registry_tool_commands(pkgs, dependencies, global_bin_dir, bins_to_skip)?;
    let bins_to_skip = &bins_to_skip
        .union(&tool_bins)
        .cloned()
        .collect();
    let (direct, context_aware): (Vec<_>, Vec<_>) = packages
        .into_iter()
        .partition(|pkg| !is_context_aware(pkg, config, &newly_enabled, dependencies));
    if !direct.is_empty() {
        // A slot turning direct again (its package's shim switched off)
        // must not keep the native shim, which would shadow the direct
        // shim on Windows and hold a stale target everywhere.
        for (command, _) in choose_bins::<CmdShimHost>(&direct, bins_to_skip) {
            remove_native_shim(global_bin_dir, &command.name)
                .into_diagnostic()
                .wrap_err_with(|| format!("remove the stale {} shim", command.name))?;
        }
        link_bins_of_packages_with_excludes::<CmdShimHost>(
            &direct,
            global_bin_dir,
            bins_to_skip,
            &direct_shim_options(config, hash_link),
        )
        .map_err(miette::Report::new)
        .wrap_err("link direct global package bins")?;
    }
    for (command, _) in choose_bins::<CmdShimHost>(&context_aware, bins_to_skip) {
        install_native_shim(global_bin_dir, &command.name, &ShimTarget::Installed(command.path))
            .into_diagnostic()
            .wrap_err_with(|| format!("install the {} shim", command.name))?;
    }
    Ok(())
}

/// Link pnpm's own commands as shims of the pnpm executable that `pnpm
/// setup` installs, and return the names linked, for the rest of the bin
/// selection to leave alone. A command gets a shim when the package declares
/// it and it wins the bin selection. A package named `pnpm` whose `pnpm` bin
/// is a script gets none.
fn link_pnpm_cli(
    pkgs: &[PackageBinSource],
    global_bin_dir: &Path,
    bins_to_skip: &HashSet<String>,
) -> miette::Result<HashSet<String>> {
    let chosen = choose_bins::<CmdShimHost>(pkgs, bins_to_skip);
    let mut linked = HashSet::new();
    for pkg in pkgs {
        let Some(executable) = pnpm_cli_executable(pkg) else {
            continue;
        };
        let names: Vec<&str> = chosen
            .iter()
            .filter(|(command, owner)| {
                owner.location == pkg.location && PNPM_SHIM_NAMES.contains(&command.name.as_str())
            })
            .map(|(command, _)| command.name.as_str())
            .collect();
        // The command may run from one of these, as a shim waiting for the
        // engine. A running one stays retired even when publishing fails:
        // the activation's backup restores the old shims, and a running one
        // put back here would block that.
        let retired =
            if cfg!(windows) { retire_executables(global_bin_dir, &names)? } else { Vec::new() };
        let published = link_pnpm_shims(global_bin_dir, &executable, names.iter().copied())
            .into_diagnostic()
            .wrap_err("link the pnpm shims");
        discard_retired(retired)?;
        published?;
        linked.extend(names.into_iter().map(str::to_string));
    }
    Ok(linked)
}

/// The native executable behind the `pnpm` bin of `pkg`, when `pkg` is a
/// pnpm CLI that serves its own shims.
fn pnpm_cli_executable(pkg: &PackageBinSource) -> Option<PathBuf> {
    let field = |name| pkg.manifest.get(name).and_then(serde_json::Value::as_str);
    if field("name") != Some("pnpm") || !field("version").is_some_and(serves_pnpm_shims) {
        return None;
    }
    get_bins_from_package_manifest::<CmdShimHost>(&pkg.manifest, &pkg.location)
        .into_iter()
        .find(|bin| bin.name == "pnpm")
        .map(|bin| bin.path)
        .filter(|path| is_native_executable(path))
}

/// Whether `pkg`'s bins dispatch to the version a project pins: a package
/// manager or runtime whose shim is enabled. A runtime name only counts when
/// the runtime was installed through `tool:` or `runtime:`.
fn is_context_aware(
    pkg: &PackageBinSource,
    config: &Config,
    newly_enabled: &BTreeSet<String>,
    dependencies: &[(String, String)],
) -> bool {
    let Some(name) = pkg.manifest.get("name").and_then(serde_json::Value::as_str) else {
        return false;
    };
    (config.global_shims.is_enabled(name) || newly_enabled.contains(name))
        && (!pnpm_package_manifest::is_runtime_alias(name)
            || dependencies
                .iter()
                .any(|(alias, spec)| alias == name && is_tool_specifier(spec)))
}

/// The directories a global group's registry tools can be installed in,
/// relative to the group: at their link under the tools directory, or at
/// their alias for a group an earlier pnpm installed.
pub(super) fn registry_tool_dirs(dependencies: &[(String, String)]) -> Vec<PathBuf> {
    let modules_dir = Path::new("node_modules");
    dependencies
        .iter()
        .filter(|(_, spec)| RegistryToolRequest::parse(spec).is_some())
        .flat_map(|(alias, _)| {
            [
                modules_dir.join(pnpm_package_manifest::TOOLS_DIR).join(alias),
                modules_dir.join(alias),
            ]
        })
        .collect()
}

/// Link the commands that an `aqua:` or `gh-release:` tool of `pkgs` provides as
/// executables, Cargo cannot start a `.cmd` file as a subcommand on Windows.
/// Each command goes to the package that [`choose_bins`] picks from all of
/// `pkgs`, so a tool never takes a command another package wins. Returns the
/// names of the linked commands, and the packages of `pkgs` that are not tools.
fn link_registry_tool_commands(
    pkgs: &[PackageBinSource],
    dependencies: &[(String, String)],
    global_bin_dir: &Path,
    bins_to_skip: &HashSet<String>,
) -> miette::Result<(HashSet<String>, Vec<PackageBinSource>)> {
    let tool_dirs = registry_tool_dirs(dependencies);
    let is_tool = |pkg: &PackageBinSource| {
        tool_dirs
            .iter()
            .any(|dir| pkg.location.ends_with(dir))
    };
    let mut linked = HashSet::new();
    for (command, _) in
        choose_bins::<CmdShimHost>(pkgs, bins_to_skip).into_iter().filter(|(_, pkg)| is_tool(pkg))
    {
        // A command extracted from a ZIP archive may lack its executable bits,
        // and the shim runs the file directly.
        <CmdShimHost as FsEnsureExecutableBits>::ensure_executable_bits(&command.path, None)
            .into_diagnostic()
            .wrap_err_with(|| format!("make {} executable", command.path.display()))?;
        install_native_shim(global_bin_dir, &command.name, &ShimTarget::Executable(command.path))
            .into_diagnostic()
            .wrap_err_with(|| format!("install the {} shim", command.name))?;
        linked.insert(command.name);
    }
    let packages = pkgs
        .iter()
        .filter(|pkg| !is_tool(pkg))
        .cloned()
        .collect();
    Ok((linked, packages))
}

/// Direct shims put the group's hidden hoisted modules dir on `NODE_PATH`,
/// addressed through `hash_link` like the shim targets. A package in the
/// global virtual store cannot reach that dir by walking up.
fn direct_shim_options(config: &Config, hash_link: &Path) -> LinkBinsOptions {
    LinkBinsOptions {
        extra_node_paths: hoisted_node_paths(
            config,
            config.node_linker,
            &group_install_state_dir(hash_link),
        ),
        ..LinkBinsOptions::default()
    }
}

pub(super) fn unprotected_bin_names(
    groups: &[GlobalPackageBinSnapshot],
    protected: &HashSet<String>,
) -> HashSet<String> {
    groups
        .iter()
        .flat_map(|group| group.bin_names.iter().cloned())
        .filter(|bin| !protected.contains(bin))
        .collect()
}

pub(super) fn check_virtual_shim_conflicts(
    packages: &[PackageBinSource],
    global_bin_dir: &Path,
) -> miette::Result<()> {
    let providers_by_bin = package_bin_providers(packages);
    if providers_by_bin.is_empty() {
        return Ok(());
    }
    let restoration_owners = virtual_shim_restoration_owners(global_bin_dir)?;
    for (bin, providers) in providers_by_bin {
        let bin_path = global_bin_dir.join(&bin);
        let owner = virtual_shim_owner(&bin_path)
            .into_diagnostic()
            .wrap_err_with(|| format!("inspect global bin at {}", bin_path.display()))?;
        let owner = owner
            .as_ref()
            .or_else(|| restoration_owners.get(&bin));
        let Some(owner) = owner else { continue };
        if providers.len() == 1 && providers.contains(owner) {
            continue;
        }
        return Err(GlobalError::VirtualShimBinConflict {
            packages: providers
                .into_iter()
                .collect::<Vec<_>>()
                .join(", "),
            bin,
            shim_package: owner.clone(),
        }
        .into());
    }
    Ok(())
}

pub(super) fn package_bin_providers(
    packages: &[PackageBinSource],
) -> HashMap<String, BTreeSet<String>> {
    let mut providers_by_bin: HashMap<String, BTreeSet<String>> = HashMap::new();
    for package in packages {
        let package_name = package.manifest
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        for command in pnpm_cmd_shim::get_bins_from_package_manifest::<CmdShimHost>(
            &package.manifest,
            &package.location,
        ) {
            providers_by_bin
                .entry(command.name)
                .or_default()
                .insert(package_name.to_string());
        }
    }
    providers_by_bin
}

pub(super) fn virtual_shims_to_restore(
    groups: &[GlobalPackageBinSnapshot],
    global_bin_dir: &Path,
    protected: &HashSet<String>,
    enabled: &GlobalShims,
) -> miette::Result<BTreeMap<String, BTreeSet<String>>> {
    let mut shims = BTreeMap::<String, BTreeSet<String>>::new();
    for group in groups {
        for package in read_installed_packages(&group.info.install_dir) {
            add_package_shims_to_restore(&package, global_bin_dir, protected, enabled, &mut shims)?;
        }
    }
    Ok(shims)
}

/// Record the shims one replaced package had recorded, minus those the
/// replacement or another group now occupies.
fn add_package_shims_to_restore(
    package: &pnpm_cmd_shim::PackageBinSource,
    global_bin_dir: &Path,
    protected: &HashSet<String>,
    enabled: &GlobalShims,
    shims: &mut BTreeMap<String, BTreeSet<String>>,
) -> miette::Result<()> {
    let Some(package_name) = package.manifest.get("name").and_then(serde_json::Value::as_str)
    else {
        return Ok(());
    };
    if !enabled.is_enabled(package_name) {
        return Ok(());
    }
    let recorded = virtual_shim_bins_to_restore(global_bin_dir, package_name)?
        .into_iter()
        .collect::<HashSet<_>>();
    for command in pnpm_cmd_shim::get_bins_from_package_manifest::<CmdShimHost>(
        &package.manifest,
        &package.location,
    ) {
        if recorded.contains(&command.name) && !protected.contains(&command.name) {
            shims
                .entry(package_name.to_string())
                .or_default()
                .insert(command.name);
        }
    }
    Ok(())
}

pub(super) struct ReplacedGlobalBinPlan {
    pub(super) shims_to_restore: BTreeMap<String, BTreeSet<String>>,
    pub(super) affected_bin_names: HashSet<String>,
}

impl ReplacedGlobalBinPlan {
    pub(super) fn restored_bin_names(&self) -> HashSet<String> {
        self.shims_to_restore
            .values()
            .flatten()
            .cloned()
            .collect()
    }
}

pub(super) fn plan_replaced_global_bins(
    groups: &[GlobalPackageBinSnapshot],
    global_bin_dir: &Path,
    prospective_bins: &HashSet<String>,
    protected_bins: &HashSet<String>,
    enabled: &GlobalShims,
) -> miette::Result<ReplacedGlobalBinPlan> {
    let occupied_bins = prospective_bins
        .union(protected_bins)
        .cloned()
        .collect::<HashSet<_>>();
    let shims_to_restore =
        virtual_shims_to_restore(groups, global_bin_dir, &occupied_bins, enabled)?;
    let affected_bin_names = groups
        .iter()
        .flat_map(|group| group.bin_names.iter().cloned())
        .filter(|bin| !occupied_bins.contains(bin))
        .collect();
    Ok(ReplacedGlobalBinPlan { shims_to_restore, affected_bin_names })
}

pub(super) fn restore_virtual_shims(
    shims_to_restore: &BTreeMap<String, BTreeSet<String>>,
    global_bin_dir: &Path,
) -> miette::Result<()> {
    for (package, bins) in shims_to_restore {
        for bin in bins {
            install_native_shim(global_bin_dir, bin, &ShimTarget::Virtual(package.clone()))
                .into_diagnostic()
                .wrap_err_with(|| format!("restore the {package} shims"))?;
        }
    }
    Ok(())
}

/// The relevant bin names provided by global package groups other than those
/// in `exclude_hashes`.
pub(super) fn bin_names_of_other_groups(
    global_pkg_dir: &Path,
    exclude_hashes: &HashSet<String>,
    bin_names_to_protect: &HashSet<String>,
) -> miette::Result<HashSet<String>> {
    if bin_names_to_protect.is_empty() {
        return Ok(HashSet::new());
    }
    let mut names = HashSet::new();
    for pkg in scan_global_packages(global_pkg_dir).into_diagnostic()? {
        if exclude_hashes.contains(&pkg.hash) {
            continue;
        }
        for bin in get_installed_bin_names(&pkg).map_err(miette::Report::new)? {
            if bin_names_to_protect.contains(&bin) {
                names.insert(bin);
            }
        }
    }
    Ok(names)
}
