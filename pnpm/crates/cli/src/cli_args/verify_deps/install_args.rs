//! The arguments of the install the verify-deps-before-run gate spawns.

use super::install_selection_args;
use crate::cli_args::dependency_selector::split_dependency_selector;
use pnpm_config::Config;
use pnpm_package_manager::deps_install_root;
use pnpm_workspace_projects_filter::rebase_project_selector;
use std::path::Path;

/// The install the gate spawns in `dir`: `install_args` and the project
/// selection. A recorded dependency-filtered install is repeated with its own
/// selectors, rebased from the workspace root to `dir`. Otherwise the gated
/// command's selection applies, since a filtered `run` or `exec` only
/// selected some of the workspace's projects.
pub(super) fn gate_install_args(
    mut install_args: Vec<String>,
    dependency_filters: &[String],
    dir: &Path,
    config: &Config,
) -> GateInstall {
    if dependency_filters.is_empty() {
        install_args.extend(install_selection_args(config));
        return GateInstall { args: install_args, repeats_recorded_selection: false };
    }
    let workspace_root = deps_install_root(dir, config);
    install_args.extend(
        dependency_filters
            .iter()
            .filter_map(|selector| {
                let split = split_dependency_selector(selector).ok()?;
                let dependency_part = &selector[split.project.len()..];
                let project = rebase_project_selector(split.project, &workspace_root, dir);
                Some(format!("--filter={project}{dependency_part}"))
            }),
    );
    GateInstall { args: install_args, repeats_recorded_selection: true }
}

/// The install the gate spawns.
pub(super) struct GateInstall {
    pub(super) args: Vec<String>,
    /// The `--filter` arguments come from the workspace state rather than
    /// the command line, so the prompt does not show them.
    pub(super) repeats_recorded_selection: bool,
}

impl GateInstall {
    /// The install command the prompt asks about, in quotes.
    pub(super) fn describe(&self) -> String {
        let shown = self.args
            .iter()
            .filter(|arg| !(self.repeats_recorded_selection && arg.starts_with("--filter=")));
        let command = std::iter::once("pnpm install")
            .chain(shown.map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        if self.repeats_recorded_selection {
            format!(r#""{command}" with the --filter selectors of the previous install"#)
        } else {
            format!(r#""{command}""#)
        }
    }
}
