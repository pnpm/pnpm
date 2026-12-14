use crate::{
    OverrideDependencyType,
    PackageSelector,
    ParseOverridesError,
    VersionOverride,
    create_overrides_map_from_parsed,
    parse_overrides,
    parse_overrides_iter,
    parse_pkg_and_parent_selector,
};
use pnpm_catalogs_types::{
    Catalog,
    Catalogs,
};
use std::collections::HashMap;

fn vo(
    selector: &str,
    new_bare: &str,
    parent: Option<PackageSelector>,
    target: PackageSelector,
) -> VersionOverride {
    VersionOverride {
        selector: selector.to_string(),
        parent_pkg: parent,
        target_pkg: target,
        new_bare_specifier: new_bare.to_string(),
        converge: false,
        expanded_lockfile_key: None,
    }
}

fn sel(name: &str, bare: Option<&str>) -> PackageSelector {
    PackageSelector {
        name: name.to_string(),
        bare_specifier: bare.map(str::to_owned),
        dep_type: None,
    }
}

fn sel_typed(name: &str, bare: Option<&str>, dep_type: OverrideDependencyType) -> PackageSelector {
    PackageSelector {
        name: name.to_string(),
        bare_specifier: bare.map(str::to_owned),
        dep_type: Some(dep_type),
    }
}

/// `HashMap` iteration order is unspecified, so when comparing
/// multi-entry outputs we sort by `selector` on both sides.
fn sorted(mut overrides: Vec<VersionOverride>) -> Vec<VersionOverride> {
    overrides.sort_by(|lhs, rhs| lhs.selector.cmp(&rhs.selector));
    overrides
}

#[test]
fn parses_bare_name_override() {
    let input = HashMap::from([("foo".to_string(), "1".to_string())]);
    let out = parse_overrides(&input, &Catalogs::new()).unwrap();
    assert_eq!(out, vec![vo("foo", "1", None, sel("foo", None))]);
}

#[test]
fn parses_name_at_version_override() {
    let input = HashMap::from([("foo@2".to_string(), "1".to_string())]);
    let out = parse_overrides(&input, &Catalogs::new()).unwrap();
    assert_eq!(out, vec![vo("foo@2", "1", None, sel("foo", Some("2")))]);
}

#[test]
fn parses_range_operators_in_target() {
    let input = HashMap::from([
        ("foo@>2".to_string(), "1".to_string()),
        ("foo@3 || >=2".to_string(), "1".to_string()),
    ]);
    let out = sorted(parse_overrides(&input, &Catalogs::new()).unwrap());
    assert_eq!(
        out,
        sorted(vec![
            vo("foo@>2", "1", None, sel("foo", Some(">2"))),
            vo("foo@3 || >=2", "1", None, sel("foo", Some("3 || >=2"))),
        ]),
    );
}

#[test]
fn parses_parent_child_selectors() {
    let input = HashMap::from([
        ("bar>foo".to_string(), "2".to_string()),
        ("bar@1>foo".to_string(), "2".to_string()),
        ("bar>foo@1".to_string(), "2".to_string()),
        ("bar@1>foo@1".to_string(), "2".to_string()),
    ]);
    let out = sorted(parse_overrides(&input, &Catalogs::new()).unwrap());
    assert_eq!(
        out,
        sorted(vec![
            vo("bar>foo", "2", Some(sel("bar", None)), sel("foo", None)),
            vo("bar@1>foo", "2", Some(sel("bar", Some("1"))), sel("foo", None)),
            vo("bar>foo@1", "2", Some(sel("bar", None)), sel("foo", Some("1"))),
            vo("bar@1>foo@1", "2", Some(sel("bar", Some("1"))), sel("foo", Some("1"))),
        ]),
    );
}

#[test]
fn range_operator_on_parent_does_not_split() {
    // Without the `[^ |@]>` constraint, `foo@>2>bar@>2` would split
    // at the first `>` (inside the `>2` range). Mirrors upstream's
    // exact disambiguation.
    let input = HashMap::from([
        ("foo@>2>bar@>2".to_string(), "1".to_string()),
        ("foo@3 || >=2>bar@3 || >=2".to_string(), "1".to_string()),
    ]);
    let out = sorted(parse_overrides(&input, &Catalogs::new()).unwrap());
    assert_eq!(
        out,
        sorted(vec![
            vo("foo@>2>bar@>2", "1", Some(sel("foo", Some(">2"))), sel("bar", Some(">2"))),
            vo(
                "foo@3 || >=2>bar@3 || >=2",
                "1",
                Some(sel("foo", Some("3 || >=2"))),
                sel("bar", Some("3 || >=2")),
            ),
        ]),
    );
}

#[test]
fn rejects_a_second_parent_delimiter_before_resolving_the_value() {
    for value in ["-", "catalog:"] {
        let input = HashMap::from([("outer>middle@^2>leaf".to_string(), value.to_string())]);
        assert_eq!(
            parse_overrides(&input, &Catalogs::new()).unwrap_err(),
            ParseOverridesError::InvalidSelector { selector: "middle@^2>leaf".to_string() },
        );
    }
}

#[test]
fn rejects_invalid_selector() {
    let input = HashMap::from([("%".to_string(), "2".to_string())]);
    assert_eq!(
        parse_overrides(&input, &Catalogs::new()).unwrap_err(),
        ParseOverridesError::InvalidSelector { selector: "%".to_string() },
    );
}

#[test]
fn rejects_a_dependency_reference_value() {
    let input = HashMap::from([("foo".to_string(), "$foo".to_string())]);
    assert_eq!(
        parse_overrides(&input, &Catalogs::new()).unwrap_err(),
        ParseOverridesError::VersionReference {
            selector: "foo".to_string(),
            value: "$foo".to_string(),
        },
    );
}

#[test]
fn rejects_invalid_selector_with_whitespace() {
    // `foo > bar`: the regex requires the byte before `>` to be
    // non-space, so the parser sees no parent>child split and falls
    // through to `parse_pkg_selector("foo > bar")`, which fails
    // because `parse_wanted_dependency` doesn't validate the alias.
    let input = HashMap::from([("foo > bar".to_string(), "2".to_string())]);
    assert_eq!(
        parse_overrides(&input, &Catalogs::new()).unwrap_err(),
        ParseOverridesError::InvalidSelector { selector: "foo > bar".to_string() },
    );
}

#[test]
fn parse_pkg_and_parent_selector_lone_target() {
    assert_eq!(parse_pkg_and_parent_selector("foo").unwrap(), (None, sel("foo", None)));
}

#[test]
fn parse_pkg_and_parent_selector_trims_whitespace() {
    assert_eq!(
        parse_pkg_and_parent_selector("  minimist  ").unwrap(),
        (None, sel("minimist", None)),
    );
    assert_eq!(
        parse_pkg_and_parent_selector("  bar@1>foo@2  ").unwrap(),
        (Some(sel("bar", Some("1"))), sel("foo", Some("2"))),
    );
}

#[test]
fn trims_leading_and_trailing_whitespace_on_selectors() {
    let input = HashMap::from([
        ("minimist ".to_string(), "1.2.6".to_string()),
        ("  minimist@^1.2.6  ".to_string(), "1.2.6".to_string()),
        ("  bar>foo  ".to_string(), "2".to_string()),
        ("  bar@1>foo@2  ".to_string(), "2".to_string()),
        ("  foo@  ".to_string(), "1.2.3".to_string()),
    ]);
    let out = sorted(parse_overrides(&input, &Catalogs::new()).unwrap());
    let expected = sorted(vec![
        vo("bar>foo", "2", Some(sel("bar", None)), sel("foo", None)),
        vo("bar@1>foo@2", "2", Some(sel("bar", Some("1"))), sel("foo", Some("2"))),
        VersionOverride {
            selector: "foo@".to_string(),
            parent_pkg: None,
            target_pkg: sel("foo", Some("")),
            new_bare_specifier: "1.2.3".to_string(),
            converge: true,
            expanded_lockfile_key: None,
        },
        vo("minimist", "1.2.6", None, sel("minimist", None)),
        vo("minimist@^1.2.6", "1.2.6", None, sel("minimist", Some("^1.2.6"))),
    ]);
    assert_eq!(out, expected);
}

#[test]
fn parse_pkg_and_parent_selector_parent_child() {
    assert_eq!(
        parse_pkg_and_parent_selector("bar@1>foo@2").unwrap(),
        (Some(sel("bar", Some("1"))), sel("foo", Some("2"))),
    );
}

#[test]
fn catalog_protocol_with_missing_entry_errors() {
    let input = HashMap::from([("foo".to_string(), "catalog:default".to_string())]);
    let err = parse_overrides(&input, &Catalogs::new()).unwrap_err();
    let ParseOverridesError::CatalogInOverrides { message } = err else {
        panic!("expected CatalogInOverrides, got {err:?}");
    };
    assert!(
        message.contains("foo") && message.contains("default"),
        "message should mention target and catalog name, got: {message}",
    );
}

#[test]
fn catalog_protocol_resolves_to_catalog_specifier() {
    let mut catalogs = Catalogs::new();
    let mut default = Catalog::new();
    default.insert("foo".to_string(), "^1.2.3".to_string());
    catalogs.insert("default".to_string(), default);

    let input = HashMap::from([("foo".to_string(), "catalog:".to_string())]);
    let out = parse_overrides(&input, &catalogs).unwrap();
    assert_eq!(out, vec![vo("foo", "^1.2.3", None, sel("foo", None))]);
}

#[test]
fn catalog_protocol_with_named_catalog_resolves() {
    let mut catalogs = Catalogs::new();
    let mut shared = Catalog::new();
    shared.insert("bar".to_string(), "2.0.0".to_string());
    catalogs.insert("shared".to_string(), shared);

    let input = HashMap::from([("bar".to_string(), "catalog:shared".to_string())]);
    let out = parse_overrides(&input, &catalogs).unwrap();
    assert_eq!(out, vec![vo("bar", "2.0.0", None, sel("bar", None))]);
}

#[test]
fn parses_convergence_override() {
    for (selector, version, name) in
        [("foo@", "1.2.3", "foo"), ("@scope/foo@", "2.0.0-beta.1", "@scope/foo")]
    {
        let input = HashMap::from([(selector.to_string(), version.to_string())]);
        let out = parse_overrides(&input, &Catalogs::new()).unwrap();
        let expected =
            VersionOverride { converge: true, ..vo(selector, version, None, sel(name, Some(""))) };
        assert_eq!(out, vec![expected]);
    }
}

#[test]
fn resolves_catalog_value_of_convergence_override() {
    let mut catalogs = Catalogs::new();
    let mut default = Catalog::new();
    default.insert("foo".to_string(), "1.2.3".to_string());
    catalogs.insert("default".to_string(), default);

    let input = HashMap::from([("foo@".to_string(), "catalog:".to_string())]);
    let out = parse_overrides(&input, &catalogs).unwrap();
    let expected =
        VersionOverride { converge: true, ..vo("foo@", "1.2.3", None, sel("foo", Some(""))) };
    assert_eq!(out, vec![expected]);
}

#[test]
fn rejects_non_exact_convergence_override_values() {
    for value in ["^1.2.3", "latest", "-", "link:../foo", "npm:bar@1.2.3"] {
        let input = HashMap::from([("foo@".to_string(), value.to_string())]);
        let message = parse_overrides(&input, &Catalogs::new()).unwrap_err().to_string();
        eprintln!("MESSAGE:\n{message}\n");
        assert_eq!(
            message,
            format!(
                r#"The value of the convergence override "foo@" must be an exact version, but got "{value}""#
            ),
        );
    }
}

#[test]
fn rejects_empty_range_in_parent_child_selector() {
    let input = HashMap::from([("bar>foo@".to_string(), "1.2.3".to_string())]);
    let message = parse_overrides(&input, &Catalogs::new()).unwrap_err().to_string();
    eprintln!("MESSAGE:\n{message}\n");
    assert_eq!(
        message,
        r#"Cannot use an empty range in the "bar>foo@" selector: convergence overrides ("pkg@") cannot be combined with parent>child selectors"#,
    );
}

#[test]
fn create_overrides_map_returns_resolved_specifiers() {
    let mut catalogs = Catalogs::new();
    let mut default = Catalog::new();
    default.insert("foo".to_string(), "^1.2.3".to_string());
    catalogs.insert("default".to_string(), default);

    let input = HashMap::from([
        ("foo".to_string(), "catalog:".to_string()),
        ("bar".to_string(), "2.0.0".to_string()),
    ]);
    let parsed = parse_overrides(&input, &catalogs).unwrap();
    let map = create_overrides_map_from_parsed(&parsed);
    assert_eq!(map.get("foo").map(String::as_str), Some("^1.2.3"));
    assert_eq!(map.get("bar").map(String::as_str), Some("2.0.0"));
}

#[test]
fn parses_dependency_type_pseudo_selectors_and_globs() {
    let input = HashMap::from([
        ("foo:prod".to_string(), "1.0.0".to_string()),
        ("bar@^2:optional".to_string(), "2.1.0".to_string()),
        ("@esbuild/*:optional".to_string(), "-".to_string()),
        ("@babel/*:peer".to_string(), "*".to_string()),
        ("button@2>react@16:peer".to_string(), "16 || 17".to_string()),
        ("@mui/*>react:peer".to_string(), "18.0.0".to_string()),
    ]);
    let out = sorted(parse_overrides(&input, &Catalogs::new()).unwrap());
    assert_eq!(
        out,
        sorted(vec![
            vo("foo:prod", "1.0.0", None, sel_typed("foo", None, OverrideDependencyType::Prod)),
            vo(
                "bar@^2:optional",
                "2.1.0",
                None,
                sel_typed("bar", Some("^2"), OverrideDependencyType::Optional),
            ),
            vo(
                "@esbuild/*:optional",
                "-",
                None,
                sel_typed("@esbuild/*", None, OverrideDependencyType::Optional),
            ),
            vo(
                "@babel/*:peer",
                "*",
                None,
                sel_typed("@babel/*", None, OverrideDependencyType::Peer),
            ),
            vo(
                "button@2>react@16:peer",
                "16 || 17",
                Some(sel("button", Some("2"))),
                sel_typed("react", Some("16"), OverrideDependencyType::Peer),
            ),
            vo(
                "@mui/*>react:peer",
                "18.0.0",
                Some(sel("@mui/*", None)),
                sel_typed("react", None, OverrideDependencyType::Peer),
            ),
        ]),
    );
}

#[test]
fn rejects_unknown_or_misplaced_dependency_type_pseudo_selectors() {
    for selector in [
        "foo:unknown",
        "foo:dev",
        "foo@1:unknown",
        "foo:peer>bar",
        "foo@1:peer>bar",
        "foo@:peer",
        "*@",
    ] {
        let input = HashMap::from([(selector.to_string(), "1.0.0".to_string())]);
        assert!(
            matches!(
                parse_overrides(&input, &Catalogs::new()),
                Err(ParseOverridesError::InvalidSelector { .. }),
            ),
            "expected {selector:?} to be rejected as InvalidSelector",
        );
    }
}

fn catalogs_of(entries: &[(&str, &[(&str, &str)])]) -> Catalogs {
    entries
        .iter()
        .map(|(catalog_name, catalog)| {
            let catalog: Catalog = catalog
                .iter()
                .map(|(name, version)| ((*name).to_string(), (*version).to_string()))
                .collect();
            ((*catalog_name).to_string(), catalog)
        })
        .collect()
}

fn expanded(
    selector: &str,
    target: PackageSelector,
    new_bare: &str,
    lockfile_key: &str,
) -> VersionOverride {
    VersionOverride {
        expanded_lockfile_key: Some(lockfile_key.to_string()),
        ..vo(selector, new_bare, Some(sel("parent", Some("^1"))), target)
    }
}

#[test]
fn wildcard_target_with_catalog_value_expands_to_each_matching_catalog_entry() {
    let catalogs = catalogs_of(&[(
        "shared",
        &[("@scope/a", "1.0.0"), ("@scope/b", "^2.0.0"), ("@other/c", "3.0.0")],
    )]);
    let input =
        HashMap::from([("parent@^1>@scope/*:prod".to_string(), "catalog:shared".to_string())]);
    let out = parse_overrides(&input, &catalogs).unwrap();
    dbg!(&out);
    let typed = |name| sel_typed(name, None, OverrideDependencyType::Prod);
    assert_eq!(
        out,
        vec![
            expanded(
                "parent@^1>@scope/*:prod",
                typed("@scope/a"),
                "1.0.0",
                "parent@^1>@scope/a:prod"
            ),
            expanded(
                "parent@^1>@scope/*:prod",
                typed("@scope/b"),
                "^2.0.0",
                "parent@^1>@scope/b:prod",
            ),
        ],
    );
    assert!(out.iter().all(VersionOverride::has_wildcard_target));
    assert_eq!(
        create_overrides_map_from_parsed(&out),
        HashMap::from([
            ("parent@^1>@scope/a:prod".to_string(), "1.0.0".to_string()),
            ("parent@^1>@scope/b:prod".to_string(), "^2.0.0".to_string()),
        ]),
    );
}

#[test]
fn wildcard_target_with_default_catalog_value_reads_the_default_catalog() {
    let catalogs =
        catalogs_of(&[("default", &[("is-number", "6.0.0")]), ("other", &[("is-odd", "3.0.1")])]);
    let input = HashMap::from([("is-*".to_string(), "catalog:".to_string())]);
    let out = parse_overrides(&input, &catalogs).unwrap();
    dbg!(&out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].target_pkg, sel("is-number", None));
    assert_eq!(out[0].new_bare_specifier, "6.0.0");
    assert_eq!(out[0].selector, "is-*");
    assert_eq!(out[0].lockfile_key(), "is-number");
}

#[test]
fn wildcard_target_with_a_plain_value_is_not_expanded() {
    let input = HashMap::from([("is-odd>is-*".to_string(), "6.0.0".to_string())]);
    let out = parse_overrides(&input, &Catalogs::new()).unwrap();
    dbg!(&out);
    assert_eq!(out, vec![vo("is-odd>is-*", "6.0.0", Some(sel("is-odd", None)), sel("is-*", None))]);
}

#[test]
fn wildcard_target_with_catalog_value_errors_when_no_catalog_entry_matches() {
    let catalogs = catalogs_of(&[("default", &[("foo", "1.0.0")])]);
    for value in ["catalog:", "catalog:missing"] {
        let input = HashMap::from([("is-*".to_string(), value.to_string())]);
        let err = parse_overrides(&input, &catalogs).unwrap_err();
        let ParseOverridesError::CatalogInOverrides { message } = err else {
            panic!("expected CatalogInOverrides, got {err:?}");
        };
        assert!(message.contains("'is-*'"), "message should name the wildcard, got: {message}");
    }
}

#[test]
fn wildcard_convergence_override_with_catalog_value_is_rejected() {
    let catalogs = catalogs_of(&[("default", &[("is-number", "6.0.0")])]);
    let input = HashMap::from([("is-*@".to_string(), "catalog:".to_string())]);
    assert_eq!(
        parse_overrides(&input, &catalogs).unwrap_err(),
        ParseOverridesError::InvalidSelector { selector: "is-*@".to_string() },
    );
}

#[test]
fn rejects_an_override_that_competes_with_a_catalog_wildcard_expansion() {
    let catalogs = catalogs_of(&[
        ("default", &[("is-even", "1.0.0"), ("is-number", "6.0.0")]),
        ("other", &[("is-number", "7.0.0")]),
    ]);
    for other in
        ["is-odd>is-number", "is-odd>is-number:prod", "is-odd>*-number", "is-odd>is-*:prod"]
    {
        let input = [
            ("is-odd>is-*".to_string(), "catalog:".to_string()),
            (other.to_string(), "catalog:other".to_string()),
        ];
        let err = parse_overrides_iter(
            input
                .iter()
                .map(|(key, value)| (key, value)),
            &catalogs,
        )
        .unwrap_err();
        let ParseOverridesError::OverlappingCatalogWildcard { name, .. } = &err else {
            panic!("expected OverlappingCatalogWildcard for {other}, got {err:?}");
        };
        assert_eq!(name, "is-number", "{other}");
    }
}

#[test]
fn accepts_overrides_that_cannot_compete_with_a_catalog_wildcard_expansion() {
    let catalogs = catalogs_of(&[("default", &[("is-number", "6.0.0")])]);
    for other in ["is-even>is-number", "is-number", "*>is-number", "is-odd>is-even"] {
        let input = [
            ("is-odd>is-*".to_string(), "catalog:".to_string()),
            (other.to_string(), "7.0.0".to_string()),
        ];
        let out = parse_overrides_iter(
            input
                .iter()
                .map(|(key, value)| (key, value)),
            &catalogs,
        );
        assert!(out.is_ok(), "{other}: {out:?}");
    }
}

#[test]
fn wildcard_expansion_skips_catalog_keys_that_are_not_exact_target_names() {
    let catalogs = catalogs_of(&[(
        "default",
        &[
            ("is-n*", "1.0.0"),
            ("is-n?", "1.0.0"),
            ("is-a>is-b", "1.0.0"),
            ("is-b@1", "1.0.0"),
            ("is-c:prod", "1.0.0"),
            (" is-d", "1.0.0"),
            ("is-number", "6.0.0"),
        ],
    )]);
    let input = HashMap::from([("is-*".to_string(), "catalog:".to_string())]);
    let out = parse_overrides(&input, &catalogs).unwrap();
    dbg!(&out);
    assert_eq!(
        out.iter()
            .map(|entry| entry.target_pkg.name.as_str())
            .collect::<Vec<_>>(),
        ["is-number"],
    );
}

#[test]
fn wildcard_parents_compete_only_when_their_patterns_can_overlap() {
    let catalogs = catalogs_of(&[("default", &[("is-number", "6.0.0")])]);
    let parse_with = |other: &str| {
        let input = [
            ("@frontend/*>is-*".to_string(), "catalog:".to_string()),
            (other.to_string(), "7.0.0".to_string()),
        ];
        parse_overrides_iter(
            input
                .iter()
                .map(|(key, value)| (key, value)),
            &catalogs,
        )
    };
    for separate in ["@backend/*>is-number", "backend-*>is-number"] {
        assert!(parse_with(separate).is_ok(), "{separate}");
    }
    for overlapping in ["@frontend/a*>is-number", "*>is-number", "@*/app>is-number"] {
        assert!(
            matches!(
                parse_with(overlapping),
                Err(ParseOverridesError::OverlappingCatalogWildcard { .. }),
            ),
            "{overlapping}",
        );
    }
}

#[test]
fn rejects_catalog_wildcards_whose_keys_differ_only_in_whitespace() {
    let catalogs = catalogs_of(&[
        ("default", &[("is-number", "6.0.0")]),
        ("other", &[("is-number", "7.0.0")]),
    ]);
    let input = [
        ("is-*".to_string(), "catalog:".to_string()),
        (" is-* ".to_string(), "catalog:other".to_string()),
    ];
    let err = parse_overrides_iter(
        input
            .iter()
            .map(|(key, value)| (key, value)),
        &catalogs,
    )
    .unwrap_err();
    assert!(matches!(err, ParseOverridesError::OverlappingCatalogWildcard { .. }), "{err:?}");
}

#[test]
fn rejects_a_catalog_wildcard_whose_selector_another_key_repeats() {
    let catalogs =
        catalogs_of(&[("default", &[("lib-a", "1.0.0")]), ("other", &[("lib-b", "2.0.0")])]);
    let input = [
        ("lib-*".to_string(), "catalog:".to_string()),
        (" lib-* ".to_string(), "catalog:other".to_string()),
    ];
    let err = parse_overrides_iter(
        input
            .iter()
            .map(|(key, value)| (key, value)),
        &catalogs,
    )
    .unwrap_err();
    assert!(matches!(err, ParseOverridesError::OverlappingCatalogWildcard { .. }), "{err:?}");
}
