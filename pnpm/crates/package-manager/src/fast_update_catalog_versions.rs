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
    ProjectSnapshot,
    ResolvedCatalogEntry,
};
use pnpm_semver_include_prerelease::parse_strict_semver_range;
use rustc_hash::FxHashMap;
use std::{
    cell::LazyCell,
    collections::{
        BTreeMap,
        hash_map::Entry,
    },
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
    let sole_references = sole_catalog_reference_lookup(lockfile);
    let mut bumps = Vec::new();
    let mut updated_catalogs = BTreeMap::new();
    for (catalog_name, recorded_entries) in recorded {
        let mut updated_entries = BTreeMap::new();
        for (alias, entry) in recorded_entries {
            match catalog_version_update(
                (&sole_references, &peer_references),
                catalogs,
                catalog_name,
                alias,
                entry,
            )? {
                CatalogVersionUpdate::Unmoved(entry) => {
                    updated_entries.insert(alias.clone(), entry);
                }
                CatalogVersionUpdate::Bumped { entry, bump } => {
                    bumps.push(*bump);
                    updated_entries.insert(alias.clone(), entry);
                }
            }
        }
        updated_catalogs.insert(catalog_name.clone(), updated_entries);
    }
    (!bumps.is_empty()).then_some(CatalogVersionPlan { bumps, updated_catalogs })
}

/// What the workspace's catalogs do to one recorded catalog entry.
enum CatalogVersionUpdate {
    /// The locked version stands; only the recorded specifier may differ.
    Unmoved(ResolvedCatalogEntry),
    /// The entry moves to a new version, which every reference has to follow.
    Bumped { entry: ResolvedCatalogEntry, bump: Box<FastOverride> },
}

/// `None` when the entry needs a resolution: it is no longer declared, its
/// specifier is not an exact version, or something other than this catalog
/// entry reaches the package.
fn catalog_version_update(
    (sole_references, peer_references): (
        &impl Fn(&str, &PkgName) -> bool,
        &impl Fn(&str, &str) -> bool,
    ),
    catalogs: &Catalogs,
    catalog_name: &str,
    alias: &str,
    entry: &ResolvedCatalogEntry,
) -> Option<CatalogVersionUpdate> {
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
    if !sole_references(catalog_name, &name) {
        return None;
    }
    Some(CatalogVersionUpdate::Bumped {
        entry: ResolvedCatalogEntry { specifier: specifier.clone(), version: wanted.to_string() },
        bump: Box::new(FastOverride {
            name,
            new_version: Some(wanted),
            old_version: Some(locked),
            parent: None,
        }),
    })
}

enum SoleReference<'a> {
    Catalog(&'a str),
    SharedOrDirect,
}

/// Lookup whether a catalog entry is the only thing in the lockfile that
/// reaches a package, scanning importers and snapshots at most once on demand.
fn sole_catalog_reference_lookup(lockfile: &Lockfile) -> impl Fn(&str, &PkgName) -> bool + '_ {
    let states = LazyCell::new(|| build_sole_reference_index(lockfile));
    move |catalog_name, name| match states.get(name) {
        None => true,
        Some(SoleReference::Catalog(sole)) => *sole == catalog_name,
        Some(SoleReference::SharedOrDirect) => false,
    }
}

fn build_sole_reference_index(lockfile: &Lockfile) -> FxHashMap<&PkgName, SoleReference<'_>> {
    let mut states = FxHashMap::default();
    for snapshot in lockfile.snapshots.iter().flat_map(|snapshots| snapshots.values()) {
        for dep_name in [snapshot.dependencies.as_ref(), snapshot.optional_dependencies.as_ref()]
            .into_iter()
            .flatten()
            .flat_map(|dependencies| dependencies.keys())
        {
            states.insert(dep_name, SoleReference::SharedOrDirect);
        }
    }
    for importer in lockfile.importers.values() {
        record_importer_catalog_references(&mut states, importer);
    }
    states
}

fn record_importer_catalog_references<'a>(
    states: &mut FxHashMap<&'a PkgName, SoleReference<'a>>,
    importer: &'a ProjectSnapshot,
) {
    for (dep_name, dependency) in [
        importer.dependencies.as_ref(),
        importer.dev_dependencies.as_ref(),
        importer.optional_dependencies.as_ref(),
    ]
    .into_iter()
    .flatten()
    .flatten()
    {
        record_one_importer_reference(states, dep_name, &dependency.specifier);
    }
}

fn record_one_importer_reference<'a>(
    states: &mut FxHashMap<&'a PkgName, SoleReference<'a>>,
    dep_name: &'a PkgName,
    specifier: &'a str,
) {
    let Some(catalog) = pnpm_catalogs_protocol_parser::parse_catalog_protocol(specifier) else {
        states.insert(dep_name, SoleReference::SharedOrDirect);
        return;
    };
    match states.entry(dep_name) {
        Entry::Vacant(slot) => {
            slot.insert(SoleReference::Catalog(catalog));
        }
        Entry::Occupied(mut slot) => {
            if let SoleReference::Catalog(existing) = *slot.get()
                && existing != catalog
            {
                slot.insert(SoleReference::SharedOrDirect);
            }
        }
    }
}

#[cfg(test)]
mod tests;
