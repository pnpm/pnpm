use crate::fast_update_overrides::{
    FastOverride,
    RewriteContext,
    apply_rewrite_plan,
    build_replacement_plan,
};
use node_semver::Version;
use pnpm_catalogs_types::Catalogs;
use pnpm_lockfile::{
    Lockfile,
    PkgName,
    ResolvedCatalogEntry,
    ResolvedDependencyMap,
    SnapshotDepRef,
};
use pnpm_semver_include_prerelease::parse_strict_semver_range;
use std::collections::{
    BTreeMap,
    HashMap,
};

/// Move a catalog entry to a version the lockfile does not have, without
/// resolving the whole graph.
///
/// Replacing the package is the rewrite an exact `pnpm.overrides` entry
/// performs, so this drives that machinery rather than repeating it;
/// [`crate::fast_update_catalogs`] keeps the range-only case, where the
/// specifier moves and the package does not.
///
/// An override moves a package everywhere it appears. A catalog entry
/// governs only the importers that reference it, so anything else
/// reaching the package would have to keep the old version while those
/// importers move, a graph holding both, which this cannot express.
pub(crate) async fn try_fast_update_catalog_versions(
    context: &RewriteContext<'_>,
    catalogs: &Catalogs,
) -> Option<Lockfile> {
    // The same gate the range-only path opens with: an importer pointing at
    // a catalog entry with nothing recorded for it needs the resolver, and
    // this path would otherwise never look at that entry.
    if !crate::fast_update_catalogs::catalog_references_have_snapshots(context.lockfile, catalogs) {
        return None;
    }
    let CatalogVersionPlan { bumps, updated_catalogs } =
        plan_catalog_version_updates(context.lockfile, catalogs)?;
    let plan = build_replacement_plan(context.lockfile, bumps)?;
    let mut updated = apply_rewrite_plan(context, &plan).await?;
    updated.catalogs = Some(updated_catalogs);
    Some(updated)
}

struct CatalogVersionPlan {
    bumps: Vec<FastOverride>,
    updated_catalogs: BTreeMap<String, BTreeMap<String, ResolvedCatalogEntry>>,
}

fn plan_catalog_version_updates(
    lockfile: &Lockfile,
    catalogs: &Catalogs,
) -> Option<CatalogVersionPlan> {
    let recorded = lockfile.catalogs.as_ref()?;
    let peer_references = crate::fast_update_catalogs::directory_peer_catalog_lookup(lockfile);
    let mut candidates = Vec::new();
    let mut updated_catalogs = BTreeMap::new();
    for (catalog_name, recorded_entries) in recorded {
        let mut updated_entries = BTreeMap::new();
        for (alias, entry) in recorded_entries {
            match catalog_version_candidate(&peer_references, catalogs, catalog_name, alias, entry)?
            {
                CatalogVersionUpdate::Unmoved(entry) => {
                    updated_entries.insert(alias.clone(), entry);
                }
                CatalogVersionUpdate::Bumped(candidate) => {
                    updated_entries.insert(alias.clone(), candidate.resolved_entry());
                    candidates.push(*candidate);
                }
            }
        }
        updated_catalogs.insert(catalog_name.clone(), updated_entries);
    }
    if candidates.is_empty() || !all_candidates_are_sole_references(lockfile, &candidates) {
        return None;
    }
    let bumps = candidates
        .into_iter()
        .map(BumpedCatalogCandidate::into_override)
        .collect();
    Some(CatalogVersionPlan { bumps, updated_catalogs })
}

struct BumpedCatalogCandidate<'a> {
    catalog_name: &'a str,
    name: PkgName,
    locked: Version,
    wanted: Version,
    specifier: String,
}

impl BumpedCatalogCandidate<'_> {
    fn resolved_entry(&self) -> ResolvedCatalogEntry {
        ResolvedCatalogEntry { specifier: self.specifier.clone(), version: self.wanted.to_string() }
    }

    fn into_override(self) -> FastOverride {
        FastOverride {
            name: self.name,
            new_version: Some(self.wanted),
            old_version: Some(self.locked),
            parent: None,
        }
    }
}

/// What the workspace's catalogs do to one recorded catalog entry.
enum CatalogVersionUpdate<'a> {
    /// The locked version stands; only the recorded specifier may differ.
    Unmoved(ResolvedCatalogEntry),
    /// The entry moves to a new version, which every reference has to follow.
    Bumped(Box<BumpedCatalogCandidate<'a>>),
}

/// `None` when the entry needs a resolution: it is no longer declared, its
/// specifier is not an exact version, or a directory peer references it.
fn catalog_version_candidate<'a>(
    peer_references: &impl Fn(&str, &str) -> bool,
    catalogs: &Catalogs,
    catalog_name: &'a str,
    alias: &str,
    entry: &ResolvedCatalogEntry,
) -> Option<CatalogVersionUpdate<'a>> {
    let specifier = catalogs.get(catalog_name)?.get(alias)?;
    if specifier == &entry.specifier {
        return Some(CatalogVersionUpdate::Unmoved(entry.clone()));
    }
    if peer_references(catalog_name, alias) {
        return None;
    }
    // Read after the unchanged case, which holds for an entry with no
    // version of its own, a `file:` / `link:` entry records its path
    // here, so one of those does not close the path for its siblings.
    let locked = Version::parse(&entry.version).ok()?;
    // A specifier the locked version still satisfies moves nothing
    // but the specifier, exactly as the range-only path would.
    if parse_strict_semver_range(specifier).is_some_and(|range| locked.satisfies(&range)) {
        return Some(CatalogVersionUpdate::Unmoved(ResolvedCatalogEntry {
            specifier: specifier.clone(),
            version: entry.version.clone(),
        }));
    }
    let wanted = Version::parse(specifier).ok()?;
    let name = PkgName::parse(alias).ok()?;
    Some(CatalogVersionUpdate::Bumped(Box::new(BumpedCatalogCandidate {
        catalog_name,
        name,
        locked,
        wanted,
        specifier: specifier.clone(),
    })))
}

fn all_candidates_are_sole_references(
    lockfile: &Lockfile,
    candidates: &[BumpedCatalogCandidate<'_>],
) -> bool {
    if let [single] = candidates {
        return catalog_entry_is_sole_reference(lockfile, single.catalog_name, &single.name);
    }
    let mut expected_catalogs = HashMap::with_capacity(candidates.len());
    for candidate in candidates {
        if expected_catalogs.insert(&candidate.name, candidate.catalog_name).is_some() {
            return false;
        }
    }
    let importers_agree = lockfile.importers
        .values()
        .all(|importer| {
            [
                importer.dependencies.as_ref(),
                importer.dev_dependencies.as_ref(),
                importer.optional_dependencies.as_ref(),
            ]
            .into_iter()
            .flatten()
            .all(|dependencies| importer_map_agrees(dependencies, &expected_catalogs))
        });
    importers_agree
        && snapshots_do_not_depend_on(lockfile, |dependencies| {
            snapshot_map_contains_any(dependencies, &expected_catalogs)
        })
}

fn importer_map_agrees(
    dependencies: &ResolvedDependencyMap,
    expected_catalogs: &HashMap<&PkgName, &str>,
) -> bool {
    let matches_expected = |specifier: &str, expected: &str| {
        pnpm_catalogs_protocol_parser::parse_catalog_protocol(specifier) == Some(expected)
    };
    if dependencies.len() <= expected_catalogs.len() {
        dependencies
            .iter()
            .all(|(dep_name, dependency)| {
                expected_catalogs
                    .get(dep_name)
                    .is_none_or(|&expected| matches_expected(&dependency.specifier, expected))
            })
    } else {
        expected_catalogs
            .iter()
            .all(|(&dep_name, &expected)| {
                dependencies
                    .get(dep_name)
                    .is_none_or(|dependency| matches_expected(&dependency.specifier, expected))
            })
    }
}

fn snapshot_map_contains_any(
    dependencies: &HashMap<PkgName, SnapshotDepRef>,
    expected_catalogs: &HashMap<&PkgName, &str>,
) -> bool {
    if dependencies.len() <= expected_catalogs.len() {
        dependencies
            .keys()
            .any(|dep_name| expected_catalogs.contains_key(dep_name))
    } else {
        expected_catalogs
            .keys()
            .any(|&dep_name| dependencies.contains_key(dep_name))
    }
}

fn catalog_entry_is_sole_reference(
    lockfile: &Lockfile,
    catalog_name: &str,
    name: &PkgName,
) -> bool {
    let importers_agree = lockfile.importers
        .values()
        .all(|importer| {
            [
                importer.dependencies.as_ref(),
                importer.dev_dependencies.as_ref(),
                importer.optional_dependencies.as_ref(),
            ]
            .into_iter()
            .flatten()
            .all(|dependencies| {
                dependencies
                    .get(name)
                    .is_none_or(|dependency| {
                        pnpm_catalogs_protocol_parser::parse_catalog_protocol(&dependency.specifier)
                            == Some(catalog_name)
                    })
            })
        });
    importers_agree
        && snapshots_do_not_depend_on(lockfile, |dependencies| dependencies.contains_key(name))
}

fn snapshots_do_not_depend_on(
    lockfile: &Lockfile,
    has_match: impl Fn(&HashMap<PkgName, SnapshotDepRef>) -> bool,
) -> bool {
    lockfile.snapshots
        .as_ref()
        .is_none_or(|snapshots| {
            snapshots
                .values()
                .all(|snapshot| {
                    [snapshot.dependencies.as_ref(), snapshot.optional_dependencies.as_ref()]
                        .into_iter()
                        .flatten()
                        .all(|dependencies| !has_match(dependencies))
                })
        })
}

#[cfg(test)]
mod tests;
