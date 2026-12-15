use node_semver::Version;
use pnpm_catalogs_types::Catalogs;
use pnpm_lockfile::Lockfile;
use pnpm_pkg_name_split::{
    ScopeSplit,
    split_scope,
};
use pnpm_semver_include_prerelease::parse_strict_semver_range;
use rustc_hash::FxHashSet;
use std::{
    borrow::Cow,
    cell::LazyCell,
    collections::BTreeMap,
};

pub(crate) enum FastCatalogUpdate {
    Unchanged,
    Updated(Box<Lockfile>),
    Unsupported,
}

pub(crate) fn try_fast_update_catalogs(
    lockfile: &Lockfile,
    catalogs: &Catalogs,
    overrides_use_catalogs: bool,
) -> FastCatalogUpdate {
    if !catalog_references_have_snapshots(lockfile, catalogs) {
        return FastCatalogUpdate::Unsupported;
    }
    // The lockfile records only the catalog entries a dependency references,
    // and the check above found a snapshot for each of those. A lockfile
    // without catalogs is one whose dependencies reference none.
    let no_catalogs = LockfileCatalogs::new();
    let lockfile_catalogs = lockfile.catalogs.as_ref().unwrap_or(&no_catalogs);

    let Some((updated_catalogs, changed)) =
        retargeted_catalogs(lockfile, catalogs, lockfile_catalogs)
    else {
        return FastCatalogUpdate::Unsupported;
    };
    if !changed {
        return FastCatalogUpdate::Unchanged;
    }
    if overrides_use_catalogs {
        return FastCatalogUpdate::Unsupported;
    }

    let mut candidate = lockfile.clone();
    candidate.catalogs = (!updated_catalogs.is_empty()).then_some(updated_catalogs);
    FastCatalogUpdate::Updated(Box::new(candidate))
}

/// The lockfile's recorded catalogs: resolved entries per catalog name.
type LockfileCatalogs = BTreeMap<String, BTreeMap<String, pnpm_lockfile::ResolvedCatalogEntry>>;

/// The catalogs the lockfile would record after the retarget, and whether
/// anything moved. `None` when an entry needs the resolver.
fn retargeted_catalogs(
    lockfile: &Lockfile,
    catalogs: &Catalogs,
    lockfile_catalogs: &LockfileCatalogs,
) -> Option<(LockfileCatalogs, bool)> {
    let peer_references = directory_peer_catalog_lookup(lockfile);
    let importer_references = importer_catalog_lookup(lockfile);
    let mut changed = false;
    let mut updated_catalogs = BTreeMap::new();
    for (catalog_name, entries) in lockfile_catalogs {
        let mut updated_entries = BTreeMap::new();
        for (alias, entry) in entries {
            match retarget_catalog_entry(
                (&importer_references, &peer_references),
                catalogs,
                catalog_name,
                alias,
                entry,
            )? {
                CatalogEntryUpdate::Dropped => changed = true,
                CatalogEntryUpdate::Kept(entry) => {
                    updated_entries.insert(alias.clone(), entry);
                }
                CatalogEntryUpdate::Retargeted(entry) => {
                    changed = true;
                    updated_entries.insert(alias.clone(), entry);
                }
            }
        }
        if !updated_entries.is_empty() {
            updated_catalogs.insert(catalog_name.clone(), updated_entries);
        }
    }
    Some((updated_catalogs, changed))
}

/// What the workspace's catalogs do to one recorded catalog entry.
enum CatalogEntryUpdate {
    /// The specifier is unchanged.
    Kept(pnpm_lockfile::ResolvedCatalogEntry),
    /// The specifier moved but the locked version still satisfies it.
    Retargeted(pnpm_lockfile::ResolvedCatalogEntry),
    /// The workspace no longer declares the entry and nothing references it.
    Dropped,
}

/// `None` when the entry needs a resolution: it is still referenced but no
/// longer declared, or its locked version cannot satisfy the new specifier.
fn retarget_catalog_entry(
    (importer_references, peer_references): (
        &impl Fn(&str, &str) -> bool,
        &impl Fn(&str, &str) -> bool,
    ),
    catalogs: &Catalogs,
    catalog_name: &str,
    alias: &str,
    entry: &pnpm_lockfile::ResolvedCatalogEntry,
) -> Option<CatalogEntryUpdate> {
    let Some(specifier) = catalogs
        .get(catalog_name)
        .and_then(|catalog| catalog.get(alias))
    else {
        if importer_references(catalog_name, alias) || peer_references(catalog_name, alias) {
            return None;
        }
        return Some(CatalogEntryUpdate::Dropped);
    };
    if specifier == &entry.specifier {
        return Some(CatalogEntryUpdate::Kept(entry.clone()));
    }
    if peer_references(catalog_name, alias) {
        return None;
    }
    let (Ok(version), Some(range)) =
        (Version::parse(&entry.version), parse_strict_semver_range(specifier))
    else {
        return None;
    };
    if !version.satisfies(&range) {
        return None;
    }
    Some(CatalogEntryUpdate::Retargeted(pnpm_lockfile::ResolvedCatalogEntry {
        specifier: specifier.clone(),
        version: entry.version.clone(),
    }))
}

pub(crate) fn catalog_references_have_snapshots(lockfile: &Lockfile, catalogs: &Catalogs) -> bool {
    lockfile.importers
        .values()
        .all(|importer| {
            [
                importer.dependencies.as_ref(),
                importer.dev_dependencies.as_ref(),
                importer.optional_dependencies.as_ref(),
            ]
            .into_iter()
            .flatten()
            .flat_map(|dependencies| dependencies.iter())
            .all(|(alias, dependency)| {
                let Some(catalog_name) = dependency.specifier.strip_prefix("catalog:") else {
                    return true;
                };
                let catalog_name = if catalog_name.is_empty() { "default" } else { catalog_name };
                let alias_name: Cow<'_, str> = match &alias.scope {
                    None => Cow::Borrowed(alias.bare.as_str()),
                    Some(_) => Cow::Owned(alias.to_string()),
                };
                let alias = alias_name.as_ref();
                catalogs
                    .get(catalog_name)
                    .and_then(|catalog| catalog.get(alias))
                    .is_some()
                    && lockfile.catalogs
                        .as_ref()
                        .and_then(|catalogs| catalogs.get(catalog_name))
                        .and_then(|catalog| catalog.get(alias))
                        .is_some()
            })
        })
}

/// Lookup whether any importer references `(catalog_name, alias)` via the
/// `catalog:` protocol, scanning importers at most once on demand.
pub(crate) fn importer_catalog_lookup(lockfile: &Lockfile) -> impl Fn(&str, &str) -> bool + '_ {
    let references = LazyCell::new(|| build_importer_catalog_index(lockfile));
    move |catalog_name, alias| {
        let Some((scope, bare)) = split_pkg_name(alias) else {
            return true;
        };
        references.contains(&(catalog_name, scope, bare))
    }
}

fn build_importer_catalog_index(lockfile: &Lockfile) -> FxHashSet<(&str, Option<&str>, &str)> {
    let mut references = FxHashSet::default();
    for (alias, dependency) in lockfile.importers
        .values()
        .flat_map(|importer| {
            [
                importer.dependencies.as_ref(),
                importer.dev_dependencies.as_ref(),
                importer.optional_dependencies.as_ref(),
            ]
            .into_iter()
            .flatten()
            .flatten()
        })
    {
        // Parsed rather than compared to a rebuilt protocol string, so the
        // `catalog:default` spelling of the default catalog counts too.
        if let Some(catalog_name) =
            pnpm_catalogs_protocol_parser::parse_catalog_protocol(&dependency.specifier)
        {
            references.insert((catalog_name, alias.scope.as_deref(), alias.bare.as_str()));
        }
    }
    references
}

fn split_pkg_name(alias: &str) -> Option<(Option<&str>, &str)> {
    match split_scope(alias) {
        Ok(ScopeSplit::Scoped { scope, bare }) => Some((Some(scope.as_str()), bare)),
        Ok(ScopeSplit::Unscoped) => Some((None, alias)),
        Err(_) => None,
    }
}

pub(crate) fn directory_peer_catalog_lookup(
    lockfile: &Lockfile,
) -> impl Fn(&str, &str) -> bool + '_ {
    let entries =
        LazyCell::new(|| directory_peer_catalog_references(lockfile).collect::<FxHashSet<_>>());
    move |name, alias| entries.contains(&(name, alias))
}

pub(crate) fn directory_peer_catalog_references(
    lockfile: &Lockfile,
) -> impl Iterator<Item = (&str, &str)> {
    crate::directory_peer_catalog_references(
        lockfile.packages.iter().flat_map(|packages| packages.values()),
    )
}

#[cfg(test)]
mod tests;
