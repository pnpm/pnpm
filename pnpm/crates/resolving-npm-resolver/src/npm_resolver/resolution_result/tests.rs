use pnpm_resolving_resolver_base::NonDeprecatedAlternative;
use pretty_assertions::assert_eq;
use serde_json::json;

use super::find_non_deprecated_alternative;
use crate::pick_package_from_meta::{
    RegistryPackageSpec,
    RegistryPackageSpecType,
};
use pnpm_registry::Package;

/// A packument of `acme` listing `versions`, each deprecated with the
/// message beside it, and published at the times in `time`.
fn packument(versions: &[(&str, Option<&str>)], time: &[(&str, &str)]) -> Package {
    let versions: serde_json::Map<String, serde_json::Value> = versions
        .iter()
        .map(|(version, deprecated)| {
            let mut manifest = json!({ "name": "acme", "version": version });
            if let Some(message) = deprecated {
                manifest["deprecated"] = json!(message);
            }
            (version.to_string(), manifest)
        })
        .collect();
    let time: serde_json::Map<String, serde_json::Value> = time
        .iter()
        .map(|(version, published)| (version.to_string(), json!(published)))
        .collect();
    serde_json::from_value(json!({
        "name": "acme",
        "dist-tags": {},
        "versions": versions,
        "time": time,
    }))
    .expect("packument")
}

fn range_spec(range: &str) -> RegistryPackageSpec {
    RegistryPackageSpec {
        name: "acme".to_string(),
        fetch_spec: range.to_string(),
        spec_type: RegistryPackageSpecType::Range,
        revision: None,
        normalized_bare_specifier: None,
    }
}

fn alternative(version: &str, outside_declared_range: bool) -> Option<NonDeprecatedAlternative> {
    Some(NonDeprecatedAlternative { version: version.to_string(), outside_declared_range })
}

#[test]
fn a_pick_that_is_not_deprecated_has_no_alternative() {
    let meta = packument(&[("1.0.0", None), ("2.0.0", None)], &[]);
    let found = find_non_deprecated_alternative(&meta, "1.0.0", &range_spec("^1.0.0"), None, None);
    assert_eq!(found, None);
}

/// The alternative is the highest version not deprecated, wherever it sits
/// relative to the pick, past deprecated versions above it.
#[test]
fn the_alternative_is_the_highest_version_not_deprecated() {
    let meta = packument(
        &[("1.0.0", None), ("1.1.0", None), ("1.2.0", Some("broken")), ("2.0.0", Some("broken"))],
        &[],
    );
    let found = find_non_deprecated_alternative(&meta, "1.2.0", &range_spec("^1.0.0"), None, None);
    assert_eq!(found, alternative("1.1.0", false));
    let found = find_non_deprecated_alternative(&meta, "2.0.0", &range_spec("^2.0.0"), None, None);
    assert_eq!(found, alternative("1.1.0", true));
}

/// A version the release-age cutoff refuses is passed over for the next
/// one down, so the warning never names a version pnpm would not install.
#[test]
fn the_alternative_clears_the_release_age_cutoff() {
    let meta = packument(
        &[("1.0.0", None), ("1.1.0", None), ("1.2.0", Some("broken"))],
        &[
            ("1.0.0", "2024-01-01T00:00:00.000Z"),
            ("1.1.0", "2025-06-01T00:00:00.000Z"),
            ("1.2.0", "2024-06-01T00:00:00.000Z"),
        ],
    );
    let cutoff = pnpm_time::parse_rfc3339("2025-01-01T00:00:00.000Z").expect("cutoff");
    let found =
        find_non_deprecated_alternative(&meta, "1.2.0", &range_spec("^1.0.0"), Some(cutoff), None);
    assert_eq!(found, alternative("1.0.0", false));
}

/// Versions that differ only in build metadata rank equal, and the
/// lexically first of them is named, as every pick chooses among equals.
#[test]
fn equal_alternatives_resolve_to_the_lexically_first() {
    let meta = packument(&[("1.0.0+b", None), ("1.0.0+a", None), ("1.1.0", Some("broken"))], &[]);
    let found = find_non_deprecated_alternative(&meta, "1.1.0", &range_spec("^1.0.0"), None, None);
    assert_eq!(found, alternative("1.0.0+a", false));
}

#[test]
fn every_version_deprecated_leaves_no_alternative() {
    let meta = packument(&[("1.0.0", Some("broken")), ("1.1.0", Some("broken"))], &[]);
    let found = find_non_deprecated_alternative(&meta, "1.1.0", &range_spec("^1.0.0"), None, None);
    assert_eq!(found, None);
}
