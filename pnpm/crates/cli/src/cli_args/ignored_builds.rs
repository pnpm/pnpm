use clap::Args;
use indexmap::IndexSet;
use miette::IntoDiagnostic;
use pnpm_config::Config;
use pnpm_modules_yaml::{
    Host,
    Modules,
    read_modules_manifest,
};
use pnpm_package_manager::allow_build_key_from_ignored_build;
use std::path::PathBuf;

/// List the denied builds and the builds awaiting approval. Same as `pnpm
/// permissions list --capability=build --status=denied,pending`.
#[derive(Debug, Args)]
pub struct IgnoredBuildsArgs {}

/// The automatically-ignored builds recorded in `.modules.yaml`, paired
/// with the manifest they came from.
pub(crate) struct IgnoredBuildsScan {
    /// The `allowBuilds` keys of the packages whose build scripts were
    /// ignored, deduplicated in first-seen order. `None` when there is no
    /// `.modules.yaml` or it records no `ignoredBuilds` field at all, the
    /// "cannot identify as no `node_modules` found" signal.
    pub names: Option<Vec<String>>,
    pub modules_dir: PathBuf,
    pub modules_manifest: Option<Modules>,
}

/// Read `.modules.yaml` and project its `ignoredBuilds` depPaths onto the
/// `allowBuilds` keys a user would approve them under.
pub(crate) fn get_automatically_ignored_builds(
    config: &Config,
) -> miette::Result<IgnoredBuildsScan> {
    let modules_dir = config.modules_dir.clone();
    let modules_manifest = read_modules_manifest::<Host>(&modules_dir).into_diagnostic()?;
    let names = modules_manifest
        .as_ref()
        .and_then(|manifest| manifest.ignored_builds.as_ref())
        .map(|ignored| {
            ignored
                .iter()
                .map(pnpm_modules_yaml::DepPath::as_str)
                .map(allow_build_key_from_ignored_build)
                .collect::<IndexSet<String>>()
                .into_iter()
                .collect()
        });
    Ok(IgnoredBuildsScan { names, modules_dir, modules_manifest })
}
