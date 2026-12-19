//! `pnpm shim`: manage context-aware global shims.
//!
//! A shim pnpm links for a globally installed package defers to the
//! project's own copy when there is one. These shims have no global
//! install behind them at all: they exist only to let a project decide
//! what runs. That is what makes `yarn` work in a Yarn project on a
//! machine that has only pnpm, the shim resolves the project's
//! `packageManager` pin and provisions it.
//!
//! Creating one is deliberate. Nothing here happens as a side effect of
//! `pnpm setup` or an install: a shim shadows whatever the user's `PATH`
//! resolved before it, so it is added only when asked for.

pub(crate) use policy::record_package_manager_shims;
pub(crate) use virtual_state::record_virtual_shim_state;

mod policy;
mod virtual_state;
use virtual_state::{
    read_virtual_shim_state,
    remove_virtual_shim_state,
    virtual_shim_state_path,
};

use crate::{
    cli_args::global_bin_lock::acquire_global_bin_lock,
    config_deps,
    engine_pm::channel::PackageManager,
    shim_dispatch::{
        ShimTarget,
        install_native_shim,
        migrate_legacy_shims,
        native_shim_target,
        native_shims,
        refresh_native_shims,
        remove_native_shim,
        rust_toolchain::{
            RUST_SHIM_BINS,
            RUST_SHIM_PACKAGE,
            remove_global_toolchain,
        },
    },
};
use clap::Args;
use derive_more::{
    Display,
    Error,
};
use miette::{
    Context,
    Diagnostic,
    IntoDiagnostic,
};
use pnpm_cmd_shim::{
    Host as CmdShimHost,
    get_bins_from_package_manifest,
};
use pnpm_config::{
    Config,
    NamedShimPolicy,
    ShimPolicyValue,
};
use pnpm_global::bin_slot_exists;

use policy::{
    clear_policy,
    global_config_dir,
    set_policy,
    shims_disabled_globally,
    would_dispatch,
};
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fmt::Write as _,
    fs,
    io,
    path::Path,
};

const MAX_VIRTUAL_SHIM_METADATA_BYTES: u64 = 64 * 1024;
const VIRTUAL_SHIM_STATE_PREFIX: &str = ".pnpm-shim-v1-virtual-";

/// A global install replaces the target-less shim body, so this record
/// preserves whether `pnpm shim add` should be restored after uninstall.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VirtualShimState {
    package: String,
    bins: Vec<String>,
}

/// Errors specific to `pnpm shim`. The codes carry the shared
/// `ERR_PNPM_` prefix.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum ShimError {
    #[display("Please specify the subcommand")]
    #[diagnostic(
        code(ERR_PNPM_SHIM_NO_SUBCOMMAND),
        help("Usage: pnpm shim add|rm|ls|refresh [package...]")
    )]
    NoSubcommand,

    #[display("Unknown subcommand: {subcommand}")]
    #[diagnostic(
        code(ERR_PNPM_SHIM_UNKNOWN_SUBCOMMAND),
        help("Usage: pnpm shim add|rm|ls|refresh [package...]")
    )]
    UnknownSubcommand {
        #[error(not(source))]
        subcommand: String,
    },

    #[display("Please specify at least one package")]
    #[diagnostic(code(ERR_PNPM_SHIM_NO_PACKAGE))]
    NoPackage,

    #[display("pnpm shim refresh does not accept package arguments")]
    #[diagnostic(code(ERR_PNPM_SHIM_REFRESH_WITH_PACKAGES), help("Usage: pnpm shim refresh"))]
    RefreshWithPackages,

    #[display("Unable to find the global bin directory")]
    #[diagnostic(
        code(ERR_PNPM_NO_GLOBAL_BIN_DIR),
        help(
            r#"Run "pnpm setup" to create it automatically, or set the global-bin-dir setting, or the PNPM_HOME env variable."#
        )
    )]
    NoGlobalDir,

    #[display("Cannot create a shim: globalShims is set to false")]
    #[diagnostic(
        code(ERR_PNPM_SHIMS_DISABLED),
        help(
            r#"That setting turns every context-aware shim off, so the shim would sit on PATH doing nothing. Remove it from the global config.yaml, or set "globalShims: true", and add the shim again."#
        )
    )]
    ShimsDisabled,

    #[display("Cannot create a shim for {package}: {bin} is already in the global bin directory")]
    #[diagnostic(
        code(ERR_PNPM_SHIM_BIN_CONFLICT),
        help(
            r#"Another package already provides that command. Remove it with "pnpm remove -g <package>", or remove its shim with "pnpm shim rm <package>"."#
        )
    )]
    BinConflict {
        #[error(not(source))]
        package: String,
        bin: String,
    },

    #[display("Cannot find the bins of {package}")]
    #[diagnostic(
        code(ERR_PNPM_SHIM_NO_BINS),
        help("A shim can only be created for a package that publishes at least one bin.")
    )]
    NoBins {
        #[error(not(source))]
        package: String,
    },
}

#[derive(Debug, Args)]
pub struct ShimArgs {
    /// The subcommand (`add`, `rm`, `ls`, `refresh`) and the packages it applies to.
    pub params: Vec<String>,
}

struct VirtualShimPublication<'a> {
    config: &'a Config,
    bin_dir: &'a Path,
    package: &'a str,
    bins: &'a [String],
}

impl ShimArgs {
    /// Returns what to print; the caller writes it.
    pub async fn run(self, config: &'static Config) -> miette::Result<String> {
        let (subcommand, packages) = self.params.split_first().ok_or(ShimError::NoSubcommand)?;
        let bin_dir = config.global_bin.clone().ok_or(ShimError::NoGlobalDir)?;
        match subcommand.as_str() {
            "add" => add_shims(config, &bin_dir, packages).await,
            "rm" | "remove" | "uninstall" => remove(config, &bin_dir, packages),
            "ls" | "list" => Ok(list(config, &bin_dir)),
            "refresh" => refresh(&bin_dir, packages),
            other => Err(ShimError::UnknownSubcommand { subcommand: other.to_string() }.into()),
        }
    }
}

/// Fail as [`add_shims`] would for `package`'s `bins` on what the global
/// configuration and bin directory hold now, for a caller with expensive
/// work to do before it adds them.
pub(crate) fn check_shims_addable(
    config: &Config,
    bin_dir: &Path,
    package: &str,
    bins: &[&str],
) -> miette::Result<()> {
    if shims_disabled_globally(&global_config_dir(config)?)? || !would_dispatch(config, package)? {
        return Err(ShimError::ShimsDisabled.into());
    }
    match bins.iter().find(|bin| taken_by_another(bin_dir, bin, package)) {
        Some(bin) => {
            Err(ShimError::BinConflict { package: package.to_string(), bin: (*bin).to_string() }
                .into())
        }
        None => Ok(()),
    }
}

/// Link the shims for every package in `packages` and record the opt-in.
pub(crate) async fn add_shims(
    config: &'static Config,
    bin_dir: &Path,
    packages: &[String],
) -> miette::Result<String> {
    if packages.is_empty() {
        return Err(ShimError::NoPackage.into());
    }
    // Writing the opt-in would replace that global off switch with a
    // record of its own, turning the shims it disables back on.
    if shims_disabled_globally(&global_config_dir(config)?)? {
        return Err(ShimError::ShimsDisabled.into());
    }
    for package in packages {
        if !would_dispatch(config, package)? {
            return Err(ShimError::ShimsDisabled.into());
        }
    }
    // The global bin directory is `pnpm setup`'s to create, and a shim can
    // be the first thing that ever goes in it.
    fs::create_dir_all(bin_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("create {}", bin_dir.display()))?;
    // Registry lookups happen before the lock, so no other global-bin
    // writer waits on the network.
    let mut bins_by_package = Vec::with_capacity(packages.len());
    for package in packages {
        bins_by_package.push((package, bins_of(config, package).await?));
    }
    let _global_bin_lock = acquire_global_bin_lock(bin_dir)?;
    // A legacy shim for the same package is only recognized as its own
    // once migrated, so migrate before the slot check.
    migrate_legacy_shims(bin_dir).into_diagnostic().wrap_err("migrate the global shims")?;
    let mut report = String::new();
    for (package, bins) in bins_by_package {
        // A bin already in the global bin directory belongs to something
        // else, a globally installed package, or another shim. Replacing
        // it would take a working command away, and `pnpm shim rm` would
        // then delete it rather than give it back.
        if let Some(bin) = bins.iter().find(|bin| taken_by_another(bin_dir, bin, package)) {
            return Err(
                ShimError::BinConflict { package: package.clone(), bin: bin.clone() }.into()
            );
        }
        publish_virtual_shims(&VirtualShimPublication { config, bin_dir, package, bins: &bins })?;
        writeln!(report, "Added {} for {package}", bins.join(", ")).unwrap();
    }
    Ok(report)
}

fn publish_virtual_shims(publication: &VirtualShimPublication<'_>) -> miette::Result<()> {
    let VirtualShimPublication { config, bin_dir, package, bins } = *publication;
    // Commit the governing records first. If publishing a shim later
    // fails, a retry can repair it without rollback racing a process
    // that replaced the public bin slot.
    set_policy(config, package.to_string(), ShimPolicyValue::Named(NamedShimPolicy::Auto))?;
    record_virtual_shim_state(bin_dir, package, bins.to_vec())?;
    for bin in bins {
        install_native_shim(bin_dir, bin, &ShimTarget::Virtual(package.to_string()))
            .into_diagnostic()
            .wrap_err_with(|| format!("link the {package} shims"))?;
    }
    Ok(())
}

/// Remove the shims for every package in `packages`, and with them the
/// opt-in that created them.
fn remove(config: &Config, bin_dir: &Path, packages: &[String]) -> miette::Result<String> {
    if packages.is_empty() {
        return Err(ShimError::NoPackage.into());
    }
    let mut report = String::new();
    for (package, bins) in remove_shims(config, bin_dir, packages)? {
        if bins.is_empty() {
            writeln!(report, "No shims for {package}").unwrap();
        } else {
            writeln!(report, "Removed {} for {package}", bins.join(", ")).unwrap();
        }
    }
    Ok(report)
}

/// Remove the shims for every package in `packages`, and with them the
/// opt-in that created them. Returns the bins removed for each package.
pub(crate) fn remove_shims<'a>(
    config: &Config,
    bin_dir: &Path,
    packages: &'a [String],
) -> miette::Result<Vec<(&'a str, Vec<String>)>> {
    let _global_bin_lock = acquire_global_bin_lock(bin_dir)?;
    // A legacy shim is only listed once migrated.
    migrate_legacy_shims(bin_dir).into_diagnostic().wrap_err("migrate the global shims")?;
    let mut removed = Vec::with_capacity(packages.len());
    for package in packages {
        let bins = installed_shims(bin_dir, package);
        for bin in &bins {
            remove_native_shim(bin_dir, bin)
                .into_diagnostic()
                .wrap_err_with(|| format!("remove the {bin} shim"))?;
        }
        remove_virtual_shim_state(bin_dir, package)?;
        clear_policy(config, package)?;
        // Without its shims, the global Rust toolchain has nothing to run it.
        if package == RUST_SHIM_PACKAGE {
            remove_global_toolchain(bin_dir)
                .into_diagnostic()
                .wrap_err("remove the global Rust toolchain record")?;
        }
        removed.push((package.as_str(), bins));
    }
    Ok(removed)
}

/// Report every target-less shim in the global bin directory, with the
/// policy that governs it.
fn list(config: &Config, bin_dir: &Path) -> String {
    let mut packages: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (bin, package) in virtual_shims(bin_dir) {
        packages
            .entry(package)
            .or_default()
            .push(bin);
    }
    if packages.is_empty() {
        return "No shims. Add one with \"pnpm shim add <package>\".\n".to_string();
    }
    let mut report = String::new();
    for (package, mut bins) in packages {
        bins.sort();
        let policy = config.global_shims.policy(&package);
        writeln!(report, "{package} ({}): {}", policy.as_str(), bins.join(", ")).unwrap();
    }
    report
}

fn refresh(bin_dir: &Path, packages: &[String]) -> miette::Result<String> {
    if !packages.is_empty() {
        return Err(ShimError::RefreshWithPackages.into());
    }
    #[cfg(target_os = "wasi")]
    return Err(miette::miette!("pnpm shim refresh is not supported on WASI builds"));
    #[cfg(not(target_os = "wasi"))]
    {
        let executable = pnpm_executor::current_executable()
            .into_diagnostic()
            .wrap_err("locate the pnpm executable")?;
        let _global_bin_lock = acquire_global_bin_lock(bin_dir)?;
        refresh_native_shims(&executable, bin_dir)
            .into_diagnostic()
            .wrap_err_with(|| format!("refresh the global shims in {}", bin_dir.display()))?;
        Ok("Refreshed the global shims\n".to_string())
    }
}

/// The bins a shim for `package` should carry.
///
/// The package managers pnpm provisions are known up front, down to the
/// aliases a given release may not list (`yarnpkg`, `npx`), and so are the
/// tools of a Rust toolchain, so they need no lookup. Anything else is read from the package's own published
/// manifest.
async fn bins_of(config: &'static Config, package: &str) -> miette::Result<Vec<String>> {
    if package == RUST_SHIM_PACKAGE {
        return Ok(RUST_SHIM_BINS
            .iter()
            .map(|bin| (*bin).to_string())
            .collect());
    }
    if let Some(pm) = PackageManager::parse(package) {
        return Ok(pm
            .bins()
            .iter()
            .map(|bin| (*bin).to_string())
            .collect());
    }
    let resolved = config_deps::resolve_engine_version(config, package, "latest").await?;
    let manifest = resolved
        .and_then(|resolved| resolved.manifest)
        .ok_or_else(|| ShimError::NoBins { package: package.to_string() })?;
    // The manifest came off the registry, so there is no package directory
    // to walk: only the `bin` field can answer, which is what every
    // package that publishes a command sets.
    let bins = get_bins_from_package_manifest::<CmdShimHost>(&manifest, Path::new(""));
    if bins.is_empty() {
        return Err(ShimError::NoBins { package: package.to_string() }.into());
    }
    Ok(bins
        .into_iter()
        .map(|bin| bin.name)
        .collect())
}

/// Whether `bin` is occupied in `bin_dir` by anything other than
/// `package`'s own shim, which [`add_shims`] rewrites freely.
fn taken_by_another(bin_dir: &Path, bin: &str, package: &str) -> bool {
    bin_slot_exists(bin_dir, bin)
        && virtual_shim_owner(&bin_dir.join(bin))
            .ok()
            .flatten()
            .is_none_or(|owner| owner != package)
}

/// The bins in `bin_dir` whose shim stands for `package`.
fn installed_shims(bin_dir: &Path, package: &str) -> Vec<String> {
    virtual_shims(bin_dir)
        .filter(|(_, owner)| owner == package)
        .map(|(bin, _)| bin)
        .collect()
}

/// Every target-less shim in `bin_dir`, as `(bin name, package)`, in bin
/// name order.
///
/// Active shims are read from their recorded targets rather than
/// inferred from restoration state. The state only remembers an explicit
/// opt-in while a global package occupies the public bin slot.
fn virtual_shims(bin_dir: &Path) -> impl Iterator<Item = (String, String)> + use<'_> {
    native_shims(bin_dir)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|bin| {
            let package = virtual_shim_owner(&bin_dir.join(&bin)).ok().flatten()?;
            Some((bin, package))
        })
}

/// The package the target-less shim at `path` stands for; `None` for an
/// installed shim, a direct shim, or an empty slot.
pub(crate) fn virtual_shim_owner(path: &Path) -> io::Result<Option<String>> {
    let (Some(bin_dir), Some(name)) = (path.parent(), path.file_name().and_then(OsStr::to_str))
    else {
        return Ok(None);
    };
    Ok(native_shim_target(bin_dir, name)?
        .and_then(|target| target.virtual_package().map(str::to_string)))
}

pub(crate) fn virtual_shim_bins_to_restore(
    bin_dir: &Path,
    package: &str,
) -> miette::Result<Vec<String>> {
    let path = virtual_shim_state_path(bin_dir, package);
    let Some(state) = read_virtual_shim_state(&path)? else { return Ok(Vec::new()) };
    if state.package != package {
        let path_display = path.display();
        return Err(miette::miette!(
            "Virtual shim state at {} belongs to {}, not {package}",
            path_display,
            state.package,
        ));
    }
    Ok(state.bins)
}

pub(crate) fn virtual_shim_restoration_owners(
    bin_dir: &Path,
) -> miette::Result<BTreeMap<String, String>> {
    let entries = match fs::read_dir(bin_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => {
            return Err(error)
                .into_diagnostic()
                .wrap_err_with(|| format!("scan virtual shim state in {}", bin_dir.display()));
        }
    };
    let mut owners = BTreeMap::new();
    for entry in entries {
        let entry = entry
            .into_diagnostic()
            .wrap_err_with(|| format!("scan virtual shim state in {}", bin_dir.display()))?;
        let Some(state) = virtual_shim_state_of_entry(bin_dir, &entry)? else {
            continue;
        };
        claim_restoration_bins(&mut owners, state)?;
    }
    Ok(owners)
}

/// The virtual shim state a `bin_dir` entry records, or `None` when the
/// entry is not one of those state files.
fn virtual_shim_state_of_entry(
    bin_dir: &Path,
    entry: &fs::DirEntry,
) -> miette::Result<Option<VirtualShimState>> {
    let file_name = entry.file_name();
    let Some(file_name) = file_name.to_str() else {
        return Ok(None);
    };
    if !file_name.starts_with(VIRTUAL_SHIM_STATE_PREFIX) || !file_name.ends_with(".json") {
        return Ok(None);
    }
    let path = entry.path();
    let Some(state) = read_virtual_shim_state(&path)? else { return Ok(None) };
    if virtual_shim_state_path(bin_dir, &state.package) != path {
        let path_display = path.display();
        return Err(miette::miette!(
            "Virtual shim state at {} has an invalid package owner",
            path_display,
        ));
    }
    Ok(Some(state))
}

/// Record `state`'s package as the owner of every bin it restores,
/// rejecting a bin that two packages both claim.
fn claim_restoration_bins(
    owners: &mut BTreeMap<String, String>,
    state: VirtualShimState,
) -> miette::Result<()> {
    for bin in state.bins {
        if let Some(owner) = owners.get(&bin)
            && owner != &state.package
        {
            return Err(miette::miette!(
                "Virtual shim state for {bin} is claimed by both {owner} and {}",
                state.package,
            ));
        }
        owners.insert(bin, state.package.clone());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
