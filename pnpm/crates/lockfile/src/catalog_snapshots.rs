//! The `catalogs:` block of a v9 lockfile.
//!
//! For every catalog-referenced direct dependency, the lockfile records both
//! the workspace-manifest specifier (`^1.2.3`) and the version it resolved to,
//! so a later install can verify the catalog without re-reading
//! `pnpm-workspace.yaml`.

use std::collections::BTreeMap;

use serde::{
    Deserialize,
    Serialize,
};

/// `catalogName → { dependencyName → entry }`. A [`BTreeMap`] so the entries
/// serialize in sorted key order, matching pnpm's lockfile key sort.
pub type CatalogSnapshots = BTreeMap<String, BTreeMap<String, ResolvedCatalogEntry>>;

/// One resolved catalog entry: the manifest specifier plus the version it
/// resolved to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedCatalogEntry {
    /// The specifier recorded under the catalog in `pnpm-workspace.yaml`
    /// (e.g. the `^1.2.3` of `catalog: { foo: ^1.2.3 }`).
    pub specifier: String,
    /// The concrete version the specifier resolved to. A `file:` /
    /// `link:` entry has no version, so it repeats the specifier.
    pub version: String,
}

/// The first dependency whose resolution disagrees with its recorded catalog entry.
#[must_use]
pub fn inconsistent_catalog_dependency<'a>(
    importer: &'a crate::ProjectSnapshot,
    catalogs: Option<&'a CatalogSnapshots>,
) -> Option<(&'a crate::PkgName, String, &'a ResolvedCatalogEntry)> {
    use pnpm_package_manifest::DependencyGroup::{
        Dev,
        Optional,
        Prod,
    };

    let catalogs = catalogs?;
    importer
        .dependencies_by_groups([Prod, Dev, Optional])
        .find_map(|(alias, dep)| {
            let catalog = pnpm_catalogs_protocol_parser::parse_catalog_protocol(&dep.specifier)?;
            let entry = catalogs
                .get(catalog)?
                .get(&alias.to_string())?;
            let version = dep.version.catalog_version(&entry.specifier);
            (entry.version != version).then_some((alias, version, entry))
        })
}
