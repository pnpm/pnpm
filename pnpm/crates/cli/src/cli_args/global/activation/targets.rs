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
    FsWalkFiles,
    PackageBinSource,
    choose_bins,
};
use std::{
    collections::{
        BTreeMap,
        HashSet,
    },
    path::PathBuf,
};

#[derive(Debug, Display, Error, Diagnostic)]
#[display("Global bin targets disappeared during activation: {}", bin_names.join(", "))]
#[diagnostic(code(ERR_PNPM_GLOBAL_BIN_TARGET_MISSING))]
struct MissingTargetsError {
    bin_names: Vec<String>,
}

#[derive(Clone, Copy)]
pub(in super::super) struct ActivationBinSets<'a> {
    pub(in super::super) extra: &'a HashSet<String>,
    pub(in super::super) required: &'a HashSet<String>,
}

pub(super) fn get_actual_bins<Sys: FsWalkFiles>(
    packages: &[PackageBinSource],
    bins_to_skip: &HashSet<String>,
) -> miette::Result<BTreeMap<String, PathBuf>> {
    let mut actual_bins = BTreeMap::new();
    for (command, _) in choose_bins::<Sys>(packages, bins_to_skip) {
        if command.path
            .try_exists()
            .into_diagnostic()
            .wrap_err_with(|| format!("inspect global bin target at {}", command.path.display()))?
        {
            actual_bins.insert(command.name, command.path);
        }
    }
    Ok(actual_bins)
}

pub(in super::super) fn get_actual_bin_names<Sys: FsWalkFiles>(
    packages: &[PackageBinSource],
    bins_to_skip: &HashSet<String>,
) -> miette::Result<HashSet<String>> {
    Ok(get_actual_bins::<Sys>(packages, bins_to_skip)?.into_keys().collect())
}

pub(super) fn ensure_required_bin_targets(
    required_bin_names: &HashSet<String>,
    actual_bins: &BTreeMap<String, PathBuf>,
) -> miette::Result<()> {
    let mut actual_bin_names = HashSet::new();
    for name in required_bin_names {
        let Some(path) = actual_bins.get(name) else { continue };
        if path
            .try_exists()
            .into_diagnostic()
            .wrap_err_with(|| format!("inspect global bin target at {}", path.display()))?
        {
            actual_bin_names.insert(name.clone());
        }
    }
    ensure_required_bin_names(required_bin_names, &actual_bin_names)
}

pub(super) fn ensure_required_bin_names(
    required_bin_names: &HashSet<String>,
    actual_bin_names: &HashSet<String>,
) -> miette::Result<()> {
    let mut missing = required_bin_names
        .difference(actual_bin_names)
        .cloned()
        .collect::<Vec<_>>();
    missing.sort();
    if missing.is_empty() { Ok(()) } else { Err(MissingTargetsError { bin_names: missing }.into()) }
}
