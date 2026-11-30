//! Defines [`Catalog`] and [`Catalogs`], the normalized in-memory shape
//! every other catalogs crate consumes.

use std::collections::BTreeMap;

/// The well-known name of the default catalog. Matches the literal pnpm
/// uses everywhere a catalog name is implicit.
pub const DEFAULT_CATALOG_NAME: &str = "default";

/// One catalog: a map of dependency name to version specifier.
pub type Catalog = BTreeMap<String, String>;

/// The full set of catalogs parsed from `pnpm-workspace.yaml`. The
/// default catalog lives at the [`DEFAULT_CATALOG_NAME`] key; any other
/// key is a user-defined named catalog.
pub type Catalogs = BTreeMap<String, Catalog>;

const CATALOG_PROTOCOL: &str = "catalog:";

/// Parse a package.json dependency specifier using the `catalog:`
/// protocol.
#[must_use]
pub fn parse_catalog_protocol(bare_specifier: &str) -> Option<&str> {
    let raw = bare_specifier.strip_prefix(CATALOG_PROTOCOL)?.trim();
    Some(if raw.is_empty() { DEFAULT_CATALOG_NAME } else { raw })
}
