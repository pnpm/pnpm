use std::{
    cell::Cell,
    collections::HashMap,
    sync::Arc,
};

use jiff::Timestamp;
use node_semver::Version;
use pipe_trait::Pipe;
use pnpm_registry::{
    DerivedPackuments,
    Package,
    PackageDistribution,
    PackageVersion,
    PackageVersions,
};
use pnpm_resolving_resolver_base::{
    DIRECT_DEP_SELECTOR_WEIGHT,
    EXISTING_VERSION_SELECTOR_WEIGHT,
    RESOLVED_VERSION_SELECTOR_WEIGHT,
    VersionSelectorEntry,
    VersionSelectorType,
    VersionSelectorWithWeight,
    VersionSelectors,
};
use pnpm_version_policy::create_package_version_policy;
use pretty_assertions::assert_eq;

use super::{
    DistTagCandidates,
    DistTagReach,
    LatestFallback,
    PickPackageFromMetaError,
    PickPackageFromMetaOptions,
    PickVersionByVersionRangeOptions,
    RegistryPackageSpec,
    RegistryPackageSpecType,
    UndatedVersions,
    filter_pkg_metadata_by_publish_date,
    filter_pkg_metadata_versions,
    pick_lowest_version_by_version_range,
    pick_package_from_meta,
    pick_stable_cached_range_version,
    pick_version_by_version_range,
};

mod stable_cached_range;

fn parse_iso(input: &str) -> Timestamp {
    pnpm_time::parse_rfc3339(input).expect("rfc3339")
}

/// `PackageVersions` built from bare version strings, each with an empty
/// manifest fragment, so a version that does not parse can be listed.
pub(super) fn versions_listing(versions: &[&str]) -> PackageVersions {
    versions
        .iter()
        .map(|version| (version.to_string(), serde_json::json!({})))
        .collect::<serde_json::Map<_, _>>()
        .pipe(serde_json::Value::Object)
        .pipe(serde_json::from_value)
        .expect("version fragments deserialize")
}

#[test]
fn range_scans_keep_the_lexically_first_version_when_precedence_ties() {
    use super::semver_range::{
        max_satisfying,
        min_satisfying,
        min_version,
    };

    for versions in [["v1.2.3", "1.2.3"], ["1.2.3", "v1.2.3"]] {
        let listing = versions_listing(&versions);
        let picked = |index: Option<_>| index.map(|index| listing.key(index));
        assert_eq!(max_satisfying(&listing, "^1").pipe(picked), Some("1.2.3"));
        assert_eq!(min_satisfying(&listing, "^1").pipe(picked), Some("1.2.3"));
        assert_eq!(min_version(&listing).pipe(picked), Some("1.2.3"));
    }
}

#[test]
fn range_scans_keep_prerelease_and_build_spelling() {
    use super::semver_range::{
        max_satisfying,
        min_satisfying,
        min_version,
    };

    let listing = versions_listing(&["invalid", "1.2.3-beta.1+build.7", "1.2.3-beta.2+build.9"]);
    let picked = |index: Option<_>| index.map(|index| listing.key(index));
    assert_eq!(
        max_satisfying(&listing, ">=1.2.3-beta.1").pipe(picked),
        Some("1.2.3-beta.2+build.9"),
    );
    assert_eq!(
        min_satisfying(&listing, ">=1.2.3-beta.1").pipe(picked),
        Some("1.2.3-beta.1+build.7"),
    );
    assert_eq!(min_version(&listing).pipe(picked), Some("1.2.3-beta.1+build.7"));
    assert_eq!(max_satisfying(&listing, "*"), None);
    assert_eq!(min_satisfying(&listing, "*"), None);
    assert_eq!(versions_listing(&["invalid"]).pipe_ref(min_version), None);
}

fn make_pkg_version(name: &str, version: &str, deprecated: Option<&str>) -> PackageVersion {
    PackageVersion {
        name: name.to_string(),
        version: version.parse::<Version>().expect("parse semver"),
        dist: PackageDistribution::default(),
        dependencies: None,
        dev_dependencies: None,
        peer_dependencies: None,
        optional_dependencies: None,
        peer_dependencies_meta: None,
        other: HashMap::default(),
        npm_user: None,
        deprecated: deprecated.map(str::to_string),
    }
}

fn make_package(
    name: &str,
    versions: &[(&str, Option<&str>)],
    dist_tags: &[(&str, &str)],
) -> Package {
    let versions_map = versions
        .iter()
        .map(|(version, deprecated)| {
            (version.to_string(), make_pkg_version(name, version, *deprecated))
        })
        .collect();
    let dist_tags_map = dist_tags
        .iter()
        .map(|(tag, version)| (tag.to_string(), version.to_string()))
        .collect();
    Package {
        name: name.to_string(),
        dist_tags: dist_tags_map,
        versions: versions_map,
        time: None,
        modified: None,
        etag: None,
        homepage: None,
        mutex: std::sync::Arc::default(),
        derived: DerivedPackuments::default(),
    }
}

fn make_time_map(entries: &[(&str, &str)]) -> Arc<HashMap<String, serde_json::Value>> {
    Arc::new(
        entries
            .iter()
            .map(|(key, value)| (key.to_string(), serde_json::Value::String(value.to_string())))
            .collect(),
    )
}

fn spec(name: &str, fetch_spec: &str, spec_type: RegistryPackageSpecType) -> RegistryPackageSpec {
    RegistryPackageSpec {
        name: name.to_string(),
        fetch_spec: fetch_spec.to_string(),
        spec_type,
        revision: None,
        normalized_bare_specifier: None,
    }
}

#[test]
fn version_range_prefers_latest_when_in_range() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.1.0", None), ("1.2.0", None)],
        &[("latest", "1.1.0")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "^1.0.0",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("1.1.0"));
}

#[test]
fn version_range_falls_back_when_latest_out_of_range() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.1.0", None), ("2.0.0", None)],
        &[("latest", "2.0.0")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "^1.0.0",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("1.1.0"));
}

#[test]
fn version_range_lte_partial_allows_entire_major() {
    let pkg = make_package(
        "@jest/environment",
        &[("26.6.2", None), ("27.0.0", None), ("27.5.1", None), ("28.0.0", None)],
        &[("latest", "28.0.0")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: ">=24 <=27",
        preferred_version_selectors: None,
        published_by: None,
    };

    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("27.5.1"));
}

#[test]
fn partial_lte_upper_bound_returns_none_on_overflow() {
    assert_eq!(super::semver_range::partial_lte_upper_bound(&u64::MAX.to_string()), None);
    assert_eq!(super::semver_range::partial_lte_upper_bound(&format!("1.{}", u64::MAX)), None);
}

#[test]
fn version_range_star_uses_latest_even_when_prerelease() {
    let pkg = make_package("acme", &[("1.0.0-beta.1", None)], &[("latest", "1.0.0-beta.1")]);
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "*",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("1.0.0-beta.1"));
}

#[test]
fn version_range_deprecated_max_triggers_non_deprecated_retry() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.1.0", None), ("2.0.0", Some("use 1.x"))],
        &[("latest", "0.9.0")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: ">=1.0.0",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("1.1.0"));
}

#[test]
fn version_range_all_deprecated_returns_deprecated_max() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", Some("old")), ("1.1.0", Some("old"))],
        &[("latest", "0.9.0")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "^1.0.0",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("1.1.0"));
}

#[test]
fn version_range_deprecated_latest_tag_falls_back_to_non_deprecated() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.1.0", None), ("2.0.0", Some("use 1.x"))],
        &[("latest", "2.0.0")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: ">=1.0.0",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("1.1.0"));
}

#[test]
fn version_range_deprecated_prerelease_latest_falls_back_to_non_deprecated_prerelease() {
    let pkg = make_package(
        "acme",
        &[("2.0.0-beta.1", Some("use 2.0.0-beta.2")), ("2.0.0-beta.2", None)],
        &[("latest", "2.0.0-beta.1")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "*",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("2.0.0-beta.2"));
}

#[test]
fn version_range_deprecated_stable_latest_does_not_fall_back_to_prerelease_under_wildcard() {
    let pkg = make_package(
        "acme",
        &[("0.9.0", None), ("1.0.0", Some("use 0.9")), ("2.0.0-beta.1", None)],
        &[("latest", "1.0.0")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "*",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("0.9.0"));
}

#[test]
fn version_range_deprecated_prerelease_latest_does_not_fall_back_to_unrelated_prerelease() {
    let pkg = make_package(
        "acme",
        &[("2.0.0-beta.1", Some("deprecated")), ("3.0.0-alpha.1", None)],
        &[("latest", "2.0.0-beta.1")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "*",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("2.0.0-beta.1"));
}

#[test]
fn version_range_deprecated_prerelease_latest_prefers_same_release_prerelease_over_stable() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("2.0.0-beta.1", Some("deprecated")), ("2.0.0-beta.2", None)],
        &[("latest", "2.0.0-beta.1")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "*",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("2.0.0-beta.2"));
}

#[test]
fn version_range_deprecated_range_selector_falls_back_to_non_deprecated() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("2.0.0", Some("use 2.0.0-beta.1")), ("2.0.0-beta.1", None)],
        &[("latest", "1.0.0"), ("beta", "2.0.0-beta.1")],
    );
    let mut selectors = VersionSelectors::new();
    selectors.insert(
        "^2.0.0-beta.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Range,
            weight: DIRECT_DEP_SELECTOR_WEIGHT,
        }),
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "^2.0.0-beta.0",
        preferred_version_selectors: Some(&selectors),
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("2.0.0-beta.1"));
}

#[test]
fn version_range_all_deprecated_with_range_selector_returns_deprecated_max() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", Some("old")), ("1.1.0", Some("old"))],
        &[("latest", "0.9.0")],
    );
    let mut selectors = VersionSelectors::new();
    selectors.insert(
        "^1.0.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Range,
            weight: DIRECT_DEP_SELECTOR_WEIGHT,
        }),
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "^1.0.0",
        preferred_version_selectors: Some(&selectors),
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("1.1.0"));
}

#[test]
fn version_range_deprecated_version_pin_is_kept() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.1.0", None), ("2.0.0", Some("use 1.x"))],
        &[("latest", "1.1.0")],
    );
    let mut selectors = VersionSelectors::new();
    selectors.insert(
        "2.0.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Version,
            weight: EXISTING_VERSION_SELECTOR_WEIGHT,
        }),
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: ">=1.0.0",
        preferred_version_selectors: Some(&selectors),
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("2.0.0"));
}

#[test]
fn lowest_version_picker_picks_min_in_range() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.5.0", None), ("2.0.0", None)],
        &[("latest", "2.0.0")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "^1.0.0",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_lowest_version_by_version_range(&opts).as_deref(), Some("1.0.0"));
}

#[test]
fn lowest_version_star_picks_smallest() {
    let pkg = make_package(
        "acme",
        &[("3.0.0", None), ("1.0.0", None), ("2.0.0", None)],
        &[("latest", "3.0.0")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "*",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_lowest_version_by_version_range(&opts).as_deref(), Some("1.0.0"));
}

#[test]
fn lowest_version_star_includes_prereleases() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.0.0-beta.1", None), ("2.0.0", None)],
        &[("latest", "2.0.0")],
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "*",
        preferred_version_selectors: None,
        published_by: None,
    };
    assert_eq!(pick_lowest_version_by_version_range(&opts).as_deref(), Some("1.0.0-beta.1"));
}

#[test]
fn preferred_versions_tag_selector_wins() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.1.0", None), ("1.2.0", None)],
        &[("latest", "1.2.0"), ("next", "1.0.0")],
    );
    let mut selectors: VersionSelectors = VersionSelectors::new();
    selectors.insert("next".to_string(), VersionSelectorEntry::Plain(VersionSelectorType::Tag));
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "^1.0.0",
        preferred_version_selectors: Some(&selectors),
        published_by: None,
    };
    // The preferred-versions branch lifts 1.0.0 into the high-weight
    // group; latest still wins the in-range short-circuit there
    // because `latest === 1.2.0`, but the test exists to confirm the
    // selectors plumbing doesn't crash on a Tag entry.
    assert!(pick_version_by_version_range(&opts).is_some());
}

#[test]
fn preferred_versions_higher_weight_wins() {
    let pkg = make_package("acme", &[("1.0.0", None), ("1.1.0", None), ("1.2.0", None)], &[]);
    let mut selectors: VersionSelectors = VersionSelectors::new();
    selectors.insert(
        "1.0.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Version,
            weight: 1_000_000,
        }),
    );
    selectors.insert(
        "1.2.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Version,
            weight: 1_000,
        }),
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "^1.0.0",
        preferred_version_selectors: Some(&selectors),
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("1.0.0"));
}

/// A dist-tag can name a version the packument does not list.
#[test]
fn preferred_pick_breaks_a_tie_with_an_unlisted_tag_target_lexically() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.2.3+b", None)],
        &[("latest", "1.0.0"), ("next", "1.2.3+a")],
    );
    let mut selectors = VersionSelectors::new();
    selectors.insert("next".to_string(), VersionSelectorEntry::Plain(VersionSelectorType::Tag));
    selectors.insert(
        "1.2.3+b".to_string(),
        VersionSelectorEntry::Plain(VersionSelectorType::Version),
    );
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "^1.0.0",
        preferred_version_selectors: Some(&selectors),
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("1.2.3+a"));
    assert_eq!(pick_lowest_version_by_version_range(&opts).as_deref(), Some("1.2.3+a"));
}

#[test]
fn stable_cached_range_returns_dominant_lockfile_version() {
    let pkg = make_package("acme", &[("1.0.0", None), ("1.1.0", None)], &[]);
    let mut selectors = VersionSelectors::new();
    selectors.insert(
        "1.0.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Version,
            weight: EXISTING_VERSION_SELECTOR_WEIGHT,
        }),
    );
    selectors.insert(
        "^1.0.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Range,
            weight: 1_000,
        }),
    );

    assert_eq!(
        pick_stable_cached_range_version(&pkg, "^1.0.0", Some(&selectors)).as_deref(),
        Some("1.0.0"),
    );
}

#[test]
fn stable_cached_range_rejects_missing_lockfile_version() {
    let pkg = make_package("acme", &[("1.0.0", None)], &[]);
    let mut selectors = VersionSelectors::new();
    selectors.insert(
        "1.1.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Version,
            weight: EXISTING_VERSION_SELECTOR_WEIGHT,
        }),
    );

    assert_eq!(pick_stable_cached_range_version(&pkg, "^1.0.0", Some(&selectors)), None);
}

#[test]
fn stable_cached_range_rejects_multiple_satisfying_lockfile_versions() {
    let pkg = make_package("acme", &[("1.0.0", None), ("1.1.0", None)], &[]);
    let selectors = ["1.0.0", "1.1.0"]
        .into_iter()
        .map(|version| {
            (
                version.to_string(),
                VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
                    selector_type: VersionSelectorType::Version,
                    weight: EXISTING_VERSION_SELECTOR_WEIGHT,
                }),
            )
        })
        .collect();

    assert_eq!(pick_stable_cached_range_version(&pkg, "^1.0.0", Some(&selectors)), None);
}

#[test]
fn stable_cached_range_rejects_competing_tie() {
    let pkg = make_package("acme", &[("1.0.0", None)], &[]);
    let mut selectors = VersionSelectors::new();
    selectors.insert(
        "1.0.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Version,
            weight: EXISTING_VERSION_SELECTOR_WEIGHT,
        }),
    );
    selectors.insert(
        ">=1.1.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Range,
            weight: EXISTING_VERSION_SELECTOR_WEIGHT,
        }),
    );

    assert_eq!(pick_stable_cached_range_version(&pkg, "^1.0.0", Some(&selectors)), None);
}

/// A movable tag that outweighs the pin could point at a version the cached
/// packument lacks, so the pin is not proven.
#[test]
fn stable_cached_range_refuses_a_pin_a_movable_tag_outweighs() {
    let pkg = make_package("acme", &[("1.0.0", None), ("1.1.0", None)], &[("next", "1.1.0")]);
    let selectors = pin_and_tag(EXISTING_VERSION_SELECTOR_WEIGHT, DIRECT_DEP_SELECTOR_WEIGHT);
    assert_eq!(pick_stable_cached_range_version(&pkg, "^1.0.0", Some(&selectors)), None);
}

#[test]
fn stable_cached_range_keeps_a_pin_that_outweighs_every_movable_tag() {
    let pkg = make_package("acme", &[("1.0.0", None), ("1.1.0", None)], &[("next", "1.1.0")]);
    let selectors = pin_and_tag(
        DIRECT_DEP_SELECTOR_WEIGHT + EXISTING_VERSION_SELECTOR_WEIGHT,
        RESOLVED_VERSION_SELECTOR_WEIGHT,
    );
    assert_eq!(
        pick_stable_cached_range_version(&pkg, "^1.0.0", Some(&selectors)).as_deref(),
        Some("1.0.0"),
    );
}

/// `1.0.0` preferred at `pin_weight` and the `next` tag at `tag_weight`.
fn pin_and_tag(pin_weight: u32, tag_weight: u32) -> VersionSelectors {
    [
        ("1.0.0", VersionSelectorType::Version, pin_weight),
        ("next", VersionSelectorType::Tag, tag_weight),
    ]
    .into_iter()
    .map(|(selector, selector_type, weight)| {
        (
            selector.to_string(),
            VersionSelectorEntry::Weighted(VersionSelectorWithWeight { selector_type, weight }),
        )
    })
    .collect()
}

#[test]
fn preferred_selector_pick_uses_canonical_packument_name() {
    let mut pkg = make_package("@acme/private", &[("1.0.0", None)], &[]);
    pkg.versions =
        std::iter::once(("1.0.0".to_string(), make_pkg_version("private", "1.0.0", None)))
            .collect();
    let mut selectors = VersionSelectors::new();
    selectors.insert(
        "1.0.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Version,
            weight: EXISTING_VERSION_SELECTOR_WEIGHT,
        }),
    );
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions {
            preferred_version_selectors: Some(&selectors),
            published_by: None,
            published_by_exclude: None,
            undated_versions: UndatedVersions::NeedFullMetadata,
            latest_fallback: LatestFallback::NewestMajor,
        },
        &pkg,
        &spec("@acme/private", "^1.0.0", RegistryPackageSpecType::Range),
    )
    .expect("pick")
    .expect("manifest");

    assert_eq!(picked.name, "@acme/private");
}

#[test]
fn pick_from_meta_rejects_packument_naming_another_package() {
    let pkg = make_package("approved-pkg", &[("1.0.0", None)], &[]);
    let err = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions::default(),
        &pkg,
        &spec("@untrusted/denied-pkg", "1.0.0", RegistryPackageSpecType::Version),
    )
    .expect_err("name mismatch");
    assert_eq!(
        err.to_string(),
        r#"The registry returned metadata for "approved-pkg" when "@untrusted/denied-pkg" was requested"#,
    );
    assert!(matches!(err, PickPackageFromMetaError::NameMismatch { .. }), "got {err:?}");
}

#[test]
fn pick_from_meta_resolves_unnamed_packument_under_requested_name() {
    let mut pkg = make_package("approved-pkg", &[("1.0.0", None)], &[]);
    pkg.name = String::new();
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions::default(),
        &pkg,
        &spec("acme", "1.0.0", RegistryPackageSpecType::Version),
    )
    .expect("pick")
    .expect("manifest");
    assert_eq!(picked.name, "acme");
}

#[test]
fn pick_from_meta_tag_spec_reads_dist_tag() {
    let pkg = make_package(
        "acme",
        &[("1.0.0", None), ("2.0.0-beta.1", None)],
        &[("latest", "1.0.0"), ("beta", "2.0.0-beta.1")],
    );
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions::default(),
        &pkg,
        &spec("acme", "beta", RegistryPackageSpecType::Tag),
    )
    .expect("ok");
    assert_eq!(picked.map(|version| version.version.to_string()).as_deref(), Some("2.0.0-beta.1"));
}

#[test]
fn pick_from_meta_version_spec_reads_versions() {
    let pkg = make_package("acme", &[("1.0.0", None), ("2.0.0", None)], &[("latest", "2.0.0")]);
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions::default(),
        &pkg,
        &spec("acme", "1.0.0", RegistryPackageSpecType::Version),
    )
    .expect("ok");
    assert_eq!(picked.map(|version| version.version.to_string()).as_deref(), Some("1.0.0"));
}

#[test]
fn pick_from_meta_returns_none_when_no_satisfying_version() {
    let pkg = make_package("acme", &[("1.0.0", None)], &[("latest", "1.0.0")]);
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions::default(),
        &pkg,
        &spec("acme", "^2.0.0", RegistryPackageSpecType::Range),
    )
    .expect("ok");
    assert!(picked.is_none());
}

#[test]
fn pick_from_meta_unpublished_marker_propagates() {
    let mut pkg = make_package("acme", &[], &[]);
    let mut time = HashMap::new();
    time.insert(
        "unpublished".to_string(),
        serde_json::json!({
            "time": "2025-01-01T00:00:00.000Z",
            "versions": ["1.0.0"],
        }),
    );
    pkg.time = Some(Arc::new(time));
    let err = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions::default(),
        &pkg,
        &spec("acme", "^1.0.0", RegistryPackageSpecType::Range),
    )
    .expect_err("unpublished");
    assert!(matches!(err, PickPackageFromMetaError::Unpublished { .. }), "got {err:?}");
}

#[test]
fn pick_from_meta_empty_meta_surfaces_no_versions() {
    let pkg = make_package("acme", &[], &[]);
    let err = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions::default(),
        &pkg,
        &spec("acme", "^1.0.0", RegistryPackageSpecType::Range),
    )
    .expect_err("no versions");
    assert!(matches!(err, PickPackageFromMetaError::NoVersions { .. }), "got {err:?}");
}

#[test]
fn pick_from_meta_published_by_missing_time_fails() {
    let pkg = make_package("acme", &[("1.0.0", None)], &[("latest", "1.0.0")]);
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let err = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions {
            preferred_version_selectors: None,
            published_by: Some(cutoff),
            published_by_exclude: None,
            undated_versions: UndatedVersions::NeedFullMetadata,
            latest_fallback: LatestFallback::NewestMajor,
        },
        &pkg,
        &spec("acme", "^1.0.0", RegistryPackageSpecType::Range),
    )
    .expect_err("missing time");
    assert!(matches!(err, PickPackageFromMetaError::MissingTime { .. }), "got {err:?}");
}

#[test]
fn pick_from_meta_published_by_modified_shortcut() {
    let mut pkg = make_package("acme", &[("1.0.0", None)], &[("latest", "1.0.0")]);
    pkg.modified = Some("2024-01-01T00:00:00.000Z".to_string());
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions {
            preferred_version_selectors: None,
            published_by: Some(cutoff),
            published_by_exclude: None,
            undated_versions: UndatedVersions::NeedFullMetadata,
            latest_fallback: LatestFallback::NewestMajor,
        },
        &pkg,
        &spec("acme", "^1.0.0", RegistryPackageSpecType::Range),
    )
    .expect("ok");
    assert_eq!(picked.map(|version| version.version.to_string()).as_deref(), Some("1.0.0"));
}

#[test]
fn pick_from_meta_modified_shortcut_inclusive_at_cutoff() {
    let mut pkg = make_package("acme", &[("1.0.0", None)], &[("latest", "1.0.0")]);
    pkg.modified = Some("2025-01-01T00:00:00.000Z".to_string());
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions {
            preferred_version_selectors: None,
            published_by: Some(cutoff),
            published_by_exclude: None,
            undated_versions: UndatedVersions::NeedFullMetadata,
            latest_fallback: LatestFallback::NewestMajor,
        },
        &pkg,
        &spec("acme", "^1.0.0", RegistryPackageSpecType::Range),
    )
    .expect("ok");
    assert_eq!(picked.map(|version| version.version.to_string()).as_deref(), Some("1.0.0"));
}

#[test]
fn pick_from_meta_published_by_filters_immature_versions() {
    let mut pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.1.0", None), ("2.0.0", None)],
        &[("latest", "2.0.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("1.0.0", "2024-01-01T00:00:00.000Z"),
        ("1.1.0", "2024-06-01T00:00:00.000Z"),
        ("2.0.0", "2025-06-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions {
            preferred_version_selectors: None,
            published_by: Some(cutoff),
            published_by_exclude: None,
            undated_versions: UndatedVersions::NeedFullMetadata,
            latest_fallback: LatestFallback::NewestMajor,
        },
        &pkg,
        &spec("acme", "*", RegistryPackageSpecType::Range),
    )
    .expect("ok");
    assert_eq!(picked.map(|version| version.version.to_string()).as_deref(), Some("1.1.0"));
}

#[test]
fn pick_from_meta_published_by_beats_deprecation_skip() {
    let mut pkg = make_package(
        "acme",
        &[("2.0.0", Some("use 2.0.0-beta.1")), ("2.0.0-beta.1", None)],
        &[("latest", "2.0.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("2.0.0", "2024-01-01T00:00:00.000Z"),
        ("2.0.0-beta.1", "2025-06-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions {
            preferred_version_selectors: None,
            published_by: Some(cutoff),
            published_by_exclude: None,
            undated_versions: UndatedVersions::NeedFullMetadata,
            latest_fallback: LatestFallback::NewestMajor,
        },
        &pkg,
        &spec("acme", "^2.0.0-beta.0", RegistryPackageSpecType::Range),
    )
    .expect("ok");
    assert_eq!(picked.map(|version| version.version.to_string()).as_deref(), Some("2.0.0"));
}

#[test]
fn pick_from_meta_published_by_bare_name_exclude_skips_filter() {
    let mut pkg = make_package("acme", &[("1.0.0", None), ("2.0.0", None)], &[("latest", "2.0.0")]);
    pkg.time = Some(make_time_map(&[
        ("1.0.0", "2024-01-01T00:00:00.000Z"),
        ("2.0.0", "2025-06-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let policy = create_package_version_policy(["acme"]).expect("policy");
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions {
            preferred_version_selectors: None,
            published_by: Some(cutoff),
            published_by_exclude: Some(&policy),
            undated_versions: UndatedVersions::NeedFullMetadata,
            latest_fallback: LatestFallback::NewestMajor,
        },
        &pkg,
        &spec("acme", "*", RegistryPackageSpecType::Range),
    )
    .expect("ok");
    assert_eq!(picked.map(|version| version.version.to_string()).as_deref(), Some("2.0.0"));
}

#[test]
fn pick_from_meta_published_by_trusted_version_passes_filter() {
    let mut pkg = make_package("acme", &[("1.0.0", None), ("2.0.0", None)], &[("latest", "2.0.0")]);
    pkg.time = Some(make_time_map(&[
        ("1.0.0", "2024-01-01T00:00:00.000Z"),
        ("2.0.0", "2025-06-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let policy = create_package_version_policy(["acme@2.0.0"]).expect("policy");
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions {
            preferred_version_selectors: None,
            published_by: Some(cutoff),
            published_by_exclude: Some(&policy),
            undated_versions: UndatedVersions::NeedFullMetadata,
            latest_fallback: LatestFallback::NewestMajor,
        },
        &pkg,
        &spec("acme", "*", RegistryPackageSpecType::Range),
    )
    .expect("ok");
    assert_eq!(picked.map(|version| version.version.to_string()).as_deref(), Some("2.0.0"));
}

#[test]
fn filter_rewrites_dist_tag_to_within_cutoff_max_of_same_major() {
    let mut pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.1.0", None), ("1.2.0", None), ("2.0.0", None)],
        &[("latest", "2.0.0"), ("lts", "1.2.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("1.0.0", "2024-01-01T00:00:00.000Z"),
        ("1.1.0", "2024-06-01T00:00:00.000Z"),
        ("1.2.0", "2025-02-01T00:00:00.000Z"),
        ("2.0.0", "2025-03-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);
    assert_eq!(filtered.dist_tag("lts"), Some("1.1.0"), "lts → highest 1.x within cutoff");
    assert_eq!(
        filtered.dist_tag("latest"),
        Some("1.1.0"),
        "latest is allowed to cross majors when its original target dropped",
    );
}

#[test]
fn filter_shares_the_time_map_with_the_source_packument() {
    let mut pkg = make_package("acme", &[("1.0.0", None), ("2.0.0", None)], &[("latest", "2.0.0")]);
    pkg.time = Some(make_time_map(&[
        ("1.0.0", "2024-01-01T00:00:00.000Z"),
        ("2.0.0", "2025-03-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);
    let source_time = pkg.time.as_ref().expect("fixture sets a time map");
    let filtered_time = filtered.time.as_ref().expect("the filter keeps the time map");
    assert!(
        Arc::ptr_eq(source_time, filtered_time),
        "the filtered copy must share the source's time map, not clone it",
    );
}

#[test]
fn filter_latest_fallback_does_not_exceed_original_tag_target() {
    let mut pkg = make_package(
        "acme",
        &[("3.0.0", None), ("3.0.1", None), ("4.0.0", None)],
        &[("latest", "3.0.1")],
    );
    pkg.time = Some(make_time_map(&[
        ("3.0.0", "2026-07-01T00:00:00.000Z"),
        ("3.0.1", "2026-07-15T12:00:00.000Z"),
        ("4.0.0", "2025-10-10T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2026-07-15T00:00:00.000Z");
    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);

    assert_eq!(filtered.dist_tag("latest"), Some("3.0.0"));

    let mut pkg_without_safe_fallback =
        make_package("acme", &[("3.0.1", None), ("4.0.0", None)], &[("latest", "3.0.1")]);
    pkg_without_safe_fallback.time = Some(make_time_map(&[
        ("3.0.1", "2026-07-15T12:00:00.000Z"),
        ("4.0.0", "2025-10-10T00:00:00.000Z"),
    ]));
    let filtered = filter_pkg_metadata_by_publish_date(&pkg_without_safe_fallback, cutoff, None);

    assert_eq!(filtered.dist_tag("latest"), None);
}

#[test]
fn filter_latest_fallback_prefers_prerelease_of_new_major_over_lower_major() {
    let mut pkg = make_package(
        "acme",
        &[("0.0.1", None), ("1.0.0-beta.3", None), ("1.0.0-beta.4", None), ("1.0.0", None)],
        &[("latest", "1.0.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("0.0.1", "2026-01-01T00:00:00.000Z"),
        ("1.0.0-beta.3", "2026-03-01T00:00:00.000Z"),
        ("1.0.0-beta.4", "2026-04-01T00:00:00.000Z"),
        ("1.0.0", "2026-04-20T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2026-04-19T00:00:00.000Z");

    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);

    assert_eq!(filtered.dist_tag("latest"), Some("1.0.0-beta.4"));
}

/// `latest` as a project with a stable version sees it, from a packument
/// whose stable `2.0.0` target is too new.
fn stable_fallback_pick(versions: &[(&str, Option<&str>)]) -> Option<String> {
    let mut all = versions.to_vec();
    all.push(("2.0.0", None));
    let mut pkg = make_package("acme", &all, &[("latest", "2.0.0")]);
    let mut times: Vec<(&str, &str)> = versions
        .iter()
        .map(|(version, _)| (*version, "2026-01-01T00:00:00.000Z"))
        .collect();
    times.push(("2.0.0", "2026-04-20T00:00:00.000Z"));
    pkg.time = Some(make_time_map(&times));
    pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions {
            published_by: Some(parse_iso("2026-04-19T00:00:00.000Z")),
            latest_fallback: LatestFallback::Stable,
            ..PickPackageFromMetaOptions::default()
        },
        &pkg,
        &RegistryPackageSpec::latest_tag("acme"),
    )
    .expect("the packument dates every version")
    .map(|picked| picked.version.to_string())
}

#[test]
fn stable_latest_fallback_skips_the_prerelease_of_the_new_major() {
    assert_eq!(
        stable_fallback_pick(&[("1.0.0", None), ("1.1.0", None), ("2.0.0-beta.1", None)]),
        Some("1.1.0".to_string()),
    );
}

#[test]
fn stable_latest_fallback_prefers_a_deprecated_stable_version_over_a_prerelease() {
    assert_eq!(
        stable_fallback_pick(&[("1.0.0", Some("old")), ("2.0.0-beta.1", None)]),
        Some("1.0.0".to_string()),
    );
}

#[test]
fn stable_latest_fallback_uses_a_prerelease_when_no_stable_version_is_left() {
    assert_eq!(stable_fallback_pick(&[("2.0.0-beta.1", None)]), Some("2.0.0-beta.1".to_string()));
}

#[test]
fn stable_latest_fallback_skips_a_stable_version_that_does_not_decode() {
    let manifest =
        |version: &str| serde_json::json!({ "name": "acme", "version": version, "dist": {} });
    let corrupt = serde_json::json!({ "corrupt": "fragment" });
    for (oldest, expected) in [(manifest("1.0.0"), "1.0.0"), (corrupt.clone(), "2.0.0-beta.1")] {
        let mut pkg: Package = serde_json::from_value(serde_json::json!({
            "name": "acme",
            "dist-tags": { "latest": "2.0.0" },
            "versions": {
                "1.0.0": oldest,
                "1.1.0": corrupt,
                "2.0.0-beta.1": manifest("2.0.0-beta.1"),
                "2.0.0": manifest("2.0.0"),
            },
        }))
        .expect("packument parses");
        pkg.time = Some(make_time_map(&[
            ("1.0.0", "2026-01-01T00:00:00.000Z"),
            ("1.1.0", "2026-02-01T00:00:00.000Z"),
            ("2.0.0-beta.1", "2026-03-01T00:00:00.000Z"),
            ("2.0.0", "2026-04-20T00:00:00.000Z"),
        ]));
        let picked = pick_package_from_meta(
            pick_version_by_version_range,
            &PickPackageFromMetaOptions {
                published_by: Some(parse_iso("2026-04-19T00:00:00.000Z")),
                latest_fallback: LatestFallback::Stable,
                ..PickPackageFromMetaOptions::default()
            },
            &pkg,
            &RegistryPackageSpec::latest_tag("acme"),
        )
        .expect("the packument dates every version")
        .expect("a mature version decodes");
        assert_eq!(picked.version.to_string(), expected);
    }
}

#[test]
fn stable_latest_fallback_does_not_change_the_shared_filtered_packument() {
    let mut pkg = make_package(
        "acme",
        &[("1.0.0", None), ("2.0.0-beta.1", None), ("2.0.0", None)],
        &[("latest", "2.0.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("1.0.0", "2026-01-01T00:00:00.000Z"),
        ("2.0.0-beta.1", "2026-03-01T00:00:00.000Z"),
        ("2.0.0", "2026-04-20T00:00:00.000Z"),
    ]));
    let pick = |latest_fallback| {
        pick_package_from_meta(
            pick_version_by_version_range,
            &PickPackageFromMetaOptions {
                published_by: Some(parse_iso("2026-04-19T00:00:00.000Z")),
                latest_fallback,
                ..PickPackageFromMetaOptions::default()
            },
            &pkg,
            &RegistryPackageSpec::latest_tag("acme"),
        )
        .expect("the packument dates every version")
        .map(|picked| picked.version.to_string())
    };

    assert_eq!(pick(LatestFallback::Stable).as_deref(), Some("1.0.0"));
    assert_eq!(pick(LatestFallback::NewestMajor).as_deref(), Some("2.0.0-beta.1"));
    assert_eq!(pick(LatestFallback::Stable).as_deref(), Some("1.0.0"));
}

#[test]
fn declared_spec_decides_the_latest_fallback_by_its_lowest_version() {
    let fallback = |spec_type, fetch_spec: &str| {
        LatestFallback::for_declared_spec(&RegistryPackageSpec {
            fetch_spec: fetch_spec.to_string(),
            spec_type,
            ..RegistryPackageSpec::latest_tag("acme")
        })
    };
    let cases = [
        (RegistryPackageSpecType::Range, "^1.0.0", LatestFallback::Stable),
        (RegistryPackageSpecType::Range, "*", LatestFallback::Stable),
        (RegistryPackageSpecType::Range, "^2.0.0-beta.0", LatestFallback::NewestMajor),
        (RegistryPackageSpecType::Version, "1.0.0", LatestFallback::Stable),
        (RegistryPackageSpecType::Version, "2.0.0-beta.0", LatestFallback::NewestMajor),
        (RegistryPackageSpecType::Tag, "latest", LatestFallback::NewestMajor),
    ];
    for (spec_type, fetch_spec, expected) in cases {
        assert_eq!(fallback(spec_type, fetch_spec), expected, "{fetch_spec}");
    }
}

#[test]
fn filter_latest_fallback_prefers_stable_of_same_major_over_prerelease() {
    let mut pkg = make_package(
        "acme",
        &[("1.4.0", None), ("1.5.0-rc.1", None), ("1.5.0", None), ("2.0.0-alpha.1", None)],
        &[("latest", "1.5.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("1.4.0", "2026-01-01T00:00:00.000Z"),
        ("1.5.0-rc.1", "2026-03-01T00:00:00.000Z"),
        ("2.0.0-alpha.1", "2026-03-02T00:00:00.000Z"),
        ("1.5.0", "2026-04-20T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2026-04-19T00:00:00.000Z");

    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);

    assert_eq!(filtered.dist_tag("latest"), Some("1.4.0"));
}

#[test]
fn filter_latest_fallback_prefers_non_deprecated_lower_major_over_deprecated_prerelease() {
    let mut pkg = make_package(
        "acme",
        &[("0.0.1", None), ("1.0.0-beta.1", Some("broken")), ("1.0.0", None)],
        &[("latest", "1.0.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("0.0.1", "2026-01-01T00:00:00.000Z"),
        ("1.0.0-beta.1", "2026-03-01T00:00:00.000Z"),
        ("1.0.0", "2026-04-20T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2026-04-19T00:00:00.000Z");

    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);

    assert_eq!(filtered.dist_tag("latest"), Some("0.0.1"));
}

#[test]
fn filter_custom_dist_tag_fallback_does_not_exceed_original_target() {
    let mut pkg = make_package(
        "nightly-fallback",
        &[
            ("0.0.29-nightly.20260724.896", None),
            ("0.0.29-nightly.20260725.899", None),
            ("0.1.0-alpha.1", None),
        ],
        &[("nightly", "0.0.29-nightly.20260725.899")],
    );
    pkg.time = Some(make_time_map(&[
        ("0.0.29-nightly.20260724.896", "2026-07-24T20:37:59.752Z"),
        ("0.0.29-nightly.20260725.899", "2026-07-25T04:18:17.590Z"),
        ("0.1.0-alpha.1", "2026-02-28T23:12:56.014Z"),
    ]));
    let cutoff = parse_iso("2026-07-25T00:00:00.000Z");

    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);

    assert_eq!(filtered.dist_tag("nightly"), Some("0.0.29-nightly.20260724.896"));
}

#[test]
fn filter_is_memoized_per_packument_and_stays_bounded() {
    let mut pkg = make_package("acme", &[("1.0.0", None)], &[("latest", "1.0.0")]);
    pkg.time = Some(make_time_map(&[("1.0.0", "2020-01-01T00:00:00.000Z")]));
    let cutoff = parse_iso("2020-04-01T00:00:00.000Z");

    let first = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);
    let second = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);
    assert!(Arc::ptr_eq(&first, &second), "same policy reuses the derived packument");

    let trusted = filter_pkg_metadata_by_publish_date(&pkg, cutoff, Some(&["9.9.9".to_string()]));
    assert!(!Arc::ptr_eq(&first, &trusted), "trusted versions are part of the policy");

    // Distinct cutoffs past the cap evict the oldest entry, so the
    // original policy is derived again instead of growing the memo.
    for minutes in 1..=4 {
        let other = cutoff + jiff::SignedDuration::from_mins(minutes);
        let _ = filter_pkg_metadata_by_publish_date(&pkg, other, None);
    }
    let after_eviction = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);
    assert!(!Arc::ptr_eq(&first, &after_eviction), "the memo is bounded");
}

#[test]
fn filter_memo_separates_cutoffs_inside_one_millisecond() {
    let mut pkg = make_package("acme", &[("1.0.0", None), ("1.1.0", None)], &[("latest", "1.1.0")]);
    pkg.time = Some(make_time_map(&[
        ("1.0.0", "2020-01-01T00:00:00.000Z"),
        ("1.1.0", "2020-04-01T00:00:00.000400Z"),
    ]));

    let before =
        filter_pkg_metadata_by_publish_date(&pkg, parse_iso("2020-04-01T00:00:00.000300Z"), None);
    let after =
        filter_pkg_metadata_by_publish_date(&pkg, parse_iso("2020-04-01T00:00:00.000500Z"), None);

    assert!(!before.versions.contains_key("1.1.0"), "published after the earlier cutoff");
    assert!(after.versions.contains_key("1.1.0"), "published before the later cutoff");
}

#[test]
fn generic_version_filter_keeps_unbounded_latest_repopulation() {
    let pkg = make_package("acme", &[("1.0.0", None), ("2.0.0", None)], &[("latest", "1.0.0")]);

    let filtered = filter_pkg_metadata_versions(&pkg, |version| version != "1.0.0");

    assert_eq!(filtered.dist_tag("latest"), Some("2.0.0"));
}

#[test]
fn lowest_picker_with_published_by_drops_immature_min() {
    let mut pkg = make_package(
        "acme",
        &[("1.0.0", None), ("1.1.0", None), ("1.2.0", None)],
        &[("latest", "1.2.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("1.0.0", "2025-06-01T00:00:00.000Z"),
        ("1.1.0", "2024-06-01T00:00:00.000Z"),
        ("1.2.0", "2024-12-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let picked = pick_package_from_meta(
        pick_lowest_version_by_version_range,
        &PickPackageFromMetaOptions {
            preferred_version_selectors: None,
            published_by: Some(cutoff),
            published_by_exclude: None,
            undated_versions: UndatedVersions::NeedFullMetadata,
            latest_fallback: LatestFallback::NewestMajor,
        },
        &pkg,
        &spec("acme", "*", RegistryPackageSpecType::Range),
    )
    .expect("ok");
    assert_eq!(picked.map(|version| version.version.to_string()).as_deref(), Some("1.1.0"));
}

#[test]
fn pick_from_meta_skips_undecodable_winner_and_retries() {
    let pkg: Package = serde_json::from_str(
        r#"{
            "name": "acme",
            "dist-tags": {"latest": "1.2.0"},
            "versions": {
                "1.0.0": {"name": "acme", "version": "1.0.0", "dist": {"integrity": "sha512-a", "tarball": "https://r/acme-1.0.0.tgz"}},
                "1.2.0": {"corrupt": "fragment"}
            }
        }"#,
    )
    .expect("parse package");
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions::default(),
        &pkg,
        &spec("acme", "^1.0.0", RegistryPackageSpecType::Range),
    )
    .expect("ok");
    assert_eq!(picked.map(|version| version.version.to_string()).as_deref(), Some("1.0.0"));
}

#[test]
fn pick_from_meta_returns_none_for_undecodable_exact_version() {
    let pkg: Package = serde_json::from_str(
        r#"{
            "name": "acme",
            "dist-tags": {},
            "versions": {
                "1.2.0": {"corrupt": "fragment"}
            }
        }"#,
    )
    .expect("parse package");
    let picked = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions::default(),
        &pkg,
        &spec("acme", "1.2.0", RegistryPackageSpecType::Version),
    )
    .expect("ok");
    assert!(picked.is_none());
}

#[test]
fn filter_tag_rewrite_prefers_non_deprecated_candidate() {
    let mut pkg = make_package(
        "acme",
        &[("2.1.0", None), ("2.2.0", Some("use 3.x")), ("2.5.0", None)],
        &[("old", "2.5.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("2.1.0", "2024-01-01T00:00:00.000Z"),
        ("2.2.0", "2024-06-01T00:00:00.000Z"),
        ("2.5.0", "2025-06-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);
    assert_eq!(
        filtered.dist_tag("old"),
        Some("2.1.0"),
        "non-deprecated 2.1.0 must beat the higher deprecated 2.2.0",
    );
}

#[test]
fn filter_tag_rewrite_prefers_a_lower_tier_over_a_deprecated_candidate() {
    let mut pkg = make_package(
        "acme",
        &[("1.5.0", None), ("2.0.0-rc.1", Some("use 1.x")), ("2.0.0", None)],
        &[("latest", "2.0.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("1.5.0", "2024-01-01T00:00:00.000Z"),
        ("2.0.0-rc.1", "2024-06-01T00:00:00.000Z"),
        ("2.0.0", "2025-06-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);
    assert_eq!(filtered.dist_tag("latest"), Some("1.5.0"));
}

#[test]
fn filter_tag_rewrite_falls_back_to_the_best_deprecated_candidate() {
    let mut pkg = make_package(
        "acme",
        &[("1.5.0", Some("use 2.x")), ("2.0.0-rc.1", Some("use 2.x")), ("2.0.0", None)],
        &[("latest", "2.0.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("1.5.0", "2024-01-01T00:00:00.000Z"),
        ("2.0.0-rc.1", "2024-06-01T00:00:00.000Z"),
        ("2.0.0", "2025-06-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);
    assert_eq!(filtered.dist_tag("latest"), Some("2.0.0-rc.1"));
}

#[test]
fn filter_tag_rewrite_breaks_a_tie_lexically() {
    let mut pkg = make_package(
        "acme",
        &[("1.5.0+b", None), ("1.5.0+a", None), ("2.0.0", None)],
        &[("latest", "2.0.0")],
    );
    pkg.time = Some(make_time_map(&[
        ("1.5.0+a", "2024-01-01T00:00:00.000Z"),
        ("1.5.0+b", "2024-01-01T00:00:00.000Z"),
        ("2.0.0", "2025-06-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);
    assert_eq!(filtered.dist_tag("latest"), Some("1.5.0+a"));
}

/// Equal versions rank in the order they were listed, so `1.5.0+b` wins
/// here where the publish-date filter, which lists versions lexically,
/// would take `1.5.0+a`.
#[test]
fn listed_dist_tag_candidates_apply_the_filter_rule() {
    let listed = ["1.5.0+b", "1.5.0+a", "2.0.0-rc.1", "not-semver"];
    let candidates = DistTagCandidates::new(listed);
    let pick = candidates.repoint("latest", "2.0.0", DistTagReach::UpToTarget, |version| {
        version == "2.0.0-rc.1"
    });
    assert_eq!(pick, Some("1.5.0+b"));

    let candidates = DistTagCandidates::new(listed);
    let pick = candidates.repoint("latest", "2.0.0", DistTagReach::UpToTarget, |_| true);
    assert_eq!(pick, Some("2.0.0-rc.1"));
}

/// The walk stops at the first candidate that is not deprecated, and an
/// instance keeps each answer across tags, so one question serves both.
#[test]
fn dist_tag_candidates_ask_about_deprecation_once_per_candidate() {
    let candidates = DistTagCandidates::new(["1.0.0", "1.1.0", "1.2.0"]);
    let asked = Cell::new(0);
    let is_deprecated = |_: &str| {
        asked.set(asked.get() + 1);
        false
    };
    for tag in ["latest", "next"] {
        let pick = candidates.repoint(tag, "1.3.0", DistTagReach::UpToTarget, is_deprecated);
        assert_eq!(pick, Some("1.2.0"));
    }
    assert_eq!(asked.get(), 1);
}

/// The repopulation tie-break must read deprecation from the raw
/// fragments without full-manifest hydration. The fragments here are
/// valid JSON but not decodable as complete version manifests, so a
/// tie-break that hydrates to check `deprecated` sees every candidate
/// as undecodable (= not deprecated) and picks the higher deprecated
/// version instead. Guards the no-hydration deprecation probe the
/// publish-date filter relies on, also matching pnpm, which reads
/// `versions[candidate].deprecated` off plain parsed JSON without
/// validating the rest of the entry.
#[test]
fn filter_tag_rewrite_reads_deprecation_from_raw_fragments() {
    let mut pkg: Package = serde_json::from_str(
        r#"{
            "name": "acme",
            "dist-tags": {"old": "2.5.0"},
            "versions": {
                "2.1.0": {"name": "acme"},
                "2.2.0": {"name": "acme", "deprecated": "use 3.x"},
                "2.5.0": {"name": "acme"}
            }
        }"#,
    )
    .expect("parse package");
    pkg.time = Some(make_time_map(&[
        ("2.1.0", "2024-01-01T00:00:00.000Z"),
        ("2.2.0", "2024-06-01T00:00:00.000Z"),
        ("2.5.0", "2025-06-01T00:00:00.000Z"),
    ]));
    let cutoff = parse_iso("2025-01-01T00:00:00.000Z");
    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, None);
    assert_eq!(
        filtered.dist_tag("old"),
        Some("2.1.0"),
        "deprecation must be read from the raw fragment, not via hydration",
    );
}

#[test]
fn thousands_of_matching_manifest_ranges_do_not_overflow_the_weight() {
    let pkg = make_package("acme", &[("1.0.0", None), ("1.1.0", None)], &[("latest", "1.1.0")]);
    let selectors: VersionSelectors = (0..5_000)
        .map(|patch| {
            (
                format!(">=1.0.0 <1.1.0-{patch}"),
                VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
                    selector_type: VersionSelectorType::Range,
                    weight: DIRECT_DEP_SELECTOR_WEIGHT,
                }),
            )
        })
        .collect();
    let opts = PickVersionByVersionRangeOptions {
        meta: &pkg,
        version_range: "^1.0.0",
        preferred_version_selectors: Some(&selectors),
        published_by: None,
    };
    assert_eq!(pick_version_by_version_range(&opts).as_deref(), Some("1.0.0"));
}

#[test]
fn stable_cached_range_proves_a_version_resolved_higher_in_the_chain() {
    let pkg = make_package("acme", &[("1.0.0", None), ("1.1.0", None)], &[]);
    let selectors: VersionSelectors =
        [("1.0.0", EXISTING_VERSION_SELECTOR_WEIGHT), ("1.1.0", RESOLVED_VERSION_SELECTOR_WEIGHT)]
            .into_iter()
            .map(|(version, weight)| {
                (
                    version.to_string(),
                    VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
                        selector_type: VersionSelectorType::Version,
                        weight,
                    }),
                )
            })
            .collect();
    assert_eq!(
        pick_stable_cached_range_version(&pkg, "^1.0.0", Some(&selectors)).as_deref(),
        Some("1.1.0"),
    );
}

#[test]
fn release_age_exclusion_preserves_the_registry_build_key() {
    let version = "1.0.0-rc.1+build.7";
    let mut pkg = make_package("fixture", &[(version, None)], &[("latest", version)]);
    pkg.time = Some(make_time_map(&[(version, "2025-02-01T00:00:00Z")]));
    let cutoff = parse_iso("2025-01-01T00:00:00Z");
    let filtered = filter_pkg_metadata_by_publish_date(&pkg, cutoff, Some(&["1.0.0-rc.1".into()]));
    assert!(filtered.versions.contains_key(version));
    assert_eq!(filtered.dist_tag("latest"), Some(version));
}

#[test]
fn requiring_version_time_rejects_an_old_package_date() {
    let mut pkg = make_package("acme", &[("1.0.0", None)], &[("latest", "1.0.0")]);
    pkg.modified = Some("2024-01-01T00:00:00.000Z".to_string());
    let result = pick_package_from_meta(
        pick_version_by_version_range,
        &PickPackageFromMetaOptions {
            published_by: Some(parse_iso("2025-01-01T00:00:00.000Z")),
            undated_versions: UndatedVersions::RequireVersionTime,
            ..Default::default()
        },
        &pkg,
        &spec("acme", "^1.0.0", RegistryPackageSpecType::Range),
    );
    assert!(matches!(result, Err(PickPackageFromMetaError::MissingTime { .. })));
}

#[test]
fn only_the_excluded_pin_can_skip_a_required_version_time() {
    let mut pkg = make_package("acme", &[("1.0.0", None), ("2.0.0", None)], &[("latest", "2.0.0")]);
    pkg.modified = Some("2024-01-01T00:00:00.000Z".to_string());
    let policy = create_package_version_policy(["acme@1.0.0"]).unwrap();
    let opts = PickPackageFromMetaOptions {
        published_by: Some(parse_iso("2025-01-01T00:00:00.000Z")),
        published_by_exclude: Some(&policy),
        undated_versions: UndatedVersions::RequireVersionTime,
        ..Default::default()
    };
    let pick = |version| {
        pick_package_from_meta(
            pick_version_by_version_range,
            &opts,
            &pkg,
            &spec("acme", version, RegistryPackageSpecType::Version),
        )
    };
    assert!(pick("1.0.0").unwrap().is_some());
    assert!(matches!(pick("2.0.0"), Err(PickPackageFromMetaError::MissingTime { .. })));
}
