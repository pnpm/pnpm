//! The `--filter` selectors that name dependencies, split off the project
//! selection when the config is built.

use crate::cli_args::dependency_selector::{
    InvalidDependencySelector,
    protect_dependency_delimiter,
    split_dependency_selector,
};
use pnpm_config::{
    Config,
    DependencyFilter,
};
use pnpm_workspace_projects_filter::rebase_project_selector;
use std::path::Path;

/// A `<project>><dependency>` selector given to a command other than
/// `install`.
#[derive(Debug, derive_more::Display, derive_more::Error, miette::Diagnostic)]
#[display(r#"Only "pnpm install" accepts a --filter selector that names dependencies, such as "{selector}""#)]
#[diagnostic(code(ERR_PNPM_DEPENDENCY_SELECTOR_UNSUPPORTED))]
pub(super) struct DependencySelectorUnsupported {
    #[error(not(source))]
    selector: String,
}

/// Reject [`Config::dependency_filters`] for any command but `install`,
/// named by its [`super::CliCommand::npm_command_name`].
pub(super) fn check_dependency_filters(
    cfg: &Config,
    npm_command: &str,
) -> Result<(), DependencySelectorUnsupported> {
    match cfg.dependency_selector() {
        Some(selector) if npm_command != "install" => {
            Err(DependencySelectorUnsupported { selector: selector.to_string() })
        }
        _ => Ok(()),
    }
}

/// The directories a command's selectors are relative to.
pub(super) struct SelectorBase<'a> {
    /// Where the command runs.
    pub(super) prefix: &'a Path,
    pub(super) workspace_root: &'a Path,
}

/// The project part of each `--filter` selector. Every selector is also
/// appended to `dependency_filters`, and the list is cleared when none of
/// them names dependencies.
pub(super) fn filter_project_parts(
    selectors: &[String],
    dependency_filters: &mut Vec<DependencyFilter>,
    base: &SelectorBase<'_>,
) -> Result<Vec<String>, InvalidDependencySelector> {
    let mut project_parts = Vec::with_capacity(selectors.len());
    for selector in selectors {
        let split = split_dependency_selector(selector)?;
        let dependency_part = &selector[split.project.len()..];
        let project = protect_dependency_delimiter(&rebase_project_selector(
            split.project,
            base.prefix,
            base.workspace_root,
        ));
        dependency_filters.push(DependencyFilter {
            selector: selector.clone(),
            from_workspace_root: format!("{project}{dependency_part}"),
            names_dependencies: split.dependencies.is_some(),
        });
        project_parts.push(split.project.to_string());
    }
    if !dependency_filters.iter().any(|filter| filter.names_dependencies) {
        dependency_filters.clear();
    }
    Ok(project_parts)
}

/// The project part of each `--filter-prod` selector. A selector that names
/// dependencies is rejected.
pub(super) fn filter_prod_project_parts(
    selectors: &[String],
) -> Result<Vec<String>, InvalidDependencySelector> {
    let mut project_parts = Vec::with_capacity(selectors.len());
    for selector in selectors {
        let split = split_dependency_selector(selector)?;
        if split.dependencies.is_some() {
            return Err(InvalidDependencySelector {
                selector: selector.clone(),
                reason: "only --filter selects dependencies",
            });
        }
        project_parts.push(split.project.to_string());
    }
    Ok(project_parts)
}
