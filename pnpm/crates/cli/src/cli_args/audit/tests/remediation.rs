use super::{
    super::{
        fix::{
            PackumentPublishInfo,
            PublishInfoLookup,
            filter_advisories_for_fix,
            format_fix_with_update_output,
            minimum_release_age_excludes,
            override_fix_summary,
            overrides::{
                ExistingOverrideFixes,
                create_overrides,
                fix_existing_overrides,
            },
            prune_subsumed_advisories,
        },
        report::AdvisoryId,
        version_ranges::{
            is_range_subset,
            patched_range_for_style,
        },
    },
    age_cutoff,
    deprecate,
    fix_advisory,
    publish_times,
    report_of,
};
use crate::cli_args::audit::fix::update::{
    InstalledPackages,
    advisory_choices,
    classify_for_update,
    report_fixed_remaining,
};
use node_semver::Range;
use pnpm_config::{
    AuditLevel as ConfigAuditLevel,
    Config,
};
use pnpm_registry::RangeSpecStyle;
use pnpm_time::ReleaseCutoff;
use std::collections::{
    BTreeMap,
    HashMap,
    HashSet,
};

#[test]
fn patched_range_for_style_uses_minimum_with_range_spec_style() {
    assert_eq!(patched_range_for_style(">=2.0.0", RangeSpecStyle::Major), "^2.0.0");
    assert_eq!(patched_range_for_style(">=1.2.3", RangeSpecStyle::Major), "^1.2.3");
    assert_eq!(patched_range_for_style(">=1.2.3", RangeSpecStyle::Minor), "~1.2.3");
    assert_eq!(patched_range_for_style(">=1.2.3", RangeSpecStyle::Patch), "1.2.3");
    assert_eq!(patched_range_for_style(">=1.2.3", RangeSpecStyle::Exact), "=1.2.3");
    assert_eq!(patched_range_for_style("not-a-range", RangeSpecStyle::Major), "not-a-range");
}

#[test]
fn advisory_choices_show_the_patched_version_in_the_save_style() {
    let report = report_of(vec![fix_advisory(
        1,
        "vulnerable",
        "<2.0.0",
        Some(">=2.0.0"),
        ConfigAuditLevel::High,
        "GHSA-test-1111-2222",
    )]);
    let label = |style| advisory_choices(&report.advisories, style).1.remove(0);
    assert!(label(RangeSpecStyle::Major).contains("❯ ^2.0.0 "));
    assert!(label(RangeSpecStyle::Minor).contains("❯ ~2.0.0 "));
    assert!(label(RangeSpecStyle::Patch).contains("❯ 2.0.0 "));
    assert!(label(RangeSpecStyle::Exact).contains("❯ =2.0.0 "));
}

#[test]
fn is_range_subset_determines_subset_relationship() {
    assert!(is_range_subset("<7.0.36", "<8.4.31"));
    assert!(!is_range_subset("<8.4.31", "<7.0.36"));
    assert!(is_range_subset("<=0.18.0", "<1.15.0"));
    assert!(!is_range_subset("<1.15.0", "<=0.18.0"));
    assert!(is_range_subset("<1.0.0", "<1.0.0"));
    assert!(!is_range_subset("<1.0.0", ">=2.0.0 <2.1.0"));
    assert!(is_range_subset("<1.0.0 || >=2.0.0 <2.1.0", "<3.0.0"));
    assert!(!is_range_subset("<4.0.0", "<1.0.0 || >=2.0.0 <2.1.0"));
    assert!(!is_range_subset(">=1.0.0-alpha <1.0.0", "<1.0.0"));
    assert!(!is_range_subset("^1.0.0-alpha", ">=0.0.0"));
    assert!(!is_range_subset("~1.0.0-alpha", ">=0.0.0"));
    assert!(is_range_subset("~1.0.0-alpha", "^1.0.0-alpha"));
    assert!(is_range_subset("=1.0.0-alpha.1", "^1.0.0-alpha"));
}

#[test]
fn create_overrides_retains_narrower_range_with_higher_patched_floor() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(1, "foo", "<1.0.2", Some(">=1.0.2"), ConfigAuditLevel::High, "GHSA-1"),
        ),
        (
            "2".to_string(),
            fix_advisory(2, "foo", "<2.0.0", Some(">=1.0.0"), ConfigAuditLevel::High, "GHSA-2"),
        ),
    ]);

    let overrides = create_overrides(&advisories, RangeSpecStyle::Major);

    assert_eq!(
        overrides.into_iter().collect::<Vec<_>>(),
        vec![
            ("foo@<1.0.2".to_string(), "^1.0.2".to_string()),
            ("foo@<2.0.0".to_string(), "^1.0.0".to_string()),
        ],
    );
}

#[test]
fn create_overrides_sorts_and_skips_unfixable() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(1, "zoo", "<2.0.0", Some(">=2.0.0"), ConfigAuditLevel::High, "GHSA-a"),
        ),
        (
            "2".to_string(),
            fix_advisory(2, "abc", "<1.5.0", Some(">=1.5.0"), ConfigAuditLevel::Low, "GHSA-b"),
        ),
        // No patched range: cannot produce an override.
        (
            "3".to_string(),
            fix_advisory(3, "unfixable", ">=0.0.0", None, ConfigAuditLevel::High, "GHSA-c"),
        ),
    ]);

    let overrides = create_overrides(&advisories, RangeSpecStyle::Major);

    assert_eq!(
        overrides.into_iter().collect::<Vec<_>>(),
        vec![
            ("abc@<1.5.0".to_string(), "^1.5.0".to_string()),
            ("zoo@<2.0.0".to_string(), "^2.0.0".to_string()),
        ],
    );
}

#[test]
fn create_overrides_prunes_subset_ranges_for_same_package() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(
                1,
                "postcss",
                "<7.0.36",
                Some(">=7.0.36"),
                ConfigAuditLevel::High,
                "GHSA-1",
            ),
        ),
        (
            "2".to_string(),
            fix_advisory(
                2,
                "postcss",
                "<8.4.31",
                Some(">=8.4.31"),
                ConfigAuditLevel::High,
                "GHSA-2",
            ),
        ),
    ]);

    let overrides = create_overrides(&advisories, RangeSpecStyle::Major);

    assert_eq!(
        overrides.into_iter().collect::<Vec<_>>(),
        vec![("postcss@<8.4.31".to_string(), "^8.4.31".to_string())],
    );
}

#[test]
fn create_overrides_keeps_disjoint_ranges_for_same_package() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(1, "foo", "<1.0.0", Some(">=1.0.0"), ConfigAuditLevel::High, "GHSA-1"),
        ),
        (
            "2".to_string(),
            fix_advisory(
                2,
                "foo",
                ">=2.0.0 <2.1.0",
                Some(">=2.1.0"),
                ConfigAuditLevel::High,
                "GHSA-2",
            ),
        ),
    ]);

    let overrides = create_overrides(&advisories, RangeSpecStyle::Major);

    assert_eq!(
        overrides.into_iter().collect::<Vec<_>>(),
        vec![
            ("foo@<1.0.0".to_string(), "^1.0.0".to_string()),
            ("foo@>=2.0.0 <2.1.0".to_string(), "^2.1.0".to_string()),
        ],
    );
}

#[test]
fn create_overrides_prefers_higher_patched_for_equivalent_ranges() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(1, "foo", "<1.0.0", Some(">=1.0.0"), ConfigAuditLevel::High, "GHSA-1"),
        ),
        (
            "2".to_string(),
            fix_advisory(2, "foo", "<1.0.0", Some(">=1.0.2"), ConfigAuditLevel::High, "GHSA-2"),
        ),
    ]);

    let overrides = create_overrides(&advisories, RangeSpecStyle::Major);

    assert_eq!(
        overrides.into_iter().collect::<Vec<_>>(),
        vec![("foo@<1.0.0".to_string(), "^1.0.2".to_string())],
    );
}

#[test]
fn create_overrides_deduplicates_identical_ranges() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(1, "foo", "<1.0.0", Some(">=1.0.0"), ConfigAuditLevel::High, "GHSA-1"),
        ),
        (
            "2".to_string(),
            fix_advisory(2, "foo", "<1.0.0", Some(">=1.0.0"), ConfigAuditLevel::High, "GHSA-2"),
        ),
    ]);

    let overrides = create_overrides(&advisories, RangeSpecStyle::Major);

    assert_eq!(
        overrides.into_iter().collect::<Vec<_>>(),
        vec![("foo@<1.0.0".to_string(), "^1.0.0".to_string())],
    );
}

#[test]
fn prune_subsumed_advisories_omits_subsets_from_age_excludes() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(
                1,
                "postcss",
                "<7.0.36",
                Some(">=7.0.36"),
                ConfigAuditLevel::High,
                "GHSA-1",
            ),
        ),
        (
            "2".to_string(),
            fix_advisory(
                2,
                "postcss",
                "<8.4.31",
                Some(">=8.4.31"),
                ConfigAuditLevel::High,
                "GHSA-2",
            ),
        ),
    ]);

    let pruned = prune_subsumed_advisories(&advisories);
    assert_eq!(pruned.len(), 1);
    assert!(pruned.contains_key("2"));

    let times = publish_times(
        "postcss",
        &[("7.0.36", "2026-06-01T00:00:00Z"), ("8.4.31", "2026-06-01T00:00:00Z")],
    );

    let excludes = minimum_release_age_excludes(&pruned, &times, age_cutoff()).expect("excludes");
    assert_eq!(excludes, vec!["postcss@8.4.31".to_string()]);
}

#[test]
fn filter_advisories_for_fix_drops_below_level_and_ignored() {
    let report = report_of(vec![
        fix_advisory(1, "high", "<2.0.0", Some(">=2.0.0"), ConfigAuditLevel::High, "GHSA-high-1"),
        fix_advisory(2, "info", "<2.0.0", Some(">=2.0.0"), ConfigAuditLevel::Info, "GHSA-info-1"),
        fix_advisory(
            3,
            "ignored",
            "<2.0.0",
            Some(">=2.0.0"),
            ConfigAuditLevel::Critical,
            "GHSA-skip-1",
        ),
    ]);
    let mut config = Config::default();
    config.audit_config.ignore_ghsas = vec!["GHSA-skip-1".to_string()];

    let filtered = filter_advisories_for_fix(&report, ConfigAuditLevel::Low, &config);

    assert!(filtered.contains_key("1"), "high stays");
    assert!(!filtered.contains_key("2"), "info is below the low audit level");
    assert!(!filtered.contains_key("3"), "ignored GHSA is dropped");
}

#[test]
fn format_fix_with_update_output_lists_fixed_and_remaining() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(
                1,
                "fixed-pkg",
                "<2.0.0",
                Some(">=2.0.0"),
                ConfigAuditLevel::High,
                "GHSA-a",
            ),
        ),
        (
            "2".to_string(),
            fix_advisory(
                2,
                "stuck-pkg",
                "<2.0.0",
                Some(">=2.0.0"),
                ConfigAuditLevel::Low,
                "GHSA-b",
            ),
        ),
    ]);

    let output = format_fix_with_update_output(
        &[AdvisoryId::Number(1)],
        &[AdvisoryId::Number(2)],
        &advisories,
    );

    assert!(output.contains("1 vulnerability was fixed, 1 vulnerability remains."));
    assert!(output.contains("The fixed vulnerabilities are:"));
    assert!(output.contains("fixed-pkg"));
    assert!(output.contains("The remaining vulnerabilities are:"));
    assert!(output.contains("stuck-pkg"));
}

#[test]
fn minimum_release_age_excludes_uses_patched_minimums_and_skips_unfixable() {
    let advisories = report_of(vec![
        fix_advisory(1, "foo", "<2.0.0", Some(">=2.0.0"), ConfigAuditLevel::High, "GHSA-a"),
        // No patched range: contributes no exclude entry.
        fix_advisory(2, "bar", ">=0.0.0", None, ConfigAuditLevel::High, "GHSA-b"),
    ])
    .advisories;

    // No publish-time information at all: fail open, keep the entry.
    let excludes = minimum_release_age_excludes(&advisories, &HashMap::new(), age_cutoff())
        .expect("compute excludes");

    assert_eq!(excludes, vec!["foo@2.0.0".to_string()]);
}

#[test]
fn minimum_release_age_excludes_drops_versions_older_than_the_cutoff() {
    let advisories = report_of(vec![
        fix_advisory(1, "old", "<2.0.0", Some(">=2.0.0"), ConfigAuditLevel::High, "GHSA-a"),
        fix_advisory(2, "fresh", "<3.0.0", Some(">=3.0.0"), ConfigAuditLevel::High, "GHSA-b"),
    ])
    .advisories;
    let times = HashMap::from([
        (
            "old".to_string(),
            PublishInfoLookup::Resolved(PackumentPublishInfo {
                time: HashMap::from([("2.0.0".to_string(), "2020-01-01T00:00:00Z".to_string())]),
                deprecated: HashSet::new(),
            }),
        ),
        (
            "fresh".to_string(),
            PublishInfoLookup::Resolved(PackumentPublishInfo {
                time: HashMap::from([("3.0.0".to_string(), "2026-06-01T00:00:00Z".to_string())]),
                deprecated: HashSet::new(),
            }),
        ),
    ]);

    let excludes =
        minimum_release_age_excludes(&advisories, &times, age_cutoff()).expect("compute excludes");

    assert_eq!(excludes, vec!["fresh@3.0.0".to_string()], "the old fix needs no bypass");
}

#[test]
fn minimum_release_age_excludes_drops_versions_published_exactly_at_the_cutoff() {
    let advisories = report_of(vec![fix_advisory(
        1,
        "foo",
        "<2.0.0",
        Some(">=2.0.0"),
        ConfigAuditLevel::High,
        "GHSA-a",
    )])
    .advisories;
    let times = publish_times("foo", &[("2.0.0", "2026-01-01T00:00:00Z")]);

    let excludes =
        minimum_release_age_excludes(&advisories, &times, age_cutoff()).expect("compute excludes");

    assert!(excludes.is_empty(), "a version at the cutoff is mature: {excludes:?}");
}

#[test]
fn minimum_release_age_excludes_keeps_every_version_under_a_cutoff_before_the_earliest_timestamp() {
    let advisories = report_of(vec![fix_advisory(
        1,
        "old",
        "<2.0.0",
        Some(">=2.0.0"),
        ConfigAuditLevel::High,
        "GHSA-a",
    )])
    .advisories;
    let times = publish_times("old", &[("2.0.0", "2020-01-01T00:00:00Z")]);

    let excludes = minimum_release_age_excludes(&advisories, &times, ReleaseCutoff::BeforeEarliest)
        .expect("compute excludes");

    assert_eq!(
        excludes,
        vec!["old@2.0.0".to_string()],
        "no version is old enough to skip a bypass",
    );
}

#[test]
fn minimum_release_age_excludes_keeps_versions_with_unknown_publish_times() {
    let advisories = report_of(vec![
        fix_advisory(2, "garbled", "<3.0.0", Some(">=3.0.0"), ConfigAuditLevel::High, "GHSA-b"),
        fix_advisory(3, "unfetchable", "<4.0.0", Some(">=4.0.0"), ConfigAuditLevel::High, "GHSA-c"),
        fix_advisory(4, "ambiguous", "<5.0.0", Some(">=5.0.0"), ConfigAuditLevel::High, "GHSA-d"),
    ])
    .advisories;
    let times = HashMap::from([
        // The timestamp does not parse.
        (
            "garbled".to_string(),
            PublishInfoLookup::Resolved(PackumentPublishInfo {
                time: HashMap::from([("3.0.0".to_string(), "not-a-date".to_string())]),
                deprecated: HashSet::new(),
            }),
        ),
        // The fetch failed outright.
        ("unfetchable".to_string(), PublishInfoLookup::Unavailable),
        // Mixed/undeclared registry origin must not authorize a bypass.
        ("ambiguous".to_string(), PublishInfoLookup::AmbiguousOrigin),
    ]);

    let excludes =
        minimum_release_age_excludes(&advisories, &times, age_cutoff()).expect("compute excludes");

    assert_eq!(
        excludes,
        vec!["garbled@3.0.0".to_string(), "unfetchable@4.0.0".to_string()],
        "unknown publish times fail open so a fresh fix stays installable",
    );
}

#[test]
fn minimum_release_age_excludes_drops_versions_missing_from_the_packument() {
    let advisories = report_of(vec![fix_advisory(
        1,
        "absent",
        "<2.0.0",
        Some(">=2.0.0"),
        ConfigAuditLevel::High,
        "GHSA-a",
    )])
    .advisories;
    // The packument was fetched but names no such version: the patched
    // release was never published.
    let times = publish_times("absent", &[("1.0.0", "2020-01-01T00:00:00Z")]);

    let excludes =
        minimum_release_age_excludes(&advisories, &times, age_cutoff()).expect("compute excludes");

    assert!(excludes.is_empty(), "an unpublished patched version gets no bypass: {excludes:?}");
}

#[test]
fn minimum_release_age_excludes_uses_lowest_published_version_satisfying_range() {
    let advisories = report_of(vec![fix_advisory(
        1,
        "foo",
        "<2.0.0",
        Some(">=2.0.0"),
        ConfigAuditLevel::High,
        "GHSA-a",
    )])
    .advisories;
    // 2.0.0 was never published; 2.0.1 is the lowest published version
    // satisfying >=2.0.0 and it is fresh enough to need the bypass.
    let times = publish_times("foo", &[("2.0.1", "2026-06-01T00:00:00Z")]);

    let excludes =
        minimum_release_age_excludes(&advisories, &times, age_cutoff()).expect("compute excludes");

    assert_eq!(
        excludes,
        vec!["foo@2.0.1".to_string()],
        "the lowest published satisfying version is used",
    );
}

#[test]
fn minimum_release_age_excludes_skips_deprecated_versions() {
    let advisories = report_of(vec![fix_advisory(
        1,
        "lodash-es",
        "<4.18.0",
        Some(">=4.18.0"),
        ConfigAuditLevel::High,
        "GHSA-a",
    )])
    .advisories;
    // 4.18.0 is deprecated; 4.18.1 is the lowest non-deprecated published
    // version satisfying >=4.18.0.
    let mut info = publish_times(
        "lodash-es",
        &[("4.18.0", "2026-06-01T00:00:00Z"), ("4.18.1", "2026-06-01T01:00:00Z")],
    );
    deprecate(&mut info, "lodash-es", "4.18.0");

    let excludes =
        minimum_release_age_excludes(&advisories, &info, age_cutoff()).expect("compute excludes");

    assert_eq!(
        excludes,
        vec!["lodash-es@4.18.1".to_string()],
        "the deprecated version is skipped in favor of the next non-deprecated one",
    );
}

#[test]
fn minimum_release_age_excludes_skips_deprecated_versions_spelled_differently() {
    let advisories = report_of(vec![fix_advisory(
        1,
        "lodash-es",
        "<4.18.0",
        Some(">=4.18.0"),
        ConfigAuditLevel::High,
        "GHSA-a",
    )])
    .advisories;
    // The `time` map spells 4.18.0 with a leading `v` while `versions` (the
    // source of the deprecation set) does not.
    let mut info = publish_times(
        "lodash-es",
        &[("v4.18.0", "2026-06-01T00:00:00Z"), ("4.18.1", "2026-06-01T01:00:00Z")],
    );
    deprecate(&mut info, "lodash-es", "4.18.0");

    let excludes =
        minimum_release_age_excludes(&advisories, &info, age_cutoff()).expect("compute excludes");

    assert_eq!(
        excludes,
        vec!["lodash-es@4.18.1".to_string()],
        "deprecation is matched on the parsed version, not the raw packument key",
    );
}

#[test]
fn minimum_release_age_excludes_prefers_a_stable_release_over_a_lower_prerelease() {
    let advisories = report_of(vec![fix_advisory(
        1,
        "foo",
        "<=1.9.9",
        Some(">=1.9.10"),
        ConfigAuditLevel::High,
        "GHSA-a",
    )])
    .advisories;
    // 2.0.0-beta.1 sorts below 2.0.0 but is not a release users should be
    // pointed at as the fix.
    let times = publish_times(
        "foo",
        &[("2.0.0-beta.1", "2026-06-01T00:00:00Z"), ("2.0.0", "2026-06-01T01:00:00Z")],
    );

    let excludes =
        minimum_release_age_excludes(&advisories, &times, age_cutoff()).expect("compute excludes");

    assert_eq!(
        excludes,
        vec!["foo@2.0.0".to_string()],
        "the stable release outranks the lower-sorting prerelease",
    );
}

#[test]
fn classify_for_update_routes_unparsable_ranges_to_remaining() {
    let advisories = report_of(vec![
        fix_advisory(1, "ok", "<2.0.0", Some(">=2.0.0"), ConfigAuditLevel::High, "GHSA-a"),
        fix_advisory(2, "any", ">=0.0.0", None, ConfigAuditLevel::High, "GHSA-b"),
        // An untrusted registry could send a range we can't parse.
        fix_advisory(3, "broken", "not a range", None, ConfigAuditLevel::High, "GHSA-c"),
        // ...or pad an unfixable sentinel with whitespace.
        fix_advisory(4, "padded", "  >=0.0.0  ", None, ConfigAuditLevel::High, "GHSA-d"),
    ])
    .advisories;

    let classification = classify_for_update(&advisories);

    assert!(classification.vulnerabilities.contains_key("ok"));
    assert!(classification.unfixable.contains_key("any"));
    assert!(
        classification.unfixable.contains_key("padded"),
        "a padded sentinel is still unfixable",
    );
    assert_eq!(
        classification.unparsable,
        vec![AdvisoryId::Number(3)],
        "an unparsable range must not be dropped",
    );
}

#[test]
fn classify_for_update_trims_module_names() {
    // A whitespace-padded module name from an untrusted registry must key the
    // guard and the installed-name comparison by the clean package name.
    let advisories = report_of(vec![fix_advisory(
        1,
        "  vulnerable  ",
        "<2.0.0",
        Some(">=2.0.0"),
        ConfigAuditLevel::High,
        "GHSA-a",
    )])
    .advisories;

    let classification = classify_for_update(&advisories);

    assert!(classification.vulnerabilities.contains_key("vulnerable"));
    assert!(!classification.vulnerabilities.contains_key("  vulnerable  "));
}

#[test]
fn report_fixed_remaining_keeps_non_semver_installed_packages_remaining() {
    let mut vulnerabilities: HashMap<String, Vec<(AdvisoryId, Range)>> = HashMap::new();
    vulnerabilities.insert(
        "gone".to_string(),
        vec![(AdvisoryId::Number(1), "<2.0.0".parse().unwrap())],
    );
    vulnerabilities.insert(
        "bumped".to_string(),
        vec![(AdvisoryId::Number(2), "<2.0.0".parse().unwrap())],
    );
    vulnerabilities.insert(
        "non-semver".to_string(),
        vec![(AdvisoryId::Number(3), "<2.0.0".parse().unwrap())],
    );

    // `non-semver` is still installed but only under a non-semver key, so its
    // version can't be range-checked.
    let installed = InstalledPackages {
        names: ["bumped".to_string(), "non-semver".to_string()].into_iter().collect(),
        versions: HashMap::from([("bumped".to_string(), vec!["2.0.0".parse().unwrap()])]),
    };

    let (fixed, remaining) =
        report_fixed_remaining(&vulnerabilities, &HashMap::new(), &[], &installed);

    assert!(fixed.contains(&AdvisoryId::Number(1)), "an absent package is fixed");
    assert!(fixed.contains(&AdvisoryId::Number(2)), "a package bumped out of range is fixed");
    assert!(
        remaining.contains(&AdvisoryId::Number(3)),
        "a package surviving only under a non-semver key cannot be proven fixed",
    );
    assert!(!fixed.contains(&AdvisoryId::Number(3)));
}

#[test]
fn fix_with_update_tracks_string_advisory_ids() {
    let with_string_id = |id: &str, module_name: &str, severity: ConfigAuditLevel| {
        let mut advisory =
            fix_advisory(0, module_name, "<2.0.0", Some(">=2.0.0"), severity, "GHSA-a");
        advisory.id = AdvisoryId::String(id.to_string());
        advisory
    };
    let advisories = report_of(vec![
        with_string_id("CUSTOM-1", "bumped", ConfigAuditLevel::High),
        with_string_id("CUSTOM-2", "stuck", ConfigAuditLevel::Low),
    ])
    .advisories;

    let classification = classify_for_update(&advisories);
    let installed = InstalledPackages {
        names: ["bumped".to_string(), "stuck".to_string()].into_iter().collect(),
        versions: HashMap::from([
            ("bumped".to_string(), vec!["2.0.0".parse().unwrap()]),
            ("stuck".to_string(), vec!["1.0.0".parse().unwrap()]),
        ]),
    };
    let (fixed, remaining) = report_fixed_remaining(
        &classification.vulnerabilities,
        &classification.unfixable,
        &classification.unparsable,
        &installed,
    );

    assert_eq!(fixed, vec![AdvisoryId::String("CUSTOM-1".to_string())]);
    assert_eq!(remaining, vec![AdvisoryId::String("CUSTOM-2".to_string())]);

    let output = format_fix_with_update_output(&fixed, &remaining, &advisories);
    assert!(output.contains("bumped"));
    assert!(output.contains("stuck"));
    assert!(!output.contains("details not found"));
}

fn two_foo_advisories() -> BTreeMap<String, crate::cli_args::audit::AuditAdvisory> {
    BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(1, "foo", "<1.0.2", Some(">=1.0.2"), ConfigAuditLevel::High, "GHSA-1"),
        ),
        (
            "2".to_string(),
            fix_advisory(
                2,
                "foo",
                ">=1.0.2 <1.3.0",
                Some(">=1.3.0"),
                ConfigAuditLevel::High,
                "GHSA-2",
            ),
        ),
    ])
}

fn fix_existing(
    existing: &[(&str, &str)],
    advisories: &BTreeMap<String, crate::cli_args::audit::AuditAdvisory>,
    range_spec_style: RangeSpecStyle,
) -> ExistingOverrideFixes {
    let existing = existing
        .iter()
        .map(|(selector, value)| (selector.to_string(), value.to_string()))
        .collect();
    let added = BTreeMap::from([("foo@<1.0.2".to_string(), "^1.0.2".to_string())]);
    let skipped = std::collections::BTreeSet::from(["hooked>foo".to_string()]);
    fix_existing_overrides(&existing, &skipped, &added, advisories, range_spec_style)
}

fn rewritten(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(selector, value)| (selector.to_string(), value.to_string()))
        .collect()
}

#[test]
fn fix_existing_overrides_picks_a_value_no_advisory_of_the_package_covers() {
    let fixes = fix_existing(
        &[
            ("foo@^1.0.0", "~1.0.0"),
            ("parent>foo", "1.0.0"),
            ("foo@<1.0.2", "1.0.0"),
            ("foo@<0.1.0", "link:../foo"),
            ("foo@^2.0.0", "2.0.0"),
            ("hooked>foo", "1.0.0"),
        ],
        &two_foo_advisories(),
        RangeSpecStyle::Patch,
    );

    assert_eq!(
        fixes,
        ExistingOverrideFixes {
            rewritten: rewritten(&[("foo@^1.0.0", "1.3.0"), ("parent>foo", "1.3.0")]),
            unresolved: vec![],
            fixing_advisories: std::collections::BTreeSet::from(["2".to_string()]),
        },
    );
}

#[test]
fn fix_existing_overrides_keeps_a_convergence_value_exact() {
    let fixes = fix_existing(&[("foo@", "1.0.0")], &two_foo_advisories(), RangeSpecStyle::Major);

    assert_eq!(fixes.rewritten, rewritten(&[("foo@", "1.3.0")]));
}

#[test]
fn fix_existing_overrides_reports_wildcard_targets_instead_of_rewriting_them() {
    let fixes = fix_existing(
        &[("f*", "1.0.0"), ("parent>*", "1.0.0"), ("b*", "1.0.0")],
        &two_foo_advisories(),
        RangeSpecStyle::Major,
    );

    assert_eq!(
        fixes,
        ExistingOverrideFixes {
            rewritten: BTreeMap::new(),
            unresolved: vec!["f*".to_string(), "parent>*".to_string()],
            fixing_advisories: std::collections::BTreeSet::new(),
        },
    );
}

#[test]
fn fix_existing_overrides_reports_an_override_no_patched_range_fixes() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(1, "foo", "<1.0.2", Some(">=1.0.2"), ConfigAuditLevel::High, "GHSA-1"),
        ),
        (
            "2".to_string(),
            fix_advisory(2, "foo", ">=1.0.2", None, ConfigAuditLevel::High, "GHSA-2"),
        ),
    ]);

    let fixes = fix_existing(&[("parent>foo", "1.0.0")], &advisories, RangeSpecStyle::Major);

    assert_eq!(
        fixes,
        ExistingOverrideFixes {
            rewritten: BTreeMap::new(),
            unresolved: vec!["parent>foo".to_string()],
            fixing_advisories: std::collections::BTreeSet::new(),
        },
    );
}

#[test]
fn fix_existing_overrides_keeps_each_override_on_its_release_line() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(1, "foo", "<1.0.2", Some(">=1.0.2"), ConfigAuditLevel::High, "GHSA-1"),
        ),
        (
            "2".to_string(),
            fix_advisory(
                2,
                "foo",
                ">=3.0.0 <3.0.2",
                Some(">=3.0.2"),
                ConfigAuditLevel::High,
                "GHSA-2",
            ),
        ),
    ]);

    let fixes = fix_existing(
        &[("parent>foo", "^3.0.0"), ("other>foo", "1.0.0")],
        &advisories,
        RangeSpecStyle::Major,
    );

    assert_eq!(fixes.rewritten, rewritten(&[("other>foo", "^1.0.2"), ("parent>foo", "^3.0.2")]));
}

#[test]
fn fix_existing_overrides_reads_vulnerable_ranges_like_the_report() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(1, "foo", "<1.0.1", Some(">=1.0.1"), ConfigAuditLevel::High, "GHSA-1"),
        ),
        (
            "2".to_string(),
            fix_advisory(
                2,
                "foo",
                "<1.0.0 >=1.0.1 <1.5.0",
                Some(">=1.5.0"),
                ConfigAuditLevel::High,
                "GHSA-2",
            ),
        ),
    ]);
    assert!(
        crate::cli_args::audit::version_ranges::satisfies_safe("1.0.1", "<1.0.0 >=1.0.1 <1.5.0"),
        "the report treats 1.0.1 as vulnerable",
    );

    let fixes = fix_existing(&[("parent>foo", "1.0.0")], &advisories, RangeSpecStyle::Patch);

    assert_eq!(fixes.rewritten, rewritten(&[("parent>foo", "1.5.0")]));
}

#[test]
fn fix_existing_overrides_prefers_a_safe_fix_on_the_pinned_release_line() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(
                1,
                "foo",
                "<1.0.5 || >=2.0.0 <2.0.3",
                Some(">=2.0.3"),
                ConfigAuditLevel::High,
                "GHSA-1",
            ),
        ),
        (
            "2".to_string(),
            fix_advisory(2, "foo", "<1.0.5", Some(">=1.0.5"), ConfigAuditLevel::High, "GHSA-2"),
        ),
    ]);

    let fixes = fix_existing(&[("parent>foo", "1.0.0")], &advisories, RangeSpecStyle::Major);

    assert_eq!(fixes.rewritten, rewritten(&[("parent>foo", "^1.0.5")]));
}

#[test]
fn override_fix_summary_escapes_control_characters_in_unresolved_selectors() {
    let fixes = ExistingOverrideFixes {
        rewritten: BTreeMap::new(),
        unresolved: vec!["foo*\u{1b}[2Kforged".to_string()],
        ..ExistingOverrideFixes::default()
    };

    let summary = override_fix_summary(&BTreeMap::new(), &fixes).expect("summary");

    assert!(!summary.contains('\u{1b}'), "{summary:?}");
    assert!(summary.contains("foo*"), "{summary:?}");
}

#[test]
fn fix_existing_overrides_reports_a_value_with_no_lowest_version() {
    let advisories = BTreeMap::from([
        (
            "1".to_string(),
            fix_advisory(1, "foo", "<1.0.2", Some(">=1.0.2"), ConfigAuditLevel::High, "GHSA-1"),
        ),
        (
            "2".to_string(),
            fix_advisory(
                2,
                "foo",
                ">=3.0.0 <3.0.2",
                Some(">=3.0.2"),
                ConfigAuditLevel::High,
                "GHSA-2",
            ),
        ),
    ]);
    let value = ">1.0.0 <1.0.1 || =3.0.0";
    let value_range = node_semver::Range::parse(value).expect("value parses");
    assert_eq!(value_range.min_version(), None, "the case relies on an unknown minimum");

    let fixes = fix_existing(&[("parent>foo", value)], &advisories, RangeSpecStyle::Major);

    assert_eq!(fixes.rewritten, BTreeMap::new());
    assert_eq!(fixes.unresolved, vec!["parent>foo".to_string()]);
}
