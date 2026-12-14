//! Join a `node_modules` directory with a dependency alias and reject
//! aliases that aren't valid npm package names before the join, because
//! the alias becomes a directory name inside `node_modules`. Routes
//! through the same [`is_valid_dependency_alias`]
//! check pacquet applies to direct-dependency aliases at resolution
//! time, so the hoisted restore path enforces the boundary the
//! resolution path already enforces.

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_package_name::is_valid_dependency_alias;
use std::path::{
    Path,
    PathBuf,
};

/// A dependency alias that would escape `modules` or collide with
/// pnpm's own `node_modules` layout. Surfaces pnpm's
/// `ERR_PNPM_INVALID_DEPENDENCY_NAME`.
#[derive(Debug, Display, Error, Diagnostic)]
#[display("Refusing to place a dependency under {} with the invalid alias {alias:?}", modules.display())]
#[diagnostic(code(ERR_PNPM_INVALID_DEPENDENCY_NAME))]
pub struct InvalidDependencyAliasError {
    pub modules: PathBuf,
    #[error(not(source))]
    pub alias: String,
}

/// `modules.join(alias)` guarded by a package-name validity check.
/// Returns [`InvalidDependencyAliasError`] when `alias` is not a valid
/// npm package name.
pub fn safe_join_modules_dir(
    modules: &Path,
    alias: &str,
) -> Result<PathBuf, InvalidDependencyAliasError> {
    if !is_valid_dependency_alias(alias) {
        return Err(InvalidDependencyAliasError {
            modules: modules.to_path_buf(),
            alias: alias.to_owned(),
        });
    }
    Ok(pnpm_fs::join_slash_separated_path(modules.to_path_buf(), alias))
}

/// [`safe_join_modules_dir`] for the name of an importer's direct dependency
/// link, as [`crate::direct_dep_link_name`] gives it: an alias, or an alias
/// under [`crate::TOOLS_DIR`].
pub fn safe_join_direct_dep_link(
    modules: &Path,
    link_name: &str,
) -> Result<PathBuf, InvalidDependencyAliasError> {
    match link_name
        .strip_prefix(crate::TOOLS_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
    {
        Some(alias) => safe_join_modules_dir(&modules.join(crate::TOOLS_DIR), alias),
        None => safe_join_modules_dir(modules, link_name),
    }
}

pub fn safe_join_workspace_modules_dir(
    modules: &Path,
    alias: &str,
) -> Result<PathBuf, InvalidDependencyAliasError> {
    let first_component = alias
        .split('/')
        .next()
        .unwrap_or_default();
    if alias.is_empty()
        || alias.starts_with('/')
        || alias.contains('\\')
        || alias.as_bytes().get(1) == Some(&b':')
        || [".bin", ".pnpm", "node_modules"]
            .iter()
            .any(|reserved| first_component.eq_ignore_ascii_case(reserved))
        || alias
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return Err(InvalidDependencyAliasError {
            modules: modules.to_path_buf(),
            alias: alias.to_owned(),
        });
    }
    Ok(modules.join(alias))
}

#[cfg(test)]
mod tests;
