//! The `--filter` selectors that name dependencies, split off the project
//! selection when the config is built.

use super::Config;
use crate::cli_args::dependency_selector::{
    InvalidDependencySelector,
    split_dependency_selector,
};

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
    match cfg.dependency_filters.first() {
        Some(selector) if npm_command != "install" => {
            Err(DependencySelectorUnsupported { selector: selector.clone() })
        }
        _ => Ok(()),
    }
}

/// The project part of each of `selectors`, with the selectors that name
/// dependencies appended to `dependency_filters`. `None` rejects them, as
/// `--filter-prod` does.
pub(super) fn project_parts(
    selectors: &[String],
    mut dependency_filters: Option<&mut Vec<String>>,
) -> Result<Vec<String>, InvalidDependencySelector> {
    selectors
        .iter()
        .map(|selector| {
            let split = split_dependency_selector(selector)?;
            if split.dependencies.is_some() {
                let Some(dependency_filters) = dependency_filters.as_deref_mut() else {
                    return Err(InvalidDependencySelector {
                        selector: selector.clone(),
                        reason: "only --filter selects dependencies",
                    });
                };
                dependency_filters.push(selector.clone());
            }
            Ok(split.project.to_string())
        })
        .collect()
}
