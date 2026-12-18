#[cfg(not(target_family = "wasm"))]
pub(crate) use prompt::{
    confirm,
    prompt_for_choices,
};
pub(crate) use prompt::{
    disambiguated_labels,
    hidden_selector,
    is_printable_selector,
};
pub(crate) use store::{
    ApprovalStore,
    GlobalPackagesStore,
    load_global_packages_config,
    load_legacy_global_settings,
};
#[cfg(target_family = "wasm")]
pub(crate) use wasm::{
    confirm,
    prompt_for_choices,
};

mod prompt;
mod store;
#[cfg(target_family = "wasm")]
mod wasm;

use crate::cli_args::permissions::{
    ApproveArgs,
    ApproveCommand,
};
use clap::Args;
use derive_more::{
    Display,
    Error,
};
use miette::{
    Diagnostic,
    IntoDiagnostic,
};
use pnpm_config::{
    Config,
    PermissionCapability,
};
use pnpm_deps_restorer::AllowBuildPolicy;
use pnpm_package_manager::{
    allow_build_key_from_ignored_build,
    parse_allow_build_selector,
};
use std::collections::HashMap;

/// Approve or deny the build scripts of dependencies. Same as `pnpm
/// permissions approve --capability=build`.
#[derive(Debug, Args)]
pub struct ApproveBuildsArgs {
    /// Packages to approve (`<pkg>`) or deny (`!<pkg>`). With no packages,
    /// the packages awaiting approval are chosen interactively.
    pub packages: Vec<String>,

    /// Approve all pending dependencies without interactive prompts.
    #[clap(long)]
    pub all: bool,

    /// Approve builds for globally installed packages.
    #[clap(short = 'g', long)]
    pub global: bool,
}

/// Errors specific to `approve-builds`. Codes match pnpm's
/// `ERR_PNPM_APPROVE_BUILDS_*` set.
#[derive(Debug, Display, Error, Diagnostic)]
pub(crate) enum ApproveBuildsError {
    #[display("Cannot use --all with positional arguments")]
    #[diagnostic(code(ERR_PNPM_APPROVE_BUILDS_ALL_WITH_ARGS))]
    AllWithArgs,

    #[display(
        "A package name is missing from the arguments. Please specify the package name(s) to approve (`<pkg>`) or deny (`!<pkg>`)."
    )]
    #[diagnostic(code(ERR_PNPM_APPROVE_BUILDS_MISSING_PACKAGE))]
    MissingPackage,

    #[display("The following packages are both approved and denied: {}", _0.join(", "))]
    #[diagnostic(code(ERR_PNPM_APPROVE_BUILDS_CONTRADICTING_ARGS))]
    ContradictingArgs(#[error(not(source))] Vec<String>),

    #[display(
        "Use one of the following selectors for the pending dependencies: {}",
        _0.join(", ")
    )]
    #[diagnostic(code(ERR_PNPM_APPROVE_BUILDS_EXACT_SELECTOR_REQUIRED))]
    ExactSelectorRequired(#[error(not(source))] Vec<String>),

    #[display(
        r#""pnpm approve-builds" without package arguments or --all requires an interactive terminal"#
    )]
    #[diagnostic(
        code(ERR_PNPM_APPROVE_BUILDS_NON_INTERACTIVE),
        help(
            r#"Run "pnpm approve-builds" in an interactive terminal outside CI, pass --all, or pass the package names to approve (<pkg>) or deny (!<pkg>)."#
        )
    )]
    NonInteractive,
}

impl ApproveBuildsArgs {
    /// `pnpm permissions approve --capability=build` with these arguments.
    pub(crate) fn into_approve_args(self) -> ApproveArgs {
        ApproveArgs {
            packages: self.packages,
            all: self.all,
            global: self.global,
            capabilities: vec![PermissionCapability::Build],
            command: ApproveCommand::ApproveBuilds,
        }
    }
}

/// Reject `--all` with package arguments, and an argument that names no
/// package.
pub(crate) fn validate_params(packages: &[String], all: bool) -> miette::Result<()> {
    if all && !packages.is_empty() {
        return Err(ApproveBuildsError::AllWithArgs.into());
    }
    if packages
        .iter()
        .any(|param| parse_allow_build_selector(param).0.is_empty())
    {
        return Err(ApproveBuildsError::MissingPackage.into());
    }
    Ok(())
}

/// The names an `approve-builds` argument list decides, split by verdict.
///
/// A name that is not awaiting approval lands in `unknown` as well as in
/// its verdict: pre-emptive decisions are recorded, but a typo is worth a
/// warning because it silently allows or denies a package that will never
/// be installed under that name.
#[derive(Debug, Default)]
pub(crate) struct Partition {
    pub(crate) approved: Vec<String>,
    pub(crate) denied: Vec<String>,
    pub(crate) unknown: Vec<String>,
}

impl Partition {
    /// Fail when a package is both approved and denied.
    pub(crate) fn reject_contradictions(&self) -> miette::Result<()> {
        let contradictions: Vec<String> = self.approved
            .iter()
            .filter(|pkg| self.denied.contains(pkg))
            .cloned()
            .collect();
        if contradictions.is_empty() {
            return Ok(());
        }
        Err(ApproveBuildsError::ContradictingArgs(contradictions).into())
    }
}

/// Split `params` into approved (`<pkg>`) and denied (`!<pkg>`) names,
/// collecting the ones that are not awaiting approval.
pub(crate) fn partition_params(
    params: &[String],
    automatically_ignored_builds: &[String],
) -> Partition {
    let mut partition = Partition::default();
    for param in params {
        let (name, allowed) = parse_allow_build_selector(param);
        if !automatically_ignored_builds
            .iter()
            .any(|build| build == name)
        {
            partition.unknown.push(name.to_string());
        }
        if allowed {
            partition.approved.push(name.to_string());
        } else {
            partition.denied.push(name.to_string());
        }
    }
    partition
}

/// Keep the `allowBuilds` keys in `names` that `config` does not deny for
/// every dep path `modules` records as ignored under that key.
pub(crate) fn retain_undecided_builds(
    names: &mut Vec<String>,
    modules: Option<&pnpm_modules_yaml::Modules>,
    config: &Config,
) -> miette::Result<()> {
    retain_builds(names, modules, config, |decision| decision.unwrap_or(true))
}

pub(crate) fn retain_builds_awaiting_approval(
    names: &mut Vec<String>,
    modules: Option<&pnpm_modules_yaml::Modules>,
    config: &Config,
) -> miette::Result<()> {
    retain_builds(names, modules, config, |decision| decision.is_none())
}

fn retain_builds(
    names: &mut Vec<String>,
    modules: Option<&pnpm_modules_yaml::Modules>,
    config: &Config,
    retain_decision: impl Fn(Option<bool>) -> bool,
) -> miette::Result<()> {
    let policy = AllowBuildPolicy::from_config(config).into_diagnostic()?;
    let mut undecided_by_key: HashMap<String, bool> = HashMap::new();
    let ignored = modules
        .iter()
        .flat_map(|modules| modules.ignored_builds.iter().flatten())
        .map(pnpm_modules_yaml::DepPath::as_str);
    for dep_path in ignored {
        let undecided = retain_decision(policy.check(dep_path));
        *undecided_by_key
            .entry(allow_build_key_from_ignored_build(dep_path))
            .or_default() |= undecided;
    }
    names.retain(|name| {
        undecided_by_key
            .get(name)
            .copied()
            .unwrap_or_else(|| {
                let decision = policy
                    .check(name)
                    .or_else(|| config.allow_builds.get(name).copied());
                retain_decision(decision)
            })
    });
    Ok(())
}

#[cfg(test)]
mod tests;
