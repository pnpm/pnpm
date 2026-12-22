use super::{
    OptionalDirect,
    SkipReport,
    drop_broken_optional_dependencies,
    reachable,
};
use crate::{
    ResolveDependencyTreeError,
    resolve_peers::ImporterPeerInput,
    resolved_tree::ResolvedTree,
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::sync::Arc;

pub(in super::super) fn prune_excluded_platforms(
    tree: &mut ResolvedTree,
    importers: &mut [ImporterPeerInput],
    optional_direct: &[OptionalDirect],
    accepts: Option<&crate::OptionalPlatformFilter>,
    locked_failures: crate::resolve_dependency_tree::LockedBranchFailures,
    report: &SkipReport<'_>,
) -> Result<HashSet<Arc<str>>, ResolveDependencyTreeError> {
    let Some(accepts) = accepts else {
        return Ok(HashSet::default());
    };
    let mut excluded = HashMap::default();
    record_excluded_platforms(tree, importers, optional_direct, accepts, &mut excluded);
    let left_out =
        drop_broken_optional_dependencies(tree, importers, optional_direct, excluded, report)?;
    if let Some((_, error)) = locked_failures
        .into_iter()
        .find(|((parent, _), _)| !left_out.contains(parent))
    {
        return Err(error);
    }
    Ok(left_out)
}

/// A regular edge below an optional dependency can also serve a required
/// importer. Only the settled graph establishes which packages are optional
/// on every path.
fn record_excluded_platforms(
    tree: &ResolvedTree,
    importers: &[ImporterPeerInput],
    optional_direct: &[OptionalDirect],
    accepts: &crate::OptionalPlatformFilter,
    broken: &mut HashMap<Arc<str>, ResolveDependencyTreeError>,
) {
    let required = std::cell::LazyCell::new(|| {
        let roots = importers
            .iter()
            .zip(optional_direct)
            .flat_map(|(importer, optional)| {
                importer.direct
                    .iter()
                    .filter(|dep| !optional.contains_key(&dep.alias))
                    .map(|dep| Arc::clone(&dep.id))
            });
        reachable(tree, roots, |edge| !edge.optional)
    });
    for (id, package) in &tree.packages {
        if package.optional && !accepts(package.result()) && !required.contains(id) {
            broken
                .entry(Arc::clone(id))
                .or_insert_with(|| ResolveDependencyTreeError::ExcludedPlatform(id.to_string()));
        }
    }
}
