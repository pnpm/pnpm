use crate::{
    get_patch_info::get_patch_info,
    group::{
        GroupPatchedDependenciesError,
        PatchInput,
        group_patched_dependencies,
    },
    types::{
        ExtendedPatchInfo,
        PatchGroup,
        PatchGroupRangeItem,
    },
};
use pretty_assertions::assert_eq;

const ZERO_HASH: &str = "00000000000000000000000000000000";

fn input(hash: &str) -> PatchInput {
    PatchInput { hash: hash.to_string(), patch_file_path: None }
}

fn info(key: &str, hash: &str) -> ExtendedPatchInfo {
    ExtendedPatchInfo { hash: hash.to_string(), patch_file_path: None, key: key.to_string() }
}

/// Groups `patchedDependencies` according to names, match types, and
/// versions.
#[test]
fn groups_by_name_match_type_and_version() {
    let entries: Vec<(String, PatchInput)> = vec![
        ("exact-version-only@0.0.0", ZERO_HASH),
        ("exact-version-only@1.2.3", ZERO_HASH),
        ("exact-version-only@2.1.0", ZERO_HASH),
        ("version-range-only@~1.2.0", ZERO_HASH),
        ("version-range-only@4", ZERO_HASH),
        ("star-version-range@*", ZERO_HASH),
        ("without-versions", ZERO_HASH),
        ("mixed-style@0.1.2", ZERO_HASH),
        ("mixed-style@1.x.x", ZERO_HASH),
        ("mixed-style", ZERO_HASH),
    ]
    .into_iter()
    .map(|(k, h)| (k.to_string(), input(h)))
    .collect();

    let result = group_patched_dependencies(entries).expect("valid input");

    let exact_version_only =
        result.get("exact-version-only").expect("exact-version-only group present");
    assert_eq!(
        exact_version_only.exact.get("0.0.0"),
        Some(&info("exact-version-only@0.0.0", ZERO_HASH)),
    );
    assert_eq!(
        exact_version_only.exact.get("1.2.3"),
        Some(&info("exact-version-only@1.2.3", ZERO_HASH)),
    );
    assert_eq!(
        exact_version_only.exact.get("2.1.0"),
        Some(&info("exact-version-only@2.1.0", ZERO_HASH)),
    );
    assert!(exact_version_only.range.is_empty());
    assert_eq!(exact_version_only.all, None);

    let version_range_only =
        result.get("version-range-only").expect("version-range-only group present");
    assert!(version_range_only.exact.is_empty());
    // Insertion order matches input order (input listed `~1.2.0` then
    // `4`). Our iteration order is deterministic, so the assertion can
    // check the items directly without sorting first.
    assert_eq!(
        version_range_only.range,
        vec![
            PatchGroupRangeItem {
                version: "~1.2.0".to_string(),
                patch: info("version-range-only@~1.2.0", ZERO_HASH),
            },
            PatchGroupRangeItem {
                version: "4".to_string(),
                patch: info("version-range-only@4", ZERO_HASH),
            },
        ],
    );
    assert_eq!(version_range_only.all, None);

    let star = result.get("star-version-range").expect("star-version-range group present");
    assert!(star.exact.is_empty());
    assert!(star.range.is_empty());
    assert_eq!(star.all, Some(info("star-version-range@*", ZERO_HASH)));

    let without_versions = result.get("without-versions").expect("without-versions group present");
    assert!(without_versions.exact.is_empty());
    assert!(without_versions.range.is_empty());
    assert_eq!(without_versions.all, Some(info("without-versions", ZERO_HASH)));

    let mixed = result.get("mixed-style").expect("mixed-style group present");
    assert_eq!(mixed.exact.get("0.1.2"), Some(&info("mixed-style@0.1.2", ZERO_HASH)));
    assert_eq!(
        mixed.range,
        vec![PatchGroupRangeItem {
            version: "1.x.x".to_string(),
            patch: info("mixed-style@1.x.x", ZERO_HASH),
        }],
    );
    assert_eq!(mixed.all, Some(info("mixed-style", ZERO_HASH)));
}

/// Errors on an invalid version range.
#[test]
fn errors_on_invalid_version_range() {
    let entries = vec![("foo@link:packages/foo".to_string(), input(ZERO_HASH))];
    let err = group_patched_dependencies(entries).expect_err("non-semver range must error");
    assert!(
        matches!(
            &err,
            GroupPatchedDependenciesError::NonSemverRange { non_semver_version }
                if non_semver_version == "link:packages/foo",
        ),
        "{err:?}",
    );
}

#[test]
fn exact_key_with_a_leading_v_matches_the_package_version() {
    let entries = vec![("foo@v1.2.3".to_string(), input(ZERO_HASH))];
    let result = group_patched_dependencies(entries).expect("valid");
    let patch = info("foo@v1.2.3", ZERO_HASH);
    assert_eq!(get_patch_info(Some(&result), "foo", "1.2.3").unwrap(), Some(&patch));
}

/// A tarball dependency keeps its manifest's version, which may carry a
/// leading `v`.
#[test]
fn exact_key_matches_an_installed_version_with_a_leading_v() {
    for key in ["foo@1.2.3", "foo@v1.2.3"] {
        let entries = vec![(key.to_string(), input(ZERO_HASH))];
        let result = group_patched_dependencies(entries).expect("valid");
        let patch = info(key, ZERO_HASH);
        assert_eq!(get_patch_info(Some(&result), "foo", "v1.2.3").unwrap(), Some(&patch), "{key}");
    }
}

/// An exact key names one build. A version that differs only in build
/// metadata is a different package as far as an exact key is concerned.
#[test]
fn exact_key_does_not_match_another_build() {
    let entries = vec![("foo@1.2.3+build".to_string(), input(ZERO_HASH))];
    let result = group_patched_dependencies(entries).expect("valid");
    let patch = info("foo@1.2.3+build", ZERO_HASH);
    assert_eq!(get_patch_info(Some(&result), "foo", "1.2.3+build").unwrap(), Some(&patch));
    for installed in ["1.2.3", "1.2.3+other"] {
        assert_eq!(get_patch_info(Some(&result), "foo", installed).unwrap(), None, "{installed}");
    }
}

#[test]
fn errors_on_two_keys_for_the_same_version() {
    let entries = vec![
        ("foo@1.2.3".to_string(), input(ZERO_HASH)),
        ("foo@v1.2.3".to_string(), input(ZERO_HASH)),
    ];
    let err = group_patched_dependencies(entries).expect_err("duplicate version must error");
    assert!(
        matches!(
            &err,
            GroupPatchedDependenciesError::DuplicateVersion { name, version, first_key, second_key }
                if name == "foo" && version == "1.2.3" && first_key == "foo@1.2.3"
                    && second_key == "foo@v1.2.3",
        ),
        "{err:?}",
    );
}

/// `is_valid_semver_range` accepts `||` as any version, so the lookup has to
/// read it the same way.
#[test]
fn range_accepted_by_validation_matches_at_lookup() {
    let entries = vec![("foo@||".to_string(), input(ZERO_HASH))];
    let result = group_patched_dependencies(entries).expect("valid");
    let patch = info("foo@||", ZERO_HASH);
    assert_eq!(get_patch_info(Some(&result), "foo", "1.2.3").unwrap(), Some(&patch));
}

#[test]
fn star_wildcard_lands_in_all() {
    let entries = vec![("foo@*".to_string(), input(ZERO_HASH))];
    let result = group_patched_dependencies(entries).expect("valid");
    let group = result.get("foo").expect("foo group");
    assert_eq!(group.all, Some(info("foo@*", ZERO_HASH)));
    assert!(group.range.is_empty());
}

/// Empty `PatchGroup` value type round-trips through default. Guard
/// against accidentally requiring fields at construction.
#[test]
fn patch_group_default_is_empty() {
    let group = PatchGroup::default();
    assert!(group.exact.is_empty());
    assert!(group.range.is_empty());
    assert_eq!(group.all, None);
}

/// The version segment is checked with npm's strict `semver.validRange`.
#[test]
fn rejects_ranges_npm_strict_parser_rejects() {
    for version in ["x.1.0", "01.02.03", "1.2.3-01"] {
        let entries = vec![(format!("foo@{version}"), input(ZERO_HASH))];
        let err = group_patched_dependencies(entries).expect_err("strict-invalid range must error");
        assert!(
            matches!(
                &err,
                GroupPatchedDependenciesError::NonSemverRange { non_semver_version }
                    if non_semver_version == version,
            ),
            "{err:?}",
        );
    }
}

#[test]
fn accepts_ranges_npm_strict_parser_accepts() {
    for version in ["==*", "1.2+build"] {
        let key = format!("foo@{version}");
        let entries = vec![(key.clone(), input(ZERO_HASH))];
        let result = group_patched_dependencies(entries).expect("valid npm range");
        let group = result.get("foo").expect("foo group");
        assert_eq!(
            group.range,
            [PatchGroupRangeItem { version: version.to_string(), patch: info(&key, ZERO_HASH) }],
        );
    }
}
