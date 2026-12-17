//! The environments of Python tools in the lockfile an install writes.

use pnpm_lockfile::{
    Lockfile,
    PackageKey,
};
use pnpm_pypi_tool::{
    PypiLockfileError,
    record_environments,
    resolved_environment,
};
use pnpm_resolving_deps_resolver::DependenciesGraph;

/// Record in `lockfile` the environment of every Python tool: the one
/// `graph` resolved, or else the one `prior` records.
///
/// The dependency graph holds a tool as one package, since the Python
/// resolver resolves its environment as a whole.
pub(super) fn record(
    lockfile: &mut Lockfile,
    graph: &DependenciesGraph,
    prior: Option<&Lockfile>,
) -> Result<(), PypiLockfileError> {
    let resolved = graph
        .values()
        .filter_map(|node| {
            node.resolve_result.resolution.pypi_wheels()?;
            let manifest = node.resolve_result.package.manifest.as_deref()?;
            let key = node.dep_path
                .to_string()
                .parse::<PackageKey>()
                .ok()?;
            Some((key, resolved_environment(manifest)?))
        })
        .collect();
    record_environments(lockfile, &resolved, prior)
}
