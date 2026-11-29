//! The slots of a crate's executables in the global bin directory.

use super::{
    BIN_DIR,
    CrateRecord,
    InstalledCrate,
    PROTOCOL,
    installed_crates,
};
use crate::{
    cli_args::global::{
        CmdShimHost,
        GlobalError,
        LinkBinsOptions,
        remove::FsGlobalRemoval,
        shims::package_bin_providers,
    },
    shim_dispatch::{
        ShimTarget,
        install_native_shim,
    },
};
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_cmd_shim::{
    PackageBinSource,
    link_bins_of_packages_with_excludes,
};
use pnpm_global::{
    GlobalBinConflictError,
    bin_slot_exists,
};
use pnpm_rust_toolchain::InstalledRustup;
use std::{
    collections::HashSet,
    env::consts::EXE_SUFFIX,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// Link the executables of the crate at `link` the way a package's bins are
/// linked.
pub(super) fn link_bins(
    global_bin_dir: &Path,
    link: PathBuf,
    record: &CrateRecord,
) -> miette::Result<()> {
    link_bins_of_packages_with_excludes::<CmdShimHost>(
        &[bin_source(link, record)],
        global_bin_dir,
        &HashSet::new(),
        &LinkBinsOptions::default(),
    )
    .map_err(miette::Report::new)
    .wrap_err("link the executables of the crate")
}

/// Link the executables of the crate at `link` as shims that run them with
/// `rustup`. A shim is an executable, which is what Cargo and rustc look for
/// when they run a subcommand or a linker.
pub(super) fn link_bins_with_rustup(
    global_bin_dir: &Path,
    link: &Path,
    record: &CrateRecord,
    rustup: &InstalledRustup,
) -> miette::Result<()> {
    for bin in &record.bins {
        let target = link
            .join(BIN_DIR)
            .join(format!("{bin}{EXE_SUFFIX}"));
        let target = ShimTarget::WithRustup { rustup: rustup.dir.clone(), target };
        install_native_shim(global_bin_dir, bin, &target)
            .into_diagnostic()
            .wrap_err_with(|| format!("install the {bin} shim"))?;
    }
    Ok(())
}

/// A crate takes no bin slot that anything else holds: it has no name of its
/// own to claim one with, as a package has for the bin named after it.
pub(super) fn check_bins_free(
    global_bin_dir: &Path,
    record: &CrateRecord,
    previous: Option<&InstalledCrate>,
) -> miette::Result<()> {
    let taken = record.bins
        .iter()
        .filter(|bin| !previous.is_some_and(|previous| previous.record.bins.contains(bin)))
        .find(|bin| bin_slot_exists(global_bin_dir, bin));
    match taken {
        Some(bin) => {
            Err(GlobalError::CrateBinConflict { name: record.name.clone(), bin: bin.clone() }.into(
            ))
        }
        None => Ok(()),
    }
}

/// Fail when a package being installed globally brings a bin that an
/// installed crate holds.
pub(in crate::cli_args::global) fn check_crate_bin_conflicts(
    global_pkg_dir: &Path,
    packages: &[PackageBinSource],
) -> miette::Result<()> {
    let providers = package_bin_providers(packages);
    if providers.is_empty() {
        return Ok(());
    }
    for installed in installed_crates(global_pkg_dir)? {
        let Some(bin) = installed.record.bins
            .iter()
            .find(|bin| providers.contains_key(*bin))
        else {
            continue;
        };
        let alias = format!("{PROTOCOL}{}", installed.record.name);
        return Err(GlobalBinConflictError {
            bin_name: bin.clone(),
            conflict_display: format!(r#""{alias}""#),
            alias,
        }
        .into());
    }
    Ok(())
}

pub(super) fn remove_bin_slots<'a>(
    global_bin_dir: &Path,
    bins: impl IntoIterator<Item = &'a String>,
) -> miette::Result<()> {
    for bin in bins {
        let slot = global_bin_dir.join(bin);
        <CmdShimHost as FsGlobalRemoval>::remove_bin_slot(&slot)
            .into_diagnostic()
            .wrap_err_with(|| format!("remove {}", slot.display()))?;
    }
    Ok(())
}

/// The executables of the crate at `link` as the bins of a package, which is
/// what links bins into the global bin directory.
fn bin_source(link: PathBuf, record: &CrateRecord) -> PackageBinSource {
    let bins: serde_json::Map<String, serde_json::Value> = record.bins
        .iter()
        .map(|bin| (bin.clone(), format!("{BIN_DIR}/{bin}{EXE_SUFFIX}").into()))
        .collect();
    let manifest = serde_json::json!({ "name": record.name, "bin": bins });
    PackageBinSource::new(link, Arc::new(manifest))
}
