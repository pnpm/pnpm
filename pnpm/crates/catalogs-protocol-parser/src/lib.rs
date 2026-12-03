//! Splits the `catalog:` protocol prefix off a manifest bare specifier
//! and returns the requested catalog name.

pub use pnpm_catalogs_types::parse_catalog_protocol;

#[cfg(test)]
mod tests;
