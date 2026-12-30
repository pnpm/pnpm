use super::{
    BadPeerIssue,
    IssuesByProjects,
    MissingPeerIssue,
    ParentPkg,
    PeerIssues,
    filter::{
        merge_missing_peers,
        parse_allowed_versions,
    },
    filter_peer_issues,
    linked::LinkRoots,
    ranges::{
        intersect_multiple_ranges,
        normalize_version_str,
    },
    render::format_range,
    snapshot::satisfies,
};
use pnpm_config::PeerDependencyRules;
use std::collections::BTreeMap;

#[test]
fn tarball_peer_versions_use_metadata_through_aliases_and_peer_suffixes() {
    for (reference, key) in [
        ("file:provider.tgz", "provider@file:provider.tgz"),
        ("actual@file:provider.tgz(other@1.0.0)", "actual@file:provider.tgz"),
    ] {
        for version in ["1.0.0", "2.0.0"] {
            let lockfile = serde_json::from_value(serde_json::json!({
                "lockfileVersion": "9.0",
                "importers": { ".": { "dependencies": {
                    "consumer": { "specifier": "1.0.0", "version": "1.0.0" },
                } } },
                "packages": {
                    "consumer@1.0.0": {
                        "resolution": { "integrity": "sha512-consumer" },
                        "peerDependencies": { "provider": "^1.0.0" },
                    },
                    key: { "resolution": { "tarball": "file:provider.tgz" }, "version": version },
                },
                "snapshots": { "consumer@1.0.0": { "dependencies": { "provider": reference } } },
            }))
            .expect("parse lockfile");
            let report = super::peer_issues_for_lockfile(
                super::ImporterPeerCheck {
                    lockfile: &lockfile,
                    lockfile_dir: std::path::Path::new("."),
                    workspace_dir: None,
                    importer_ids: &[".".to_string()],
                    catalogs: None,
                    resolve_peers_from_workspace_root: true,
                    project_manifests: &super::ProjectManifests::new(),
                },
                &PeerDependencyRules::default(),
                None,
            )
            .expect("inspect peers");
            if version == "1.0.0" {
                assert!(
                    report.is_none(),
                    "unexpected peer report: {:?}",
                    report.as_ref().map(super::PeerIssuesReport::issues),
                );
            } else {
                let report = report.expect("incompatible peer must be reported");
                assert_eq!(report.issues()["."].bad["provider"][0].found_version, version);
            }
        }
    }
}

#[test]
fn remote_tarball_peer_versions_of_linked_packages_use_metadata() {
    let tarball = "https://example.com/provider.tgz";
    for version in ["1.0.0", "2.0.0"] {
        let temp = tempfile::tempdir().unwrap();
        let lib_dir = temp.path().join("packages/lib");
        std::fs::create_dir_all(&lib_dir).unwrap();
        std::fs::create_dir_all(temp.path().join("packages/app")).unwrap();
        std::fs::write(
            lib_dir.join("package.json"),
            serde_json::json!({
                "name": "lib",
                "version": "1.0.0",
                "peerDependencies": { "provider": "^1.0.0" },
            })
            .to_string(),
        )
        .unwrap();
        let lockfile = serde_json::from_value(serde_json::json!({
            "lockfileVersion": "9.0",
            "importers": {
                "packages/app": { "dependencies": {
                    "lib": { "specifier": "workspace:*", "version": "link:../lib" },
                    "provider": { "specifier": tarball, "version": tarball },
                } },
                "packages/lib": {},
            },
            "packages": {
                format!("provider@{tarball}"): {
                    "resolution": { "integrity": "sha512-provider", "tarball": tarball },
                    "version": version,
                },
            },
            "snapshots": { format!("provider@{tarball}"): {} },
        }))
        .expect("parse lockfile");
        let report = super::peer_issues_for_lockfile(
            super::ImporterPeerCheck {
                lockfile: &lockfile,
                lockfile_dir: temp.path(),
                workspace_dir: None,
                importer_ids: &["packages/app".to_string()],
                catalogs: None,
                resolve_peers_from_workspace_root: true,
                project_manifests: &super::ProjectManifests::new(),
            },
            &PeerDependencyRules::default(),
            None,
        )
        .expect("inspect peers");
        if version == "1.0.0" {
            assert!(
                report.is_none(),
                "unexpected peer report: {:?}",
                report.as_ref().map(super::PeerIssuesReport::issues),
            );
        } else {
            let report = report.expect("incompatible peer must be reported");
            assert_eq!(report.issues()["packages/app"].bad["provider"][0].found_version, version);
        }
    }
}

fn have_common_version(version_ranges: &[String]) -> bool {
    intersect_multiple_ranges(version_ranges).is_some()
}

#[test]
fn test_satisfies_exact_version() {
    assert!(satisfies("1.2.3", "1.2.3"));
}

#[test]
fn test_satisfies_caret_range() {
    assert!(satisfies("1.5.0", "^1.2.3"));
}

#[test]
fn test_satisfies_tilde_range() {
    assert!(satisfies("1.2.5", "~1.2.3"));
}

#[test]
fn test_satisfies_star() {
    assert!(satisfies("2.0.0", "*"));
}

#[test]
fn test_satisfies_fails() {
    assert!(!satisfies("2.0.0", "^1.0.0"));
}

/// pnpm matches peers with semver's `includePrerelease`, which admits a
/// prerelease anywhere inside the range's bounds but still orders it
/// below the release it precedes. Values checked against
/// `semver.satisfies(v, r, { includePrerelease: true, loose: true })`.
#[test]
fn test_satisfies_prerelease_matches_include_prerelease() {
    let cases = [
        // Inside the bounds: admitted, though no comparator carries a
        // prerelease of its own.
        ("1.5.0-beta", "^1.0.0", true),
        ("18.3.0-canary", "^18.0.0", true),
        ("1.0.0-rc.1", ">=0.9.0", true),
        ("2.0.0-beta.1", "^2.0.0-alpha", true),
        // Below the lower bound: a prerelease precedes its release.
        ("2.0.0-beta.1", "^2.0.0", false),
        ("1.0.0-rc.1", ">=1.0.0", false),
        ("1.0.0-beta", "^1.0.0", false),
        // At an upper bound npm derived rather than the user spelling
        // it out: `^2.0.0` reaches `<3.0.0-0`, so no prerelease of
        // 3.0.0 counts, while an explicit `<3.0.0` admits one.
        ("3.0.0-next.1", "^2.0.0", false),
        ("3.0.0-next.1", "<3.0.0", true),
        ("2.0.0-beta", "~1.9.0", false),
        ("1.9.5-beta", "~1.9.0", true),
        // Outside the range entirely.
        ("19.0.0-rc.1", "^16.8.4 || ^17.0.0 || ^18.0.0", false),
    ];
    for (version, range, expected) in cases {
        assert_eq!(satisfies(version, range), expected, "{version} against {range}");
    }
}

/// A version left partial after `<=` is an X-Range, so the bound rises
/// to the first version the range leaves out: `<=16` reaches every 16.x.
/// Values checked against `semver.satisfies(v, r, { includePrerelease:
/// true, loose: true })`.
#[test]
fn test_satisfies_partial_upper_bound_covers_the_omitted_component() {
    let cases = [
        (">=0.11 <=3", "3.0.1", true),
        ("<=16", "16.0.0", true),
        ("<=16", "16.8.2", true),
        ("<=16", "17.0.0", false),
        ("<=16", "16.1.0-rc.1", true),
        ("<=2.0", "2.0.0", true),
        ("<=2.0", "2.0.5", true),
        ("<=2.0", "2.1.0", false),
        ("<=1.2.x", "1.2.9", true),
        ("<=1.2.x", "1.3.0", false),
        // A fully spelled-out bound stays exact.
        ("<=1.2.3", "1.2.3", true),
        ("<=1.2.3", "1.2.4", false),
    ];
    for (range, version, expected) in cases {
        assert_eq!(satisfies(version, range), expected, "{version} against {range}");
    }
}

#[test]
fn test_satisfies_non_semver() {
    assert!(satisfies("custom-tag", "custom-tag"));
    assert!(!satisfies("0.0.0", "github:some/pkg"));
    assert!(!satisfies("1.0.0", "not-a-range"));
}

#[test]
fn test_normalize_version_str() {
    assert_eq!(normalize_version_str("1.x"), "1.0.0");
    assert_eq!(normalize_version_str("1.2.x"), "1.2.0");
    assert_eq!(normalize_version_str("1"), "1.0.0");
    assert_eq!(normalize_version_str("1.2.3-beta.0"), "1.2.3-beta.0");
}

#[test]
fn test_intersect_multiple_ranges_basic() {
    let version_ranges = vec!["^1.2.3".to_string(), ">=1.0.0".to_string()];
    assert_eq!(intersect_multiple_ranges(&version_ranges).as_deref(), Some(">=1.2.3 <2.0.0"));
}

#[test]
fn test_intersect_multiple_ranges_conflict() {
    let version_ranges = vec!["^17.0.0".to_string(), "^18.0.0".to_string()];
    assert_eq!(intersect_multiple_ranges(&version_ranges), None);
}

#[test]
fn test_intersect_multiple_ranges_exact() {
    let version_ranges = vec!["^16.0.0".to_string(), "16.1.0".to_string()];
    assert_eq!(intersect_multiple_ranges(&version_ranges).as_deref(), Some("16.1.0"));
}

#[test]
fn intersect_reads_an_explicit_equals_as_an_exact_version() {
    for exact in ["=1.2.3", "= 1.2.3"] {
        let version_ranges = vec![exact.to_string(), "^1.0.0".to_string()];
        assert_eq!(intersect_multiple_ranges(&version_ranges).as_deref(), Some("1.2.3"), "{exact}");
    }
}

#[test]
fn intersect_reads_an_operator_followed_by_whitespace_as_one_comparator() {
    let version_ranges = vec![">= 1.2.3".to_string(), "< 2.0.0".to_string()];
    assert_eq!(intersect_multiple_ranges(&version_ranges).as_deref(), Some(">=1.2.3 <2.0.0"));
    for spaced in [">= 1.2.3 < 2.0.0", ">=\u{00a0}1.2.3 <\u{00a0}2.0.0"] {
        let version_ranges = vec![spaced.to_string(), "^ 1.5.0".to_string()];
        assert_eq!(
            intersect_multiple_ranges(&version_ranges).as_deref(),
            Some(">=1.5.0 <2.0.0"),
            "{spaced:?}",
        );
    }
}

#[test]
fn intersect_splits_comparators_on_npm_whitespace() {
    let version_ranges = vec![">=1.0.0\u{feff}<2.0.0".to_string(), "^1.5.0".to_string()];
    assert_eq!(intersect_multiple_ranges(&version_ranges).as_deref(), Some(">=1.5.0 <2.0.0"));
}

#[test]
fn intersect_reads_tilde_greater_than_as_tilde() {
    for tilde in ["~>1.2.3", "~> 1.2.3"] {
        let version_ranges = vec![tilde.to_string(), "^1.0.0".to_string()];
        assert_eq!(
            intersect_multiple_ranges(&version_ranges).as_deref(),
            Some(">=1.2.3 <1.3.0"),
            "{tilde}",
        );
    }
}

/// Every range here is `>=1.0.0` in disguise. Without dropping the
/// covered intervals after each step, the union doubles per range and
/// exhausts memory long before the last one.
#[test]
fn intersecting_overlapping_alternatives_stays_bounded() {
    let version_ranges: Vec<String> = (0..30)
        .map(|minor| format!(">=1.0.0 || ^1.{minor}.0"))
        .collect();
    assert_eq!(intersect_multiple_ranges(&version_ranges).as_deref(), Some(">=1.0.0"));
}

#[test]
fn intersecting_long_nested_unions_stays_bounded() {
    let nested_union = (0..1000)
        .map(|patch| format!(">=1.0.{patch}"))
        .collect::<Vec<_>>()
        .join(" || ");
    let version_ranges = vec![nested_union.clone(), nested_union];
    assert_eq!(intersect_multiple_ranges(&version_ranges).as_deref(), Some(">=1.0.0"));
}

/// Staggered alternatives overlap without covering each other, so only
/// merging them keeps the next step from pairing every one with every
/// alternative of the other range.
#[test]
fn intersecting_staggered_unions_stays_bounded() {
    let staggered_union = |offset: u32| {
        (0..10_000)
            .map(|patch| format!(">=1.0.{patch} <2.0.{}", patch + offset))
            .collect::<Vec<_>>()
            .join(" || ")
    };
    let version_ranges = vec![staggered_union(0), staggered_union(1)];
    assert_eq!(intersect_multiple_ranges(&version_ranges).as_deref(), Some(">=1.0.0 <2.0.9999"));
}

#[test]
fn intersecting_long_disjoint_unions_keeps_the_shared_versions() {
    let exact_versions = |step: usize| {
        (0..10_000)
            .step_by(step)
            .map(|patch| format!("1.0.{patch}"))
            .collect::<Vec<_>>()
            .join(" || ")
    };
    let version_ranges = vec![exact_versions(2), exact_versions(3)];
    let intersection = intersect_multiple_ranges(&version_ranges).expect("shared versions");
    let expected = exact_versions(6);
    assert_eq!(intersection, expected);
}

#[test]
fn test_intersect_sorts_and_merges_alternatives() {
    let version_ranges = vec!["^2.0.0 || ^1.2.0 || >=1.0.0 <1.5.0".to_string(), "*".to_string()];
    assert_eq!(
        intersect_multiple_ranges(&version_ranges).as_deref(),
        Some(">=1.0.0 <2.0.0 || >=2.0.0 <3.0.0"),
    );
}

#[test]
fn test_intersect_drops_covered_alternatives() {
    let version_ranges = vec!["^1.0.0 || ^1.2.0".to_string(), "*".to_string()];
    assert_eq!(intersect_multiple_ranges(&version_ranges).as_deref(), Some(">=1.0.0 <2.0.0"));
}

/// A range that leaves `minor` or `patch` unpinned reaches the next
/// level up, the way npm's own comparators do. Values checked against
/// `new semver.Range(r).range`, which is what pnpm's
/// `semver-range-intersect` agrees with.
#[test]
fn test_intersect_widens_partial_versions_like_npm() {
    let cases = [
        (vec!["~1", "1.5.0"], Some("1.5.0")),
        (vec!["~1.x", "1.5.0"], Some("1.5.0")),
        (vec!["1.x", "1.5.0"], Some("1.5.0")),
        (vec!["1", "1.5.0"], Some("1.5.0")),
        (vec!["^0", "0.5.0"], Some("0.5.0")),
        (vec!["^0.x", "0.5.0"], Some("0.5.0")),
        (vec!["1.2", "1.2.5"], Some("1.2.5")),
        (vec![">1.2", "1.2.5"], None),
        (vec!["<=1", "1.9.0"], Some("1.9.0")),
        // The pinned levels keep their tighter bounds.
        (vec!["~1.2", "1.3.0"], None),
        (vec!["^0.0", "0.1.0"], None),
        (vec!["~1", "2.0.0"], None),
    ];
    for (ranges, expected) in cases {
        let ranges: Vec<String> = ranges
            .into_iter()
            .map(ToString::to_string)
            .collect();
        let actual = intersect_multiple_ranges(&ranges);
        assert_eq!(actual.as_deref(), expected, "ranges: {ranges:?}");
    }
}

/// A `-0` the user wrote out is honored where it decides anything
/// (matching) and dropped where pnpm drops it: `semver-range-intersect`
/// renders `intersect("<2.0.0-0", ">=1.0.0")` as `>=1.0.0 <2.0.0`, so
/// rendering the suffix here would be the divergence, not hiding it.
#[test]
fn test_explicit_prerelease_upper_bound() {
    assert!(!satisfies("2.0.0-rc", "<2.0.0-0"));
    assert!(satisfies("2.0.0-rc", "<2.0.0"));
    assert!(satisfies("1.9.9", "<2.0.0-0"));

    let ranges = ["<2.0.0-0".to_string(), ">=1.0.0".to_string()];
    assert_eq!(intersect_multiple_ranges(&ranges).as_deref(), Some(">=1.0.0 <2.0.0"));
}

#[test]
fn test_have_common_version_empty() {
    assert!(have_common_version(&[]));
}

#[test]
fn test_have_common_version_single() {
    assert!(have_common_version(&["^1.0.0".to_string()]));
}

#[test]
fn test_have_common_version_matching() {
    assert!(have_common_version(&["^1.2.3".to_string(), ">=1.0.0".to_string(),]));
}

#[test]
fn test_have_common_version_non_matching() {
    assert!(!have_common_version(&["^1.0.0".to_string(), "^2.0.0".to_string(),]));
}

#[test]
fn test_merge_missing_peers_empty() {
    let result = merge_missing_peers(&BTreeMap::new());
    assert!(result.conflicts.is_empty());
    assert!(result.intersections.is_empty());
}

#[test]
fn test_merge_missing_peers_single() {
    let mut missing: BTreeMap<String, Vec<MissingPeerIssue>> = BTreeMap::new();
    missing.insert(
        "react".to_string(),
        vec![MissingPeerIssue {
            parents: vec![ParentPkg { name: "foo".to_string(), version: "1.0.0".to_string() }],
            optional: false,
            wanted_range: "^18.0.0".to_string(),
        }],
    );
    let result = merge_missing_peers(&missing);
    assert!(result.conflicts.is_empty());
    assert_eq!(result.intersections.len(), 1);
    assert_eq!(result.intersections["react"], "^18.0.0");
}

#[test]
fn test_merge_missing_peers_same_range() {
    let mut missing: BTreeMap<String, Vec<MissingPeerIssue>> = BTreeMap::new();
    missing.insert(
        "react".to_string(),
        vec![
            MissingPeerIssue {
                parents: vec![ParentPkg { name: "foo".to_string(), version: "1.0.0".to_string() }],
                optional: false,
                wanted_range: "^18.0.0".to_string(),
            },
            MissingPeerIssue {
                parents: vec![ParentPkg { name: "bar".to_string(), version: "2.0.0".to_string() }],
                optional: false,
                wanted_range: "^18.0.0".to_string(),
            },
        ],
    );
    let result = merge_missing_peers(&missing);
    assert!(result.conflicts.is_empty());
    assert_eq!(result.intersections.len(), 1);
}

#[test]
fn merging_many_consumers_of_one_peer_stays_bounded() {
    let issues: Vec<MissingPeerIssue> = (0..40)
        .map(|index| MissingPeerIssue {
            parents: vec![ParentPkg { name: format!("consumer-{index}"), version: "1.0.0".into() }],
            optional: false,
            wanted_range: if index % 2 == 0 { ">=1.0.0 || ^1.0.0" } else { "^1.0.0 || >=1.1.0" }
                .to_string(),
        })
        .collect();
    let missing = BTreeMap::from([("peer".to_string(), issues)]);
    let result = merge_missing_peers(&missing);
    assert!(result.conflicts.is_empty());
    assert_eq!(result.intersections["peer"], ">=1.0.0");
}

#[test]
fn test_merge_missing_peers_conflicting() {
    let mut missing: BTreeMap<String, Vec<MissingPeerIssue>> = BTreeMap::new();
    missing.insert(
        "react".to_string(),
        vec![
            MissingPeerIssue {
                parents: vec![ParentPkg { name: "foo".to_string(), version: "1.0.0".to_string() }],
                optional: false,
                wanted_range: "^17.0.0".to_string(),
            },
            MissingPeerIssue {
                parents: vec![ParentPkg { name: "bar".to_string(), version: "2.0.0".to_string() }],
                optional: false,
                wanted_range: "^18.0.0".to_string(),
            },
        ],
    );
    let result = merge_missing_peers(&missing);
    assert_eq!(result.conflicts.len(), 1);
    assert!(result.conflicts.contains(&"react".to_string()));
    assert!(result.intersections.is_empty());
}

#[test]
fn test_merge_missing_peers_all_optional_skipped() {
    let mut missing: BTreeMap<String, Vec<MissingPeerIssue>> = BTreeMap::new();
    missing.insert(
        "react".to_string(),
        vec![
            MissingPeerIssue {
                parents: vec![ParentPkg { name: "foo".to_string(), version: "1.0.0".to_string() }],
                optional: true,
                wanted_range: "^18.0.0".to_string(),
            },
            MissingPeerIssue {
                parents: vec![ParentPkg { name: "bar".to_string(), version: "2.0.0".to_string() }],
                optional: true,
                wanted_range: "^18.0.0".to_string(),
            },
        ],
    );
    let result = merge_missing_peers(&missing);
    assert!(result.conflicts.is_empty());
    assert!(result.intersections.is_empty());
}

#[test]
fn test_parse_allowed_versions_empty() {
    let (match_all, by_parent) = parse_allowed_versions(&BTreeMap::new());
    assert!(match_all.is_empty());
    assert!(by_parent.is_empty());
}

#[test]
fn test_parse_allowed_versions_global() {
    let mut allowed = BTreeMap::new();
    allowed.insert("react".to_string(), "^18.0.0".to_string());
    let (match_all, by_parent) = parse_allowed_versions(&allowed);
    assert_eq!(match_all.len(), 1);
    assert_eq!(match_all["react"], vec!["^18.0.0"]);
    assert!(by_parent.is_empty());
}

#[test]
fn test_parse_allowed_versions_by_parent() {
    let mut allowed = BTreeMap::new();
    allowed.insert("@foo/bar>react".to_string(), "^18.0.0".to_string());
    let (match_all, by_parent) = parse_allowed_versions(&allowed);
    assert!(match_all.is_empty());
    assert_eq!(by_parent.len(), 1);
    assert_eq!(by_parent["@foo/bar"][0].peer_rules["react"], vec!["^18.0.0"]);
}

#[test]
fn parse_allowed_versions_keeps_parent_range_with_greater_than() {
    let mut allowed = BTreeMap::new();
    allowed.insert("mypkg@>=1.0.0>pos".to_string(), "1".to_string());
    let (match_all, by_parent) = parse_allowed_versions(&allowed);
    assert!(match_all.is_empty());
    let rules = &by_parent["mypkg"];
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].parent_range.as_deref(), Some(">=1.0.0"));
    assert_eq!(rules[0].peer_rules["pos"], vec!["1"]);
}

#[test]
fn test_parse_allowed_versions_mixed() {
    let mut allowed = BTreeMap::new();
    allowed.insert("react".to_string(), "^18.0.0".to_string());
    allowed.insert("@foo/bar>react".to_string(), "^17.0.0".to_string());
    let (match_all, by_parent) = parse_allowed_versions(&allowed);
    assert_eq!(match_all.len(), 1);
    assert_eq!(by_parent.len(), 1);
}

#[test]
fn test_filter_peer_issues_no_rules() {
    let mut issues: IssuesByProjects = BTreeMap::new();
    let mut peer = PeerIssues {
        bad: BTreeMap::new(),
        missing: BTreeMap::new(),
        conflicts: Vec::new(),
        intersections: BTreeMap::new(),
    };
    peer.bad.insert(
        "react".to_string(),
        vec![BadPeerIssue {
            parents: vec![ParentPkg { name: "foo".to_string(), version: "1.0.0".to_string() }],
            optional: false,
            wanted_range: "^18.0.0".to_string(),
            found_version: "17.0.0".to_string(),
            resolved_from: Vec::new(),
        }],
    );
    issues.insert("project".to_string(), peer);
    let filtered = filter_peer_issues(
        issues,
        &PeerDependencyRules { ignore_missing: None, allow_any: None, allowed_versions: None },
    );
    assert_eq!(filtered["project"].bad.len(), 1);
    assert!(!filtered["project"].bad["react"].is_empty());
}

#[test]
fn test_filter_peer_issues_allow_any() {
    let mut issues: IssuesByProjects = BTreeMap::new();
    let mut peer = PeerIssues {
        bad: BTreeMap::new(),
        missing: BTreeMap::new(),
        conflicts: Vec::new(),
        intersections: BTreeMap::new(),
    };
    peer.bad.insert(
        "react".to_string(),
        vec![BadPeerIssue {
            parents: vec![ParentPkg { name: "foo".to_string(), version: "1.0.0".to_string() }],
            optional: false,
            wanted_range: "^18.0.0".to_string(),
            found_version: "17.0.0".to_string(),
            resolved_from: Vec::new(),
        }],
    );
    issues.insert("project".to_string(), peer);
    let filtered = filter_peer_issues(
        issues,
        &PeerDependencyRules {
            ignore_missing: None,
            allow_any: Some(vec!["react".to_string()]),
            allowed_versions: None,
        },
    );
    assert!(filtered["project"].bad.is_empty());
}

#[test]
fn test_filter_peer_issues_allowed_versions() {
    let mut issues: IssuesByProjects = BTreeMap::new();
    let mut peer = PeerIssues {
        bad: BTreeMap::new(),
        missing: BTreeMap::new(),
        conflicts: Vec::new(),
        intersections: BTreeMap::new(),
    };
    peer.bad.insert(
        "react".to_string(),
        vec![BadPeerIssue {
            parents: vec![ParentPkg { name: "foo".to_string(), version: "1.0.0".to_string() }],
            optional: false,
            wanted_range: "^18.0.0".to_string(),
            found_version: "17.0.0".to_string(),
            resolved_from: Vec::new(),
        }],
    );
    issues.insert("project".to_string(), peer);
    let mut allowed = BTreeMap::new();
    allowed.insert("react".to_string(), "^17.0.0".to_string());
    let filtered = filter_peer_issues(
        issues,
        &PeerDependencyRules {
            ignore_missing: None,
            allow_any: None,
            allowed_versions: Some(allowed),
        },
    );
    assert!(filtered["project"].bad.is_empty());
}

#[test]
fn test_filter_peer_issues_allowed_versions_not_matching() {
    let mut issues: IssuesByProjects = BTreeMap::new();
    let mut peer = PeerIssues {
        bad: BTreeMap::new(),
        missing: BTreeMap::new(),
        conflicts: Vec::new(),
        intersections: BTreeMap::new(),
    };
    peer.bad.insert(
        "react".to_string(),
        vec![BadPeerIssue {
            parents: vec![ParentPkg { name: "foo".to_string(), version: "1.0.0".to_string() }],
            optional: false,
            wanted_range: "^18.0.0".to_string(),
            found_version: "16.0.0".to_string(),
            resolved_from: Vec::new(),
        }],
    );
    issues.insert("project".to_string(), peer);
    let mut allowed = BTreeMap::new();
    allowed.insert("react".to_string(), "^17.0.0".to_string());
    let filtered = filter_peer_issues(
        issues,
        &PeerDependencyRules {
            ignore_missing: None,
            allow_any: None,
            allowed_versions: Some(allowed),
        },
    );
    assert_eq!(filtered["project"].bad.len(), 1);
}

#[test]
fn test_filter_peer_issues_ignore_missing() {
    let mut issues: IssuesByProjects = BTreeMap::new();
    let mut peer = PeerIssues {
        bad: BTreeMap::new(),
        missing: BTreeMap::new(),
        conflicts: Vec::new(),
        intersections: BTreeMap::new(),
    };
    peer.missing.insert(
        "react".to_string(),
        vec![MissingPeerIssue {
            parents: vec![ParentPkg { name: "foo".to_string(), version: "1.0.0".to_string() }],
            optional: false,
            wanted_range: "^18.0.0".to_string(),
        }],
    );
    issues.insert("project".to_string(), peer);
    let filtered = filter_peer_issues(
        issues,
        &PeerDependencyRules {
            ignore_missing: Some(vec!["react".to_string()]),
            allow_any: None,
            allowed_versions: None,
        },
    );
    assert!(filtered["project"].missing.is_empty());
}

#[test]
fn test_filter_peer_issues_ignore_missing_pattern() {
    let mut issues: IssuesByProjects = BTreeMap::new();
    let mut peer = PeerIssues {
        bad: BTreeMap::new(),
        missing: BTreeMap::new(),
        conflicts: Vec::new(),
        intersections: BTreeMap::new(),
    };
    peer.missing.insert(
        "@scope/pkg".to_string(),
        vec![MissingPeerIssue {
            parents: vec![ParentPkg { name: "foo".to_string(), version: "1.0.0".to_string() }],
            optional: false,
            wanted_range: "^1.0.0".to_string(),
        }],
    );
    issues.insert("project".to_string(), peer);
    let filtered = filter_peer_issues(
        issues,
        &PeerDependencyRules {
            ignore_missing: Some(vec!["@scope/*".to_string()]),
            allow_any: None,
            allowed_versions: None,
        },
    );
    assert!(filtered["project"].missing.is_empty());
}

#[test]
fn test_filter_peer_issues_allowed_versions_parent_scoped() {
    let mut issues: IssuesByProjects = BTreeMap::new();
    let mut peer = PeerIssues {
        bad: BTreeMap::new(),
        missing: BTreeMap::new(),
        conflicts: Vec::new(),
        intersections: BTreeMap::new(),
    };
    peer.bad.insert(
        "react".to_string(),
        vec![BadPeerIssue {
            parents: vec![ParentPkg { name: "@foo/bar".to_string(), version: "1.2.3".to_string() }],
            optional: false,
            wanted_range: "^18.0.0".to_string(),
            found_version: "17.0.0".to_string(),
            resolved_from: Vec::new(),
        }],
    );
    issues.insert("project".to_string(), peer);

    let mut allowed = BTreeMap::new();
    allowed.insert("@foo/bar@^1.0.0>react".to_string(), "^17.0.0".to_string());

    let filtered = filter_peer_issues(
        issues,
        &PeerDependencyRules {
            ignore_missing: None,
            allow_any: None,
            allowed_versions: Some(allowed),
        },
    );
    assert!(filtered["project"].bad.is_empty());
}

#[test]
fn test_format_range_simple() {
    assert_eq!(format_range("^1.2.3"), "^1.2.3");
}

#[test]
fn test_format_range_with_space() {
    assert_eq!(format_range(">=1.0.0 <2.0.0"), r#"">=1.0.0 <2.0.0""#);
}

#[test]
fn test_format_range_wildcard() {
    assert_eq!(format_range("*"), r#""*""#);
}

#[test]
fn test_path_is_within() {
    let temp_dir = tempfile::tempdir().unwrap();
    let base = temp_dir.path();
    let sub = base.join("foo");
    std::fs::create_dir(&sub).unwrap();

    let roots = LinkRoots::same(base);
    assert!(roots.canonical_target(&sub).is_some());
    assert!(roots.canonical_target(base).is_some());

    let sibling = base.join("sibling");
    std::fs::create_dir(&sibling).unwrap();
    assert!(LinkRoots::same(&sub).canonical_target(&sibling).is_none());
    assert!(LinkRoots::new(&sub, Some(base)).canonical_target(&sibling).is_some());

    let outside = base.join("../bar");
    assert!(roots.canonical_target(&outside).is_none());

    let absolute_outside = std::path::Path::new("/etc");
    assert!(roots.canonical_target(absolute_outside).is_none());
}

#[cfg(unix)]
#[test]
fn linked_packages_share_targets_reached_through_a_symlinked_root() {
    let temp = tempfile::tempdir().unwrap();
    let real_root = temp.path().join("real");
    for dir in ["packages/lib", "packages/app", "packages/web"] {
        std::fs::create_dir_all(real_root.join(dir)).unwrap();
    }
    let linked_root = temp.path().join("linked");
    std::os::unix::fs::symlink(&real_root, &linked_root).unwrap();

    let no_manifests = super::ProjectManifests::new();
    let roots = super::linked::LinkRoots::same(&linked_root);
    let mut linked_packages = super::linked::LinkedPackages::new(&roots, &no_manifests, None, None);
    for importer in ["packages/app", "packages/web"] {
        assert!(
            linked_packages
                .resolve(&linked_root.join(importer), "../lib")
                .is_some(),
        );
    }

    assert_eq!(linked_packages.by_target.len(), 1);
}

#[cfg(unix)]
#[test]
fn linked_packages_resolve_targets_through_symlinks_like_the_filesystem() {
    let temp = tempfile::tempdir().unwrap();
    let real_root = temp.path().join("real");
    for dir in ["packages/lib", "packages/app", "apps/app", "apps/lib"] {
        std::fs::create_dir_all(real_root.join(dir)).unwrap();
    }
    std::os::unix::fs::symlink("../apps/app", real_root.join("packages/alias")).unwrap();
    let linked_root = temp.path().join("linked");
    std::os::unix::fs::symlink(&real_root, &linked_root).unwrap();
    let absolute = real_root.join("packages/lib");

    for lockfile_dir in [linked_root, dunce::canonicalize(&real_root).unwrap()] {
        let no_manifests = super::ProjectManifests::new();
        let roots = super::linked::LinkRoots::same(&lockfile_dir);
        let mut linked_packages =
            super::linked::LinkedPackages::new(&roots, &no_manifests, None, None);
        let mut importer_id = |importer: &str, link_target: &str| {
            linked_packages
                .resolve(&lockfile_dir.join(importer), link_target)
                .map(|linked| linked.importer_id.clone())
        };

        // Importer IDs come from the canonical root, and `..` leaves an
        // importer reached through a symlink from where that importer really
        // is. An absolute target does not depend on the importer's directory.
        assert_eq!(importer_id("packages/app", "../lib").as_deref(), Some("packages/lib"));
        assert_eq!(importer_id("packages/alias", "../lib").as_deref(), Some("apps/lib"));
        assert_eq!(
            importer_id("missing", absolute.to_str().unwrap()).as_deref(),
            Some("packages/lib"),
        );
    }
}

#[test]
fn snapshot_peer_versions_use_named_registry_semver() {
    for (reference, expected) in [
        ("work:5.1.7", "5.1.7"),
        ("work:5.1.7(other@1.0.0)", "5.1.7"),
        ("@work/adapter@work:5.1.7", "5.1.7"),
        ("work:5.2.0-beta.1", "5.2.0-beta.1"),
        ("5.1.7", "5.1.7"),
        ("file:5.1.7", "file:5.1.7"),
        ("https://example.com/5.1.7", "https://example.com/5.1.7"),
    ] {
        let dep_ref = reference.parse().unwrap();
        assert_eq!(
            crate::snapshot::resolved_snapshot_version(
                &dep_ref,
                &"peer".parse().unwrap(),
                &std::collections::HashMap::new(),
                &super::linked::LinkRoots::same(std::path::Path::new(".")),
            ),
            Some(expected.to_string()),
            "{reference}",
        );
    }
}

fn missing_react_issues() -> PeerIssues {
    PeerIssues {
        bad: BTreeMap::new(),
        missing: BTreeMap::from([(
            "react".to_string(),
            vec![MissingPeerIssue {
                parents: vec![ParentPkg {
                    name: "@my-org/package-a".to_string(),
                    version: "3.1.4".to_string(),
                }],
                optional: false,
                wanted_range: ">=18.2.0".to_string(),
            }],
        )]),
        conflicts: Vec::new(),
        intersections: BTreeMap::from([("react".to_string(), ">=18.2.0".to_string())]),
    }
}

/// pnpm/pnpm#15351
#[test]
fn render_names_the_project_of_each_issue() {
    let issues: IssuesByProjects = BTreeMap::from([
        ("apps/web".to_string(), missing_react_issues()),
        ("apps/docs".to_string(), missing_react_issues()),
    ]);
    let rendered = super::render_peer_issues(&issues);
    assert_eq!(
        rendered,
        "\
apps/docs
  ✕ missing peer react
    Wanted:
      >=18.2.0:
        @my-org/package-a@3.1.4

apps/web
  ✕ missing peer react
    Wanted:
      >=18.2.0:
        @my-org/package-a@3.1.4",
    );
}

#[test]
fn render_skips_projects_without_reportable_issues() {
    let mut unreported = missing_react_issues();
    unreported.intersections.clear();
    let issues: IssuesByProjects = BTreeMap::from([
        (".".to_string(), unreported),
        ("apps/web".to_string(), missing_react_issues()),
    ]);
    let rendered = super::render_peer_issues(&issues);
    assert!(rendered.starts_with("apps/web\n  ✕ missing peer react"), "{rendered}");
    assert!(!rendered.contains("\n.\n") && !rendered.starts_with(".\n"), "{rendered}");
}

#[test]
fn render_names_the_root_project_when_other_projects_are_listed() {
    let issues: IssuesByProjects = BTreeMap::from([
        (".".to_string(), missing_react_issues()),
        (
            "apps/web".to_string(),
            PeerIssues { intersections: BTreeMap::new(), ..missing_react_issues() },
        ),
    ]);
    let rendered = super::render_peer_issues(&issues);
    assert!(rendered.starts_with(".\n  ✕ missing peer react"), "{rendered}");
    assert!(!rendered.contains("apps/web"), "{rendered}");
}

#[test]
fn render_strips_control_characters_from_the_project_heading() {
    let issues: IssuesByProjects =
        BTreeMap::from([("apps/\u{1b}[2J\n-web\u{202e}".to_string(), missing_react_issues())]);
    let rendered = super::render_peer_issues(&issues);
    assert!(rendered.starts_with("apps/[2J-web\n"), "{rendered:?}");
}

#[test]
fn render_omits_the_heading_when_only_the_root_project_has_issues() {
    let issues: IssuesByProjects = BTreeMap::from([(".".to_string(), missing_react_issues())]);
    let rendered = super::render_peer_issues(&issues);
    assert!(rendered.starts_with("✕ missing peer react\n  Wanted:"), "{rendered}");
}

#[test]
fn undeclared_required_peers_respect_ancestor_providers_and_optional_metadata() {
    let mut value = serde_json::json!({
        "lockfileVersion": "9.0",
        "importers": { ".": { "dependencies": {
            "parent": { "specifier": "1.0.0", "version": "1.0.0" }
        } } },
        "packages": {
            "parent@1.0.0": { "resolution": { "integrity": "sha512-parent" } },
            "consumer@1.0.0": {
                "resolution": { "integrity": "sha512-consumer" },
                "peerDependencies": { "provider": "^1.0.0" }
            },
            "provider@1.0.0": { "resolution": { "integrity": "sha512-provider" } }
        },
        "snapshots": {
            "parent@1.0.0": { "dependencies": { "consumer": "1.0.0" } },
            "consumer@1.0.0": { "dependencies": { "provider": "1.0.0" } },
            "provider@1.0.0": {}
        }
    });
    let check = |value: &serde_json::Value| {
        let lockfile = serde_json::from_value(value.clone()).expect("parse lockfile");
        super::UndeclaredPeerInspector::new(&lockfile, std::path::Path::new("."))
            .check(".", crate::WorkspaceRootScope::Exclude)
    };
    let warnings = check(&value);
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].peer, "provider");
    value["snapshots"]["parent@1.0.0"]["dependencies"]["provider"] = "1.0.0".into();
    assert!(check(&value).is_empty());
    value["snapshots"]["parent@1.0.0"]["dependencies"]
        .as_object_mut()
        .unwrap()
        .remove("provider");
    value["packages"]["consumer@1.0.0"]["peerDependenciesMeta"] =
        serde_json::json!({"provider": {"optional": true}});
    assert!(check(&value).is_empty());
    value["packages"]["consumer@1.0.0"]["peerDependenciesMeta"] = serde_json::json!({});
    value["packages"]["consumer@1.0.0"]["peerDependencies"]["provider"] = "^2.0.0".into();
    assert!(check(&value).is_empty());
}

#[test]
fn shared_snapshot_issues_follow_each_projects_path_into_a_cycle() {
    let lockfile = serde_json::from_value(serde_json::json!({
        "lockfileVersion": "9.0",
        "importers": {
            "a": { "dependencies": { "first": { "specifier": "1.0.0", "version": "1.0.0" } } },
            "b": { "dependencies": { "second": { "specifier": "1.0.0", "version": "1.0.0" } } },
            "clean": { "dependencies": { "peer": { "specifier": "1.0.0", "version": "1.0.0" } } },
        },
        "packages": {
            "first@1.0.0": {
                "resolution": { "integrity": "sha512-first" },
                "peerDependencies": { "peer": "^2", "absent": "*" },
            },
        },
        "snapshots": {
            "first@1.0.0": { "dependencies": { "second": "1.0.0", "peer": "1.0.0" } },
            "second@1.0.0": { "dependencies": { "first": "1.0.0" } },
        },
    }))
    .expect("parse lockfile");
    let issues = super::check_peer_dependencies_of_importers(
        super::ImporterPeerCheck {
            lockfile: &lockfile,
            lockfile_dir: std::path::Path::new("."),
            workspace_dir: None,
            importer_ids: &["a".into(), "b".into(), "clean".into()],
            catalogs: None,
            resolve_peers_from_workspace_root: true,
            project_manifests: &super::ProjectManifests::new(),
        },
        None,
    )
    .expect("check peers");
    for (project, expected) in [("a", &["first"][..]), ("b", &["second", "first"])] {
        let project_issues = &issues[project];
        let bad = &project_issues.bad["peer"];
        let missing = &project_issues.missing["absent"];
        assert_eq!(bad.len(), 1);
        assert_eq!(missing.len(), 1);
        for parents in [&bad[0].parents, &missing[0].parents] {
            assert_eq!(
                parents
                    .iter()
                    .map(|pkg| pkg.name.as_str())
                    .collect::<Vec<_>>(),
                expected,
            );
        }
    }
    assert!(issues["clean"].bad.is_empty() && issues["clean"].missing.is_empty(), "{issues:?}");
}
