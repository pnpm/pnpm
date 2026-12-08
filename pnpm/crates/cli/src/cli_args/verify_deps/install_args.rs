//! The arguments of the install the verify-deps-before-run gate spawns.

use super::{
    Config,
    Path,
    deps_install_root,
    install_selection_args,
};
use crate::cli_args::dependency_selector::split_dependency_selector;
use pnpm_workspace_projects_filter::rebase_project_selector;

/// The arguments of the install the gate spawns in `dir`: `install_args`
/// and the project selection. A recorded dependency-filtered install is
/// repeated with its own selectors, rebased from the workspace root to `dir`.
/// Otherwise the gated command's selection applies, since a filtered `run`
/// or `exec` only selected some of the workspace's projects.
pub(super) fn gate_install_args(
    mut install_args: Vec<String>,
    dependency_filters: &[String],
    dir: &Path,
    config: &Config,
) -> Vec<String> {
    if dependency_filters.is_empty() {
        install_args.extend(install_selection_args(config));
        return install_args;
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
    install_args
}

/// `arg` as the user's shell reads it back, quoted only when it holds a
/// character the shell treats specially, such as the `>` of a dependency
/// selector.
pub(super) fn quote_for_shell(arg: &str) -> String {
    let plain = arg
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-_=.,/:@+%".contains(&byte));
    if plain { arg.to_string() } else { crate::cli_args::shell_quote::shell_quote(arg) }
}
