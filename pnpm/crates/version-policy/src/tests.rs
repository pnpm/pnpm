use crate::{
    PolicyMatch,
    VersionPolicyError,
    create_package_version_policy,
    expand_package_version_exclusions,
    expand_package_version_specs,
    merge_package_version_specs,
};
use pretty_assertions::assert_eq;

fn expand(specs: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = expand_package_version_specs(specs.iter().copied())
        .unwrap()
        .into_iter()
        .collect();
    out.sort();
    out
}

#[test]
fn bare_name_expands_verbatim() {
    assert_eq!(expand(&["foo"]), vec!["foo".to_string()]);
}

#[test]
fn scoped_bare_name_expands_verbatim() {
    assert_eq!(expand(&["@scope/foo"]), vec!["@scope/foo".to_string()]);
}

#[test]
fn name_at_exact_version_expands_to_one_literal() {
    assert_eq!(expand(&["foo@1.0.0"]), vec!["foo@1.0.0".to_string()]);
}

#[test]
fn scoped_name_at_exact_version_expands_to_one_literal() {
    assert_eq!(expand(&["@scope/foo@1.2.3"]), vec!["@scope/foo@1.2.3".to_string()]);
}

#[test]
fn version_union_expands_into_separate_literals() {
    let result = expand(&["qar@1.0.0 || 2.0.0"]);
    assert_eq!(result, vec!["qar@1.0.0".to_string(), "qar@2.0.0".to_string()]);
}

#[test]
fn version_union_trims_whitespace_around_each_version() {
    // Extra whitespace around `||` and around each version. Mirrors
    // semver-js's `valid()` which trims internally before parsing.
    let result = expand(&["foo@  1.0.0   ||  2.0.0  "]);
    assert_eq!(result, vec!["foo@1.0.0".to_string(), "foo@2.0.0".to_string()]);
}

#[test]
fn name_with_wildcard_alone_is_kept_verbatim() {
    assert_eq!(expand(&["is-*"]), vec!["is-*".to_string()]);
}

#[test]
fn negated_crate_rule_errors() {
    for rule in ["!crate:demo", "crate:!demo"] {
        let err = create_package_version_policy(["crate:*", rule]).expect_err("must reject");
        assert!(matches!(err, VersionPolicyError::NegatedCrateRule { .. }), "got: {err:?}");
    }
    assert!(create_package_version_policy(["!demo", "crate:demo"]).is_ok());
}

#[test]
fn wildcard_name_with_version_errors() {
    let err = expand_package_version_specs(["foo*@1.0.0"]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::NamePatternInVersionUnion { .. }), "got: {err:?}");
}

#[test]
fn non_semver_version_in_union_errors() {
    let err = expand_package_version_specs(["foo@not-a-version"]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "got: {err:?}");
}

#[test]
fn mixed_valid_invalid_union_errors() {
    let err =
        expand_package_version_specs(["foo@1.0.0 || not-a-version"]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "got: {err:?}");
}

/// `semver.valid` is strict: loose input that `Version::parse` would
/// normalize into another version is not an exact version.
#[test]
fn loose_version_in_union_errors() {
    for spec in
        ["foo@1.2.3alpha", "foo@01.2.3", "foo@1.2.3-01", "foo@v 1.2.3", "foo@1.0.0 || 1.2.3foo"]
    {
        let err = create_package_version_policy([spec]).expect_err(spec);
        assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "{spec}: {err:?}");
    }
}

#[test]
fn version_with_leading_v_or_build_metadata_expands_to_the_bare_version() {
    assert_eq!(expand(&["foo@v1.2.3 || 2.0.0+build.01"]), ["foo@1.2.3", "foo@2.0.0"]);
}

#[test]
fn leading_v_counts_toward_the_version_length_limit() {
    let build = "a".repeat(250);
    assert_eq!(expand(&[&format!("foo@1.2.3+{build}")]), ["foo@1.2.3"]);
    assert_eq!(expand(&[&format!("foo@v1.2.3+{}", &build[1..])]), ["foo@1.2.3"]);
    let err =
        create_package_version_policy([format!("foo@v1.2.3+{build}")]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "got: {err:?}");
}

#[test]
fn non_ascii_identifier_in_union_errors() {
    for spec in ["foo@1.2.3-Ł", "foo@1.2.3+Ł"] {
        let err = create_package_version_policy([spec]).expect_err(spec);
        assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "{spec}: {err:?}");
    }
}

#[test]
fn union_member_is_trimmed_like_javascript() {
    assert_eq!(expand(&["foo@\u{feff}1.2.3"]), ["foo@1.2.3"]);
    let err = create_package_version_policy(["foo@\u{85}1.2.3"]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "got: {err:?}");
}

#[test]
fn version_component_up_to_max_safe_integer_is_accepted() {
    assert_eq!(expand(&["foo@9007199254740991.0.0"]), ["foo@9007199254740991.0.0"]);
    let err = create_package_version_policy(["foo@9007199254740992.0.0"]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "got: {err:?}");
}

#[test]
fn version_above_the_legacy_parser_limit_keys_and_sorts_like_npm() {
    let policy = create_package_version_policy(["foo@9007199254740991.0.0"]).unwrap();
    assert!(policy.matches_version("foo", "9007199254740991.0.0+build"));
    let merged = merge_package_version_specs(["foo@1000000000000000.0.0", "foo@2.0.0"]).unwrap();
    assert_eq!(merged, ["foo@2.0.0 || 1000000000000000.0.0"]);
}

#[test]
fn build_metadata_only_the_lockfile_parser_reads_is_still_dropped_for_matching() {
    assert!(node_semver::npm::parse("1.2.3+Ł").is_none());
    let policy = create_package_version_policy(["foo@1.2.3"]).unwrap();
    assert!(policy.matches_version("foo", "1.2.3+Ł"));
}

#[test]
fn merge_dedups_versions_npm_compares_as_equal() {
    let merged = merge_package_version_specs([
        "foo@1.0.0-9007199254740993",
        "foo@1.0.0-9007199254740992",
        "foo@1.0.0-9007199254740993",
    ])
    .unwrap();
    assert_eq!(merged, ["foo@1.0.0-9007199254740992 || 1.0.0-9007199254740993"]);
}

#[test]
fn empty_input_yields_empty_set() {
    let result = expand_package_version_specs::<_, &str>([]).unwrap();
    assert!(result.is_empty());
}

#[test]
fn duplicate_specs_collapse_in_set() {
    let result = expand(&["foo", "foo", "foo@1.0.0 || 1.0.0"]);
    assert_eq!(result, vec!["foo".to_string(), "foo@1.0.0".to_string()]);
}

// ─── create_package_version_policy ────────────────────────────────────

#[test]
fn create_policy_exact_version_match_returns_versions() {
    let policy = create_package_version_policy(["axios@1.12.2"]).unwrap();
    assert_eq!(policy.matches("axios"), PolicyMatch::ExactVersions(vec!["1.12.2".to_string()]));
    assert_eq!(policy.matches("is-odd"), PolicyMatch::No);
}

#[test]
fn create_policy_wildcard_name_matches_via_matcher() {
    let policy = create_package_version_policy(["is-*"]).unwrap();
    assert_eq!(policy.matches("is-odd"), PolicyMatch::AnyVersion);
    assert_eq!(policy.matches("is-even"), PolicyMatch::AnyVersion);
    assert_eq!(policy.matches("lodash"), PolicyMatch::No);
}

#[test]
fn covers_every_version_only_for_a_bare_name_or_wildcard_match() {
    let policy =
        create_package_version_policy(["axios@1.12.2", "is-*", "lodash@4.17.21", "lodash"])
            .unwrap();
    assert!(!policy.covers_every_version("axios"));
    assert!(policy.covers_every_version("is-odd"));
    assert!(policy.covers_every_version("lodash"));
    assert!(!policy.covers_every_version("react"));
}

#[test]
fn create_policy_scoped_name_at_exact_version() {
    let policy = create_package_version_policy(["@babel/core@7.20.0"]).unwrap();
    assert_eq!(
        policy.matches("@babel/core"),
        PolicyMatch::ExactVersions(vec!["7.20.0".to_string()]),
    );
}

#[test]
fn create_policy_scoped_bare_name_returns_any_version() {
    let policy = create_package_version_policy(["@babel/core"]).unwrap();
    assert_eq!(policy.matches("@babel/core"), PolicyMatch::AnyVersion);
}

#[test]
fn create_policy_distinct_name_rules() {
    let policy = create_package_version_policy(["axios@1.12.2", "lodash@4.17.21", "is-*"]).unwrap();
    assert_eq!(policy.matches("axios"), PolicyMatch::ExactVersions(vec!["1.12.2".to_string()]));
    assert_eq!(policy.matches("lodash"), PolicyMatch::ExactVersions(vec!["4.17.21".to_string()]));
    assert_eq!(policy.matches("is-odd"), PolicyMatch::AnyVersion);
}

#[test]
fn create_policy_multiple_exact_version_rules_for_same_name_merge() {
    let policy = create_package_version_policy(["form-data@4.0.6", "form-data@2.5.6"]).unwrap();
    assert_eq!(
        policy.matches("form-data"),
        PolicyMatch::ExactVersions(vec!["4.0.6".to_string(), "2.5.6".to_string()]),
    );
}

#[test]
fn create_policy_merges_exact_versions_and_unions_for_same_name() {
    let policy =
        create_package_version_policy(["form-data@4.0.6", "form-data@2.5.6 || 2.5.7"]).unwrap();
    assert_eq!(
        policy.matches("form-data"),
        PolicyMatch::ExactVersions(vec![
            "4.0.6".to_string(),
            "2.5.6".to_string(),
            "2.5.7".to_string(),
        ]),
    );
}

#[test]
fn create_policy_deduplicates_repeated_versions_across_rules() {
    let policy = create_package_version_policy(["form-data@4.0.6", "form-data@4.0.6"]).unwrap();
    assert_eq!(policy.matches("form-data"), PolicyMatch::ExactVersions(vec!["4.0.6".to_string()]));
}

#[test]
fn create_policy_bare_rule_after_exact_keeps_exact_versions() {
    let policy = create_package_version_policy(["axios@1.12.2", "axios"]).unwrap();
    assert_eq!(policy.matches("axios"), PolicyMatch::AnyVersion);
}

#[test]
fn create_policy_bare_rule_listed_first_wins_over_later_exact() {
    let policy = create_package_version_policy(["axios", "axios@1.12.2"]).unwrap();
    assert_eq!(policy.matches("axios"), PolicyMatch::AnyVersion);
}

#[test]
fn create_policy_wildcard_after_exact_keeps_exact_versions() {
    let policy = create_package_version_policy(["axios@1.12.2", "ax*"]).unwrap();
    assert_eq!(policy.matches("axios"), PolicyMatch::AnyVersion);
}

#[test]
fn create_policy_wildcard_listed_first_wins_over_later_exact() {
    let policy = create_package_version_policy(["ax*", "axios@1.12.2"]).unwrap();
    assert_eq!(policy.matches("axios"), PolicyMatch::AnyVersion);
}

#[test]
fn create_policy_range_specifier_in_version_errors() {
    let err = create_package_version_policy(["lodash@^4.17.0"]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "got: {err:?}");

    let err = create_package_version_policy(["lodash@~4.17.0"]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "got: {err:?}");

    let err = create_package_version_policy(["react@>=18.0.0"]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "got: {err:?}");
}

#[test]
fn create_policy_wildcard_with_version_errors() {
    for spec in [
        "is-*@1.0.0",
        "@sc?pe/pkg@1.0.0",
        "@*/pkg-*@1.0.0",
        "@/pkg-*@1.0.0",
        "@scope/nested/pkg-*@1.0.0",
        "pkg-?@1.0.0 || 2.0.0",
    ] {
        let err = create_package_version_policy([spec]).expect_err("must reject");
        assert!(
            matches!(err, VersionPolicyError::NamePatternInVersionUnion { .. }),
            "got: {err:?}",
        );
    }
}

#[test]
fn scoped_name_patterns_match_only_the_listed_versions() {
    let policy =
        create_package_version_policy(["@scope/tool-*@1.0.0 || 2.0.0", "@scope/bin-?@3.0.0"])
            .unwrap();
    assert!(policy.matches_version("@scope/tool-linux", "2.0.0"));
    assert!(!policy.matches_version("@scope/tool-linux", "2.0.1"));
    assert!(!policy.matches_version("@other/tool-linux", "2.0.0"));
    assert!(policy.matches_version("@scope/bin-a", "3.0.0"));
    assert!(!policy.matches_version("@scope/bin-ab", "3.0.0"));
    assert!(matches!(policy.matches("@scope/tool-linux"), PolicyMatch::ExactVersions(_)));
    assert!(create_package_version_policy(["@scope/tool-*@^1.0.0"]).is_err());
}

#[test]
fn literal_expansion_rejects_versioned_scoped_patterns() {
    assert!(matches!(
        expand_package_version_specs(["@scope/tool-*@1.0.0"]),
        Err(VersionPolicyError::NamePatternInVersionUnion { .. }),
    ));
}

#[test]
fn merge_and_prune_preserve_versioned_scoped_patterns() {
    let merged =
        merge_package_version_specs(["@scope/tool-*@2.0.0", "@scope/tool-*@1.0.0"]).unwrap();
    assert_eq!(merged, ["@scope/tool-*@1.0.0 || 2.0.0"]);
    let resolved = crate::ResolvedPackageVersions::new();
    assert_eq!(crate::drop_unresolved_package_version_specs(&merged, &resolved), merged);
}

#[test]
fn create_policy_version_union_unscoped() {
    let policy = create_package_version_policy(["axios@1.12.0 || 1.12.1"]).unwrap();
    assert_eq!(
        policy.matches("axios"),
        PolicyMatch::ExactVersions(vec!["1.12.0".to_string(), "1.12.1".to_string()]),
    );
}

#[test]
fn create_policy_version_union_scoped() {
    let policy = create_package_version_policy(["@scope/pkg@1.0.0 || 1.0.1"]).unwrap();
    assert_eq!(
        policy.matches("@scope/pkg"),
        PolicyMatch::ExactVersions(vec!["1.0.0".to_string(), "1.0.1".to_string()]),
    );
}

#[test]
fn create_policy_version_union_handles_whitespace() {
    let policy = create_package_version_policy(["pkg@1.0.0||1.0.1  ||  1.0.2"]).unwrap();
    assert_eq!(
        policy.matches("pkg"),
        PolicyMatch::ExactVersions(vec![
            "1.0.0".to_string(),
            "1.0.1".to_string(),
            "1.0.2".to_string(),
        ]),
    );
}

#[test]
fn merge_combines_versions_of_the_same_package_sorted() {
    let merged = merge_package_version_specs(["foo@2.0.0", "foo@1.0.0"]).unwrap();
    assert_eq!(merged, vec!["foo@1.0.0 || 2.0.0".to_string()]);
}

#[test]
fn merge_deduplicates_repeated_versions() {
    let merged = merge_package_version_specs(["foo@1.0.0", "foo@1.0.0"]).unwrap();
    assert_eq!(merged, vec!["foo@1.0.0".to_string()]);
}

#[test]
fn merge_keeps_different_packages_in_first_seen_order() {
    let merged = merge_package_version_specs(["zoo@1.0.0", "abc@2.0.0"]).unwrap();
    assert_eq!(merged, vec!["zoo@1.0.0".to_string(), "abc@2.0.0".to_string()]);
}

#[test]
fn merge_bare_name_absorbs_version_specific_entries() {
    let merged = merge_package_version_specs(["foo@1.0.0", "foo"]).unwrap();
    assert_eq!(merged, vec!["foo".to_string()]);
}

#[test]
fn merge_handles_union_and_separate_entries_for_the_same_package() {
    let merged = merge_package_version_specs(["foo@1.0.0 || 2.0.0", "foo@1.5.0"]).unwrap();
    assert_eq!(merged, vec!["foo@1.0.0 || 1.5.0 || 2.0.0".to_string()]);
}

#[test]
fn prune_keeps_a_resolved_prerelease_with_build_metadata() {
    let specs = ["fixture@1.2.0-rc.1+build.7".to_string()];
    let resolved = [("fixture".to_string(), ["1.2.0-rc.1".to_string()].into())].into();
    assert_eq!(crate::drop_unresolved_package_version_specs(&specs, &resolved), specs);
}

#[test]
fn merge_deduplicates_build_metadata_within_and_across_rules() {
    let merged =
        merge_package_version_specs(["fixture@1.0.0+a || 1.0.0+b", "fixture@1.0.0"]).unwrap();
    assert_eq!(merged, ["fixture@1.0.0"]);
}

#[test]
fn policy_matches_prerelease_versions_without_build_metadata() {
    let policy = create_package_version_policy(["fixture@2.0.0-rc.1+ci.4"]).unwrap();
    assert_eq!(policy.matches("fixture"), PolicyMatch::ExactVersions(vec!["2.0.0-rc.1".into()]));
}

#[test]
fn prune_matches_resolved_versions_that_retain_metadata() {
    let specs = ["fixture@1.0.0+requested".to_string(), "fixture@2.0.0".to_string()];
    let resolved = [(
        "fixture".to_string(),
        ["1.0.0+registry".to_string(), "2.0.0+invalid!".to_string()].into(),
    )]
    .into();
    assert_eq!(crate::drop_unresolved_package_version_specs(&specs, &resolved), specs[..1]);
}

#[test]
fn policy_compares_metadata_on_both_sides_and_keeps_prereleases_distinct() {
    let policy = create_package_version_policy(["fixture@1.0.0-rc.1+requested"]).unwrap();
    assert!(policy.matches_version("fixture", "1.0.0-rc.1+registry"));
    assert!(!policy.matches_version("fixture", "1.0.0+registry"));
    assert!(!policy.matches_version("fixture", "1.0.0-rc.1+invalid!"));
}

#[test]
fn negated_rule_removes_names_an_earlier_rule_matches() {
    let policy = create_package_version_policy(["myorg-*", "!myorg-risky"]).unwrap();
    assert_eq!(policy.matches("myorg-a"), PolicyMatch::AnyVersion);
    assert_eq!(policy.matches("myorg-risky"), PolicyMatch::No);
    assert_eq!(policy.matches("fresh-pkg"), PolicyMatch::No);
    assert!(!policy.covers_every_version("fresh-pkg"));
    assert!(!policy.covers_every_version("myorg-risky"));
    assert!(!policy.matches_version("myorg-risky", "1.0.0"));
}

#[test]
fn negated_scoped_rule_compiles() {
    let policy = create_package_version_policy(["@myorg/*", "!@myorg/risky"]).unwrap();
    assert_eq!(policy.matches("@myorg/a"), PolicyMatch::AnyVersion);
    assert_eq!(policy.matches("@myorg/risky"), PolicyMatch::No);
    assert_eq!(policy.matches("lodash"), PolicyMatch::No);
}

#[test]
fn negation_only_rules_match_every_other_name() {
    let policy = create_package_version_policy(["!fresh-pkg"]).unwrap();
    assert_eq!(policy.matches("fresh-pkg"), PolicyMatch::No);
    assert_eq!(policy.matches("lodash"), PolicyMatch::AnyVersion);

    let policy = create_package_version_policy(["!a", "!b"]).unwrap();
    assert_eq!(policy.matches("a"), PolicyMatch::No);
    assert_eq!(policy.matches("b"), PolicyMatch::No);
    assert_eq!(policy.matches("c"), PolicyMatch::AnyVersion);
    assert!(policy.covers_every_version("c"));
}

#[test]
fn negated_rule_wins_in_any_position() {
    for rules in [["!myorg-risky", "myorg-*"], ["myorg-*", "!myorg-risky"]] {
        let policy = create_package_version_policy(rules).unwrap();
        assert_eq!(policy.matches("myorg-a"), PolicyMatch::AnyVersion);
        assert_eq!(policy.matches("myorg-risky"), PolicyMatch::No);
        assert_eq!(policy.matches("fresh-pkg"), PolicyMatch::No);
    }
}

#[test]
fn versioned_rule_applies_despite_a_negated_rule() {
    for rules in [["lodash@4.17.21", "!lodash"], ["!lodash", "lodash@4.17.21"]] {
        let policy = create_package_version_policy(rules).unwrap();
        assert_eq!(policy.matches("lodash"), PolicyMatch::ExactVersions(vec!["4.17.21".into()]));
        assert!(policy.matches_version("lodash", "4.17.21"));
        assert!(!policy.matches_version("lodash", "4.17.20"));
        assert_eq!(policy.matches("react"), PolicyMatch::AnyVersion);
    }
}

#[test]
fn crate_rule_does_not_narrow_a_negation_only_list() {
    let policy = create_package_version_policy(["!fresh-pkg", "crate:ripgrep"]).unwrap();
    assert_eq!(policy.matches("lodash"), PolicyMatch::AnyVersion);
    assert_eq!(policy.matches("fresh-pkg"), PolicyMatch::No);
}

#[test]
fn negated_versioned_rule_errors() {
    let err =
        create_package_version_policy(["lodash", "!lodash@4.17.21"]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::NegatedVersionRule { .. }), "got: {err:?}");
}

#[test]
fn rules_appended_after_a_leading_negation_add_to_it() {
    let policy = create_package_version_policy(["!webpack", "lodash@4.17.22"]).unwrap();
    assert_eq!(policy.matches("react"), PolicyMatch::AnyVersion);
    assert_eq!(policy.matches("webpack"), PolicyMatch::No);
    assert_eq!(policy.matches("lodash"), PolicyMatch::AnyVersion);
}

#[test]
fn negated_scoped_rule_survives_merge_and_expansion() {
    let rules = ["@myorg/*", "!@myorg/risky"];
    assert_eq!(merge_package_version_specs(rules).unwrap(), rules);
    let expanded = expand_package_version_exclusions(rules).unwrap();
    assert_eq!(expanded, rules.map(str::to_string).into());

    let err =
        merge_package_version_specs(["!@myorg/risky@1.0.0 || oops"]).expect_err("must reject");
    assert!(matches!(err, VersionPolicyError::InvalidVersionUnion { .. }), "got: {err:?}");
}

#[test]
fn merging_keeps_versions_exempt_beside_negated_rules() {
    for (rules, name) in [
        (["lodash@1.0.0", "!lodash", "lodash@2.0.0"], "lodash"),
        (["@myorg/risky", "!@myorg/*", "@myorg/risky@2.0.0"], "@myorg/risky"),
    ] {
        let merged = merge_package_version_specs(rules).unwrap();
        let policy = create_package_version_policy(&merged).unwrap();
        assert!(policy.matches_version(name, "2.0.0"), "{merged:?}");
        assert!(!policy.matches_version(name, "3.0.0"), "{merged:?}");
    }
}

#[test]
fn pruning_beside_a_negated_rule_exempts_no_new_package() {
    let specs = ["unused", "gone@1.0.0", "!risky"].map(str::to_string);
    let pruned = crate::drop_unresolved_package_version_specs(&specs, &[].into());
    assert_eq!(pruned, ["unused", "!risky"]);
    let policy = create_package_version_policy(&pruned).unwrap();
    assert_eq!(policy.matches("react"), PolicyMatch::No);
}

#[test]
fn pruning_drops_unused_names_while_another_name_or_pattern_stays() {
    for kept in ["used", "use?"] {
        let specs = [kept, "unused", "!risky"].map(str::to_string);
        let resolved = [("used".to_string(), ["1.0.0".to_string()].into())].into();
        let pruned = crate::drop_unresolved_package_version_specs(&specs, &resolved);
        assert_eq!(pruned, [kept, "!risky"]);
    }
}

#[test]
fn unused_specs_leave_out_the_last_name_beside_a_negated_entry() {
    let unused = |specs: &[&str]| -> Vec<String> {
        let specs: Vec<String> = specs
            .iter()
            .map(ToString::to_string)
            .collect();
        crate::unused_package_version_specs(&specs, &[].into()).map(ToString::to_string).collect()
    };
    assert_eq!(unused(&["foo", "bar@1.0.0", "!risky"]), ["bar@1.0.0"]);
    assert_eq!(unused(&["foo", "keep-*", "!risky"]), ["foo"]);
}
