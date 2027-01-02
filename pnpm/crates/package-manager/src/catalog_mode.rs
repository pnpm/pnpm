//! `catalogMode` reconciliation for `pnpm add` / `pnpm update`.
//!
//! Two halves of catalog-mode handling:
//!
//! - the **gate**: a direct version disagreeing with a matching
//!   `catalog:` entry is rejected ([`CatalogMode::Strict`]) or kept
//!   with a warning ([`CatalogMode::Prefer`]);
//! - the **auto-cataloging** decision (`saveCatalogName` /
//!   `catalogLookup`): a matching or not-yet-cataloged dependency is
//!   rewritten to `catalog:` / `catalog:<name>` and, when no entry
//!   exists yet, recorded for write-back to `pnpm-workspace.yaml`.

use crate::is_workspace_local_path_specifier;
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use node_semver::Version;
use pnpm_catalogs_protocol_parser::parse_catalog_protocol;
use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::{
    Catalogs,
    DEFAULT_CATALOG_NAME,
};
use pnpm_config::CatalogMode;
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};
use pnpm_resolving_local_resolver::is_local_filesystem_specifier;
use pnpm_resolving_npm_resolver::calc_version_range;
use pnpm_semver_include_prerelease::parse_strict_semver_range;
use pnpm_tool_protocol::is_tool_specifier;

/// Wanted dependency outside the version range defined in catalog.
///
/// Raised under [`CatalogMode::Strict`] when a direct `add` / `update`
/// version disagrees with the matching catalog entry.
#[derive(Debug, Display, Error, Diagnostic, Clone, PartialEq, Eq)]
#[display("Wanted dependency outside the version range defined in catalog")]
#[diagnostic(code(ERR_PNPM_CATALOG_VERSION_MISMATCH))]
pub struct CatalogVersionMismatchError {
    /// `<name>@<catalog specifier>`, the version the catalog pins.
    pub catalog_dep: String,
    /// `<name>@<wanted specifier>`, the version the command asked for.
    pub wanted_dep: String,
}

/// A direct dependency `add` / `update` is about to write to the
/// manifest, paired with the specifier it currently carries.
pub struct CatalogModeDep<'a> {
    /// The dependency's package name.
    pub alias: &'a str,
    /// The new bare specifier being written (e.g. `1.0.0`, `^2`), or
    /// `catalog:` / `catalog:<name>` when the manifest already references a
    /// catalog and is staying that way.
    pub bare_specifier: &'a str,
    /// The dist-tag `pnpm add` was asked for, such as `legacy` in
    /// `foo@legacy`.
    pub(crate) requested_dist_tag: Option<&'a str>,
    /// The specifier already recorded in the manifest, consulted to
    /// preserve a named catalog group (`catalog:<name>`). `None` for a
    /// freshly-added dependency.
    pub prev_specifier: Option<&'a str>,
}

/// A catalog entry to insert/update in `pnpm-workspace.yaml` (and mirror in
/// `pnpm-lock.yaml`'s `catalogs` snapshot).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    /// Catalog group the entry belongs to (`default` or a named catalog).
    pub catalog_name: String,
    /// Version specifier to record under the catalog.
    pub specifier: String,
}

/// What to do with one dependency under the configured [`CatalogMode`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogDecision {
    /// Keep the direct specifier; do not catalog this dependency.
    KeepDirect,
    /// Write `catalog:` / `catalog:<name>` to the manifest.
    Catalog {
        /// The specifier to write to the project's `package.json`.
        manifest_specifier: String,
        /// The catalog entry to write back to the workspace manifest, or
        /// `None` when an existing entry is reused unchanged.
        updated_entry: Option<CatalogEntry>,
    },
}

pub(crate) struct CatalogDecisionOutcome {
    pub decision: CatalogDecision,
    pub warning: Option<LogEvent>,
}

/// Decide how to reconcile one dependency against the catalogs under the
/// configured [`CatalogMode`] and `save_catalog_name`.
///
/// Returns `Err` (under [`CatalogMode::Strict`]) when the wanted version
/// disagrees with an existing catalog entry; emits a `pnpm` warning and
/// returns [`CatalogDecision::KeepDirect`] under [`CatalogMode::Prefer`] and,
/// when `save_catalog_name` is set, under [`CatalogMode::Manual`].
pub fn decide_catalog<Reporter: self::Reporter>(
    catalog_mode: CatalogMode,
    save_catalog_name: Option<&str>,
    catalogs: &Catalogs,
    dep: &CatalogModeDep<'_>,
    prefix: &str,
) -> Result<CatalogDecision, CatalogVersionMismatchError> {
    let outcome = decide_catalog_outcome(catalog_mode, save_catalog_name, catalogs, dep, prefix)?;
    if let Some(warning) = outcome.warning {
        Reporter::emit(&warning);
    }
    Ok(outcome.decision)
}

/// Decide without emitting so concurrent callers can replay warnings in a
/// deterministic order.
pub(crate) fn decide_catalog_outcome(
    catalog_mode: CatalogMode,
    save_catalog_name: Option<&str>,
    catalogs: &Catalogs,
    dep: &CatalogModeDep<'_>,
    prefix: &str,
) -> Result<CatalogDecisionOutcome, CatalogVersionMismatchError> {
    if stays_out_of_catalogs(dep.bare_specifier) {
        return Ok(CatalogDecisionOutcome { decision: CatalogDecision::KeepDirect, warning: None });
    }

    if catalog_mode == CatalogMode::Manual && save_catalog_name.is_none() {
        return Ok(CatalogDecisionOutcome { decision: CatalogDecision::KeepDirect, warning: None });
    }

    let catalog_name = per_dep_catalog_name(dep.prev_specifier, save_catalog_name);
    let catalog_specifier = if catalog_name == DEFAULT_CATALOG_NAME {
        "catalog:".to_string()
    } else {
        format!("catalog:{catalog_name}")
    };
    let wanted =
        WantedDependency { alias: dep.alias.to_string(), bare_specifier: catalog_specifier };
    // Only a usable entry in another catalog can constrain an explicit reference.
    let target = resolve_from_catalog(catalogs, &wanted, CatalogAnchor::AsWritten);
    if let Some(requested) = parse_catalog_protocol(dep.bare_specifier) {
        if let CatalogResolutionResult::Found(found) = target
            && found.resolution.catalog_name != requested
        {
            // The reference names a catalog, so there is no direct version to warn about.
            if catalog_mode == CatalogMode::Manual {
                return Ok(CatalogDecisionOutcome {
                    decision: CatalogDecision::KeepDirect,
                    warning: None,
                });
            }
            return catalog_mismatch(catalog_mode, dep, prefix, &found.resolution.specifier);
        }
        return Ok(CatalogDecisionOutcome {
            decision: CatalogDecision::Catalog {
                manifest_specifier: dep.bare_specifier.to_string(),
                updated_entry: None,
            },
            warning: None,
        });
    }

    decide_catalog_entry(catalog_mode, target, dep, prefix, catalog_name, wanted.bare_specifier)
}

fn decide_catalog_entry(
    catalog_mode: CatalogMode,
    target: CatalogResolutionResult,
    dep: &CatalogModeDep<'_>,
    prefix: &str,
    catalog_name: &str,
    catalog_specifier: String,
) -> Result<CatalogDecisionOutcome, CatalogVersionMismatchError> {
    let entry = match target {
        CatalogResolutionResult::Found(found) => found.resolution.specifier,
        _ => {
            return Ok(CatalogDecisionOutcome {
                decision: CatalogDecision::Catalog {
                    manifest_specifier: catalog_specifier,
                    updated_entry: Some(CatalogEntry {
                        catalog_name: catalog_name.to_string(),
                        specifier: dep.bare_specifier.to_string(),
                    }),
                },
                warning: None,
            });
        }
    };

    // An entry that names the requested dist-tag already follows it, so it stays as written.
    if dep.requested_dist_tag == Some(entry.as_str()) {
        return Ok(CatalogDecisionOutcome {
            decision: CatalogDecision::Catalog {
                manifest_specifier: catalog_specifier,
                updated_entry: None,
            },
            warning: None,
        });
    }

    if catalog_covers(&entry, dep.bare_specifier) {
        let updated_entry = moved_catalog_entry(&entry, dep.bare_specifier)
            .map(|specifier| CatalogEntry { catalog_name: catalog_name.to_string(), specifier });
        return Ok(CatalogDecisionOutcome {
            decision: CatalogDecision::Catalog {
                manifest_specifier: catalog_specifier,
                updated_entry,
            },
            warning: None,
        });
    }

    catalog_mismatch(catalog_mode, dep, prefix, &entry)
}

fn catalog_mismatch(
    catalog_mode: CatalogMode,
    dep: &CatalogModeDep<'_>,
    prefix: &str,
    entry: &str,
) -> Result<CatalogDecisionOutcome, CatalogVersionMismatchError> {
    match catalog_mode {
        CatalogMode::Strict => Err(CatalogVersionMismatchError {
            catalog_dep: format!("{}@{entry}", dep.alias),
            wanted_dep: format!("{}@{}", dep.alias, dep.bare_specifier),
        }),
        // Manual mode gets here only when a catalog to save to was given.
        CatalogMode::Prefer | CatalogMode::Manual => Ok(CatalogDecisionOutcome {
            decision: CatalogDecision::KeepDirect,
            warning: Some(LogEvent::Pnpm(PnpmLog {
                level: LogLevel::Warn,
                message: format!(
                    r#"Catalog version mismatch for "{}": using direct version "{}" instead of catalog version "{entry}"."#,
                    dep.alias, dep.bare_specifier,
                ),
                prefix: prefix.to_string(),
            })),
        }),
    }
}

/// Whether a dependency written with `bare_specifier` has to stay direct
/// rather than move into a catalog.
#[must_use]
pub fn stays_out_of_catalogs(bare_specifier: &str) -> bool {
    // A `tool:` / `runtime:` specifier round-trips to `devEngines.runtime`
    // through the manifest writer; promoting it into a catalog would strand
    // it in `devDependencies`.
    is_tool_specifier(bare_specifier) || is_project_relative_path(bare_specifier)
}

/// Whether `specifier` names a path resolved against the project that
/// declares it, a `file:` / `link:` protocol, a bare path or tarball
/// filename, or a `workspace:` pointing at a directory rather than a range.
///
/// A catalog measures such a path from `pnpm-workspace.yaml`'s own
/// directory, so moving the specifier into one would point it somewhere
/// else than where `pnpm add` was run. Auto-cataloging leaves it alone
/// and keeps the dependency direct.
fn is_project_relative_path(specifier: &str) -> bool {
    is_local_filesystem_specifier(specifier) || is_workspace_local_path_specifier(specifier)
}

/// Whether the catalog entry already covers the wanted specifier, so the
/// dependency can keep resolving through the catalog: the entry names the
/// same specifier, or it is a range the wanted version satisfies.
///
/// A wanted range has to match the entry exactly. Keeping the catalog swaps
/// the wanted range for the entry's, so a merely narrower range would drop
/// what the dependency asked for, and pnpm does not widen the entry to make
/// room for it. A wanted version is different: `pnpm add` moves the catalog
/// onto the version it names.
pub(crate) fn catalog_covers(entry: &str, wanted: &str) -> bool {
    entry == wanted
        || matches!((parse_strict_semver_range(entry), Version::parse(wanted)), (Some(entry), Ok(wanted)) if entry.satisfies(&wanted))
}

/// The catalog entry that pins `wanted` under the operator `entry` declares,
/// or `None` when the entry stays as written: `wanted` is not a version, or
/// the entry is a range no single operator describes, such as
/// `>=1.2.0 <2.0.0`.
///
/// A covered version still moves the entry, so the version `add` or `update`
/// asked for is the one the whole catalog resolves to from then on. The range
/// is written the way `update` writes one it bumps to a resolved version.
fn moved_catalog_entry(entry: &str, wanted: &str) -> Option<String> {
    let version = Version::parse(wanted).ok()?;
    let moved = calc_version_range(&version, Some(entry), None, RangeSpecStyle::Major);
    (moved != entry).then_some(moved)
}

/// The catalog group a dependency belongs to: a previous `catalog:<name>`
/// specifier pins the named group; otherwise the global `--save-catalog-name`,
/// falling back to the default catalog.
pub(crate) fn per_dep_catalog_name<'a>(
    prev_specifier: Option<&'a str>,
    save_catalog_name: Option<&'a str>,
) -> &'a str {
    prev_specifier
        .and_then(parse_catalog_protocol)
        .or(save_catalog_name)
        .unwrap_or(DEFAULT_CATALOG_NAME)
}

#[cfg(test)]
mod tests;
