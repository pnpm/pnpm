//! Expansion of an override whose wildcard target has a `catalog:` value
//! into one entry per catalog entry the wildcard matches.

use pnpm_catalogs_types::{
    Catalogs,
    parse_catalog_protocol,
};
use pnpm_matcher::WildcardMatcher;

use super::{
    PackageSelector,
    ParseOverridesError,
    VersionOverride,
    check_converge,
    resolve_catalog_in_value,
    split_parent_selector,
};

/// The names among `names` that the wildcard target name `pattern` of an
/// override matches. A name holding a wildcard character never matches:
/// it is no package name, and an expanded override would compile it as a
/// pattern of its own.
pub fn catalog_entries_matching<'names>(
    pattern: &str,
    names: impl IntoIterator<Item = &'names String>,
) -> impl Iterator<Item = &'names String> {
    let matcher = WildcardMatcher::new(pattern);
    names
        .into_iter()
        .filter(|name| !name.contains(['*', '?']))
        .filter(move |name| matcher.matches(name))
}

/// Expand an entry whose wildcard target has a `catalog:` value into one
/// entry per matching name in the referenced catalog, in the catalog's
/// name order. A wildcard that matches no entry is an error.
pub(super) fn expand(
    mut wildcard_entry: VersionOverride,
    catalogs: &Catalogs,
) -> Result<Vec<VersionOverride>, ParseOverridesError> {
    // A wildcard target has no exact catalog entry, so `check_converge`
    // never reads the value it is given here.
    wildcard_entry.converge = check_converge(
        &wildcard_entry.selector,
        wildcard_entry.parent_pkg.as_ref(),
        &wildcard_entry.target_pkg,
        &wildcard_entry.new_bare_specifier,
    )?;
    let pattern = &wildcard_entry.target_pkg.name;
    let catalog_name = parse_catalog_protocol(&wildcard_entry.new_bare_specifier)
        .expect("only `catalog:` values are expanded");
    let catalog_names = catalogs
        .get(catalog_name)
        .into_iter()
        .flat_map(|catalog| catalog.keys());
    let expanded = catalog_entries_matching(pattern, catalog_names)
        .map(|name| expand_to_catalog_entry(&wildcard_entry, name, catalogs))
        .collect::<Result<Vec<_>, _>>()?;
    if expanded.is_empty() {
        return Err(ParseOverridesError::CatalogInOverrides {
            message: format!(
                "No catalog entry matching '{pattern}' was found for catalog '{catalog_name}'.",
            ),
        });
    }
    Ok(expanded)
}

fn expand_to_catalog_entry(
    wildcard_entry: &VersionOverride,
    name: &str,
    catalogs: &Catalogs,
) -> Result<VersionOverride, ParseOverridesError> {
    let pattern = &wildcard_entry.target_pkg.name;
    Ok(VersionOverride {
        target_pkg: PackageSelector { name: name.to_string(), ..wildcard_entry.target_pkg.clone() },
        new_bare_specifier: resolve_catalog_in_value(
            catalogs,
            name.to_string(),
            &wildcard_entry.new_bare_specifier,
        )?,
        expanded_lockfile_key: Some(replace_target_name(&wildcard_entry.selector, pattern, name)),
        ..wildcard_entry.clone()
    })
}

/// `selector` with `name` in place of its target name `pattern`.
fn replace_target_name(selector: &str, pattern: &str, name: &str) -> String {
    let (parent, target) = match split_parent_selector(selector) {
        Some((parent, target)) => (Some(parent), target.trim_start()),
        None => (None, selector),
    };
    let rest = target.strip_prefix(pattern).expect("a target selector starts with its target name");
    match parent {
        Some(parent) => format!("{parent}>{name}{rest}"),
        None => format!("{name}{rest}"),
    }
}

/// Reject an expanded entry that another override can compete with for
/// the same dependency. See
/// [`ParseOverridesError::OverlappingCatalogWildcard`].
pub(super) fn reject_overlaps(overrides: &[VersionOverride]) -> Result<(), ParseOverridesError> {
    for expansion in overrides.iter().filter(|entry| entry.expanded_lockfile_key.is_some()) {
        let competitor = overrides
            .iter()
            .filter(|other| other.selector != expansion.selector)
            .find(|other| can_compete(expansion, other));
        if let Some(other) = competitor {
            return Err(ParseOverridesError::OverlappingCatalogWildcard {
                selector: expansion.selector.clone(),
                other: other.selector.clone(),
                name: expansion.target_pkg.name.clone(),
            });
        }
    }
    Ok(())
}

/// Whether `other` can match a dependency `expansion` matches and get as
/// far as the precedence rule that compares target names. Precedence
/// compares the parent selectors first, and two different exact parent
/// names never match the same package.
fn can_compete(expansion: &VersionOverride, other: &VersionOverride) -> bool {
    WildcardMatcher::new(&other.target_pkg.name).matches(&expansion.target_pkg.name)
        && parents_can_tie(expansion.parent_pkg.as_ref(), other.parent_pkg.as_ref())
}

fn parents_can_tie(lhs: Option<&PackageSelector>, rhs: Option<&PackageSelector>) -> bool {
    match (lhs, rhs) {
        (None, None) => true,
        (Some(lhs), Some(rhs)) => {
            let lhs_is_wildcard = lhs.name.contains('*');
            lhs_is_wildcard == rhs.name.contains('*') && (lhs_is_wildcard || lhs.name == rhs.name)
        }
        _ => false,
    }
}
