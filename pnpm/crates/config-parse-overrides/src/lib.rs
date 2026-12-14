//! Splits each `pnpm.overrides` entry from `pnpm-workspace.yaml`
//! (or the root manifest's `pnpm.overrides`) into the structured shape
//! the resolver / read-package hook can act on.
//!
//! Catalog protocol: when the override value uses the `catalog:` form
//! it is resolved against the workspace's named catalogs before being
//! stored on the parsed entry. Pass an empty
//! [`Catalogs`] map when the caller has no catalogs configured, any
//! `catalog:` value will then fall through to the missing-entry branch.
//! A wildcard target with a `catalog:` value expands to one entry per
//! catalog entry whose name the wildcard matches. See
//! [`VersionOverride::expanded_lockfile_key`].

pub use catalog_wildcard::catalog_entries_matching;
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use node_semver::Version;
use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::{
    Catalogs,
    parse_catalog_protocol,
};
use pnpm_resolving_parse_wanted_dependency::parse_wanted_dependency;
use std::collections::HashMap;

/// A parsed `pnpm.overrides` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionOverride {
    /// The raw key from the overrides map, preserved verbatim so
    /// downstream code can surface it in diagnostics and key into the
    /// original config.
    pub selector: String,

    /// Set when the selector uses the `parent>child` form. `None` for
    /// "generic" overrides that apply regardless of the parent.
    pub parent_pkg: Option<PackageSelector>,

    /// The dependency the override targets.
    pub target_pkg: PackageSelector,

    /// The replacement spec (or `-` to delete, or a `link:`/`file:`
    /// reference). `catalog:` references are resolved against the
    /// workspace's catalogs before this is stored, so downstream
    /// consumers never see the `catalog:` form here.
    pub new_bare_specifier: String,

    /// `true` for empty-range selectors (`"pkg@"`): a convergence
    /// override. It applies to a dependency edge only when
    /// [`Self::new_bare_specifier`] (always an exact version) satisfies
    /// the edge's declared range, so applying it can never violate a
    /// consumer's range.
    pub converge: bool,

    /// Set on an entry expanded from a wildcard target with a `catalog:`
    /// value, where [`Self::target_pkg`] names the matched catalog entry
    /// and [`Self::selector`] keeps the key as written. Holds that key
    /// with the catalog entry's name in place of the wildcard, which
    /// `pnpm-lock.yaml#overrides` records, so a change to a matched
    /// catalog entry makes the lockfile outdated.
    pub expanded_lockfile_key: Option<String>,
}

impl VersionOverride {
    /// Whether the target was written as a wildcard, including an entry
    /// expanded from one.
    #[must_use]
    pub fn has_wildcard_target(&self) -> bool {
        self.expanded_lockfile_key.is_some() || self.target_pkg.name.contains('*')
    }

    /// The key `pnpm-lock.yaml#overrides` records this entry under.
    #[must_use]
    pub fn lockfile_key(&self) -> &str {
        self.expanded_lockfile_key.as_deref().unwrap_or(&self.selector)
    }
}

/// Which dependency map a `:prod`, `:optional`, or `:peer`
/// pseudo-selector in `overrides` restricts the target to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverrideDependencyType {
    Prod,
    Optional,
    Peer,
}

/// A name (and optional version-range scope) used to identify either
/// the parent or the target of a [`VersionOverride`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSelector {
    pub name: String,
    pub bare_specifier: Option<String>,
    pub dep_type: Option<OverrideDependencyType>,
}

/// Failure modes of [`parse_overrides`] and [`parse_pkg_and_parent_selector`].
#[derive(Debug, Display, Error, Diagnostic, PartialEq, Eq)]
pub enum ParseOverridesError {
    /// The selector half (either the parent or the target) doesn't
    /// resolve to a package name.
    #[display(r#"Cannot parse the "{selector}" selector"#)]
    #[diagnostic(code(ERR_PNPM_INVALID_SELECTOR))]
    InvalidSelector {
        #[error(not(source))]
        selector: String,
    },

    /// The override value uses the `catalog:` protocol but the
    /// configured catalogs can't resolve it (missing entry, recursive
    /// definition, or forbidden inner protocol).
    #[display("Could not resolve a catalog in the overrides: {message}")]
    #[diagnostic(code(ERR_PNPM_CATALOG_IN_OVERRIDES))]
    CatalogInOverrides {
        #[error(not(source))]
        message: String,
    },

    /// A `parent>child` selector uses an empty range on either side.
    /// The empty-range form is reserved for standalone convergence
    /// overrides.
    #[display(
        r#"Cannot use an empty range in the "{selector}" selector: convergence overrides ("pkg@") cannot be combined with parent>child selectors"#
    )]
    #[diagnostic(code(ERR_PNPM_INVALID_CONVERGENCE_OVERRIDE))]
    EmptyRangeInParentChildSelector {
        #[error(not(source))]
        selector: String,
    },

    /// A convergence override's (catalog-resolved) value is not an
    /// exact semver version. Ranges, dist-tags, `-`, and protocol
    /// specs have no defined "satisfies" relation against a declared
    /// range.
    #[display(
        r#"The value of the convergence override "{selector}" must be an exact version, but got "{value}""#
    )]
    #[diagnostic(code(ERR_PNPM_INVALID_CONVERGENCE_OVERRIDE))]
    ConvergenceValueNotExactVersion {
        #[error(not(source))]
        selector: String,
        #[error(not(source))]
        value: String,
    },

    /// An override value starts with `$`, the syntax that copied the
    /// specifier the root manifest declares for a dependency.
    #[display(r#"The value "{value}" of the "{selector}" override references a dependency with "$", which is no longer supported"#)]
    #[diagnostic(
        code(ERR_PNPM_OVERRIDE_VERSION_REFERENCE),
        help(r#"Define the version in a catalog and reference it with the "catalog:" protocol. See https://pnpm.io/catalogs"#)
    )]
    VersionReference {
        #[error(not(source))]
        selector: String,
        #[error(not(source))]
        value: String,
    },

    /// A wildcard target with a `catalog:` value expands to `name`, and
    /// another override can compete with it for the same dependency.
    /// `pnpm-lock.yaml#overrides` records the expansion under an exact
    /// key, which ranks differently from a wildcard when read back, so
    /// the competition is rejected.
    #[display(
        r#"The override "{selector}" takes "{name}" from a catalog, and the override "{other}" also matches "{name}". Narrow the wildcard or remove one of them."#
    )]
    #[diagnostic(code(ERR_PNPM_OVERLAPPING_CATALOG_OVERRIDE))]
    OverlappingCatalogWildcard {
        #[error(not(source))]
        selector: String,
        #[error(not(source))]
        other: String,
        #[error(not(source))]
        name: String,
    },
}

/// Parse the `pnpm.overrides` map into structured [`VersionOverride`] entries.
///
/// Iteration follows the input map's iterator order. `HashMap` is
/// unordered, so the returned `Vec` is *not* guaranteed to match
/// the input's insertion order, for that, use
/// [`parse_overrides_iter`] with an ordered map (e.g. `IndexMap`)
/// or pre-sort by key.
pub fn parse_overrides(
    overrides: &HashMap<String, String>,
    catalogs: &Catalogs,
) -> Result<Vec<VersionOverride>, ParseOverridesError> {
    parse_overrides_iter(overrides.iter(), catalogs)
}

/// Stable-ordered variant of [`parse_overrides`] for callers that
/// drive their input through an ordered map (e.g. `IndexMap`) and want
/// the same ordering preserved on the output.
pub fn parse_overrides_iter<'a, Iter>(
    overrides: Iter,
    catalogs: &Catalogs,
) -> Result<Vec<VersionOverride>, ParseOverridesError>
where
    Iter: IntoIterator<Item = (&'a String, &'a String)>,
{
    let iter = overrides.into_iter();
    let (lower_bound, _) = iter.size_hint();
    let mut out = Vec::with_capacity(lower_bound);
    let mut declarations = Vec::with_capacity(lower_bound);
    for (declaration, (selector, new_bare_specifier)) in iter.enumerate() {
        let entries = parse_override(selector, new_bare_specifier, catalogs)?;
        declarations.resize(declarations.len() + entries.len(), declaration);
        out.extend(entries);
    }
    catalog_wildcard::reject_overlaps(&out, &declarations)?;
    Ok(out)
}

/// Parse one written override into its entries: one, or one per matched
/// catalog entry for a wildcard target with a `catalog:` value.
fn parse_override(
    selector: &str,
    new_bare_specifier: &str,
    catalogs: &Catalogs,
) -> Result<Vec<VersionOverride>, ParseOverridesError> {
    let trimmed_selector = selector.trim();
    if new_bare_specifier.starts_with('$') {
        return Err(ParseOverridesError::VersionReference {
            selector: trimmed_selector.to_string(),
            value: new_bare_specifier.to_string(),
        });
    }
    let (parent_pkg, target_pkg) = parse_pkg_and_parent_selector(trimmed_selector)?;
    if target_pkg.name.contains('*') && parse_catalog_protocol(new_bare_specifier).is_some() {
        let wildcard_entry = VersionOverride {
            selector: trimmed_selector.to_string(),
            parent_pkg,
            target_pkg,
            new_bare_specifier: new_bare_specifier.to_string(),
            converge: false,
            expanded_lockfile_key: None,
        };
        return catalog_wildcard::expand(wildcard_entry, catalogs);
    }
    let resolved_specifier =
        resolve_catalog_in_value(catalogs, target_pkg.name.clone(), new_bare_specifier)?;
    let converge =
        check_converge(trimmed_selector, parent_pkg.as_ref(), &target_pkg, &resolved_specifier)?;
    Ok(vec![VersionOverride {
        selector: trimmed_selector.to_string(),
        parent_pkg,
        target_pkg,
        new_bare_specifier: resolved_specifier,
        converge,
        expanded_lockfile_key: None,
    }])
}

/// Flatten parsed overrides back into the
/// [`VersionOverride::lockfile_key`] → `newBareSpecifier` map shape used
/// by lockfile freshness checks.
/// The resulting map's values are post-catalog-resolution, so it
/// compares apples-to-apples against `lockfile.overrides`, which is
/// written out with `catalog:` already expanded.
#[must_use]
pub fn create_overrides_map_from_parsed(
    parsed_overrides: &[VersionOverride],
) -> HashMap<String, String> {
    parsed_overrides
        .iter()
        .map(|entry| (entry.lockfile_key().to_string(), entry.new_bare_specifier.clone()))
        .collect()
}

/// Split a raw selector key into its (optional) parent half and its
/// target half.
pub fn parse_pkg_and_parent_selector(
    selector: &str,
) -> Result<(Option<PackageSelector>, PackageSelector), ParseOverridesError> {
    let trimmed_selector = selector.trim();
    if let Some((parent_selector, child_selector)) = split_parent_selector(trimmed_selector) {
        if find_parent_delimiter(child_selector).is_some() {
            return Err(ParseOverridesError::InvalidSelector {
                selector: child_selector.to_string(),
            });
        }
        Ok((Some(parse_parent_selector(parent_selector)?), parse_target_selector(child_selector)?))
    } else {
        Ok((None, parse_target_selector(trimmed_selector)?))
    }
}

/// Split a `parent>child` selector at its delimiter, so a `>` inside the
/// parent's range, as in `parent@>=1.0.0>child`, stays part of the parent.
/// Returns `None` for a selector without a parent.
#[must_use]
pub fn split_parent_selector(selector: &str) -> Option<(&str, &str)> {
    let delimiter_idx = find_parent_delimiter(selector)?;
    Some((&selector[..delimiter_idx], &selector[delimiter_idx + 1..]))
}

/// Position of the `>` byte that separates parent from child, when
/// the byte immediately before it is not ` `, `|`, or `@`. Returns
/// `None` for selectors that lack a `parent>child` form.
///
/// Matches the regex `/[^ |@]>/` and returns the index of the `>` itself.
fn find_parent_delimiter(selector: &str) -> Option<usize> {
    selector
        .as_bytes()
        .windows(2)
        .enumerate()
        .find_map(|(idx, window)| {
            if matches!(window[0], b' ' | b'|' | b'@') {
                None
            } else if window[1] == b'>' {
                Some(idx + 1)
            } else {
                None
            }
        })
}

/// Decide [`VersionOverride::converge`] for a parsed entry: a
/// standalone selector with an empty-string range (`"pkg@"`) is a
/// convergence override, and its (catalog-resolved) value must be an
/// exact semver version. Runs after catalog resolution so a
/// `catalog:` value is validated in its resolved form.
fn check_converge(
    selector: &str,
    parent_pkg: Option<&PackageSelector>,
    target_pkg: &PackageSelector,
    new_bare_specifier: &str,
) -> Result<bool, ParseOverridesError> {
    let empty_range_in_parent_child_selector = parent_pkg.is_some_and(|parent| {
        parent.bare_specifier.as_deref() == Some("")
            || target_pkg.bare_specifier.as_deref() == Some("")
    });
    if empty_range_in_parent_child_selector {
        return Err(ParseOverridesError::EmptyRangeInParentChildSelector {
            selector: selector.to_string(),
        });
    }
    if target_pkg.bare_specifier.as_deref() != Some("") {
        return Ok(false);
    }
    if target_pkg.name.contains('*') || target_pkg.dep_type.is_some() {
        return Err(ParseOverridesError::InvalidSelector { selector: selector.to_string() });
    }
    if Version::parse(new_bare_specifier).is_err() {
        return Err(ParseOverridesError::ConvergenceValueNotExactVersion {
            selector: selector.to_string(),
            value: new_bare_specifier.to_string(),
        });
    }
    Ok(true)
}

fn parse_parent_selector(selector: &str) -> Result<PackageSelector, ParseOverridesError> {
    let parsed = parse_target_selector(selector)?;
    if parsed.dep_type.is_some() {
        return Err(ParseOverridesError::InvalidSelector { selector: selector.to_string() });
    }
    Ok(parsed)
}

fn parse_target_selector(selector: &str) -> Result<PackageSelector, ParseOverridesError> {
    let trimmed_selector = selector.trim();
    let (without_type, dep_type) = strip_dep_type(trimmed_selector);
    let wanted = parse_wanted_dependency(without_type);
    let Some(name) = wanted.alias else {
        return Err(ParseOverridesError::InvalidSelector { selector: selector.to_string() });
    };
    if wanted.bare_specifier
        .as_deref()
        .is_some_and(|spec| spec.contains(':'))
    {
        return Err(ParseOverridesError::InvalidSelector { selector: selector.to_string() });
    }
    Ok(PackageSelector { name, bare_specifier: wanted.bare_specifier, dep_type })
}

fn strip_dep_type(selector: &str) -> (&str, Option<OverrideDependencyType>) {
    match strip_pseudo_selector(
        selector,
        &[
            (":prod", OverrideDependencyType::Prod),
            (":optional", OverrideDependencyType::Optional),
            (":peer", OverrideDependencyType::Peer),
        ],
    ) {
        (rest, Some(dep_type)) if !rest.is_empty() => (rest, Some(dep_type)),
        _ => (selector, None),
    }
}

/// Split a trailing pseudo-selector, one of the `(suffix, value)` pairs in
/// `pseudo_selectors`, off `selector`. A suffix that follows an `@` belongs
/// to a version range, so it is not split off.
#[must_use]
pub fn strip_pseudo_selector<'selector, Value: Copy>(
    selector: &'selector str,
    pseudo_selectors: &[(&str, Value)],
) -> (&'selector str, Option<Value>) {
    pseudo_selectors
        .iter()
        .find_map(|(suffix, value)| {
            selector
                .strip_suffix(suffix)
                .filter(|rest| !rest.ends_with('@'))
                .map(|rest| (rest, Some(*value)))
        })
        .unwrap_or((selector, None))
}

/// Run the override value through the catalog resolver.
///
/// A `file:` / `link:` entry keeps the path as the catalog wrote it.
/// The overrider that applies the result anchors a local target itself,
/// at the same root it uses for one written directly in `overrides`, so
/// re-anchoring here would move the path twice.
fn resolve_catalog_in_value(
    catalogs: &Catalogs,
    target_name: String,
    new_bare_specifier: &str,
) -> Result<String, ParseOverridesError> {
    let wanted =
        WantedDependency { alias: target_name, bare_specifier: new_bare_specifier.to_string() };
    match resolve_from_catalog(catalogs, &wanted, CatalogAnchor::AsWritten) {
        CatalogResolutionResult::Found(found) => Ok(found.resolution.specifier),
        CatalogResolutionResult::Unused => Ok(new_bare_specifier.to_string()),
        CatalogResolutionResult::Misconfiguration(misconfiguration) => {
            Err(ParseOverridesError::CatalogInOverrides {
                message: misconfiguration.error.to_string(),
            })
        }
    }
}

mod catalog_wildcard;

#[cfg(test)]
mod tests;
