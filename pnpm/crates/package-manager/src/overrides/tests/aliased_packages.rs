use super::{
    dep_spec,
    manifest_from_value,
    parsed,
};
use crate::overrides::VersionsOverrider;
use pnpm_catalogs_types::Catalogs;
use pnpm_package_manifest::DependencyGroup;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::Path,
};

/// The specifier `overrides` leave on `foo-cjs` declared as `declared` by
/// the dependency `parent@1.0.0`. `None` when the dependency is removed.
fn overridden_alias(overrides: &[(&str, &str)], declared: &str) -> Option<String> {
    let overrider = VersionsOverrider::new(&parsed(overrides), Path::new("/workspace"));
    let mut manifest = manifest_from_value(json!({
        "name": "parent",
        "version": "1.0.0",
        "dependencies": { "foo-cjs": declared },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace/node_modules/parent")));
    dep_spec(&manifest, "dependencies", "foo-cjs").map(str::to_string)
}

#[test]
fn override_matches_the_package_an_alias_points_to() {
    let cases = [
        ("foo", "2.0.0", "npm:foo@^1.0.0", Some("npm:foo@2.0.0")),
        ("foo", "next", "npm:foo@^1.0.0", Some("npm:foo@next")),
        ("foo", "2.0.0", "npm:foo", Some("npm:foo@2.0.0")),
        ("foo@<1.5.0", ">=1.5.0", "npm:foo@^1.0.0", Some("npm:foo@>=1.5.0")),
        ("foo@<1.5.0", ">=1.5.0", "npm:foo@^2.0.0", Some("npm:foo@^2.0.0")),
        ("foo@<1.5.0", ">=1.5.0", "npm:foo", Some("npm:foo")),
        ("parent>foo", "2.0.0", "npm:foo@^1.0.0", Some("npm:foo@2.0.0")),
        ("other>foo", "2.0.0", "npm:foo@^1.0.0", Some("npm:foo@^1.0.0")),
        ("@scope/*", "2.0.0", "npm:@scope/foo@^1.0.0", Some("npm:@scope/foo@2.0.0")),
        ("foo", "-", "npm:foo@^1.0.0", None),
        ("bar", "2.0.0", "npm:foo@^1.0.0", Some("npm:foo@^1.0.0")),
        ("foo", "2.0.0", "workspace:foo@*", Some("npm:foo@2.0.0")),
        ("foo", "workspace:^", "workspace:foo@*", Some("workspace:foo@^")),
        ("foo", "2.0.0", "workspace:*", Some("workspace:*")),
        ("foo@^1.0.0", "2.0.0", "workspace:foo@^", Some("npm:foo@2.0.0")),
        ("foo@^1.0.0", "2.0.0", "workspace:foo@~", Some("npm:foo@2.0.0")),
        ("foo@^1.0.0", "2.0.0", "workspace:foo@^3.0.0", Some("workspace:foo@^3.0.0")),
        ("C*", "2.0.0", r"workspace:C:\pkgs\foo@bar", Some(r"workspace:C:\pkgs\foo@bar")),
    ];
    for (selector, value, declared, expected) in cases {
        eprintln!("override {selector}: {value} on foo-cjs: {declared}");
        assert_eq!(overridden_alias(&[(selector, value)], declared).as_deref(), expected);
    }
}

#[test]
fn override_naming_the_alias_wins_over_one_naming_the_aliased_package() {
    assert_eq!(
        overridden_alias(&[("foo", "2.0.0"), ("foo-cjs", "npm:foo@1.9.0")], "npm:foo@^1.0.0")
            .as_deref(),
        Some("npm:foo@1.9.0"),
    );
    assert_eq!(
        overridden_alias(
            &[("parent>foo", "2.0.0"), ("foo-cjs", "npm:foo@1.9.0")],
            "npm:foo@^1.0.0"
        )
        .as_deref(),
        Some("npm:foo@1.9.0"),
    );
}

#[test]
fn override_value_that_names_another_source_replaces_the_alias() {
    let cases = [
        ("npm:bar@^3.0.0", "npm:bar@^3.0.0"),
        ("workspace:*", "workspace:foo@*"),
        ("workspace:bar@*", "workspace:bar@*"),
        ("link:/forks/foo", "link:/forks/foo"),
        ("github:example/foo", "github:example/foo"),
    ];
    for (value, expected) in cases {
        eprintln!("override foo: {value}");
        assert_eq!(
            overridden_alias(&[("foo", value)], "npm:foo@^1.0.0").as_deref(),
            Some(expected),
        );
    }
}

#[test]
fn override_matched_through_an_alias_is_recorded_as_applied() {
    let overrider = VersionsOverrider::new(&parsed(&[("foo", "2.0.0")]), Path::new("/workspace"));
    let mut manifest = manifest_from_value(json!({
        "name": "parent",
        "version": "1.0.0",
        "dependencies": { "foo-cjs": "npm:foo@^1.0.0" },
    }));
    overrider.apply(&mut manifest, None);

    assert!(overrider.applied_selectors().contains("foo"));
}

#[test]
fn override_matches_the_package_a_catalog_entry_aliases() {
    let mut catalogs = Catalogs::new();
    catalogs.insert(
        "default".to_string(),
        BTreeMap::from([("foo-cjs".to_string(), "npm:foo@^1.0.0".to_string())]),
    );
    let overrider = VersionsOverrider::new(&parsed(&[("foo", "2.0.0")]), Path::new("/workspace"))
        .with_catalogs(&catalogs);
    let mut manifest = manifest_from_value(json!({
        "name": "app",
        "version": "1.0.0",
        "dependencies": { "foo-cjs": "catalog:" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "dependencies", "foo-cjs"), Some("npm:foo@2.0.0"));
}

#[test]
fn peer_override_matches_the_package_an_aliased_peer_points_to() {
    let overrider =
        VersionsOverrider::new(&parsed(&[("parent>foo:peer", "2.0.0")]), Path::new("/workspace"));
    let mut manifest = manifest_from_value(json!({
        "name": "parent",
        "version": "1.0.0",
        "peerDependencies": { "foo-cjs": "npm:foo@^1.0.0" },
    }));
    overrider.apply(&mut manifest, None);

    assert_eq!(dep_spec(&manifest, "peerDependencies", "foo-cjs"), Some("npm:foo@2.0.0"));
}

#[test]
fn missing_manifest_attributes_an_aliased_specifier_to_the_override_that_writes_it() {
    let could_have_written = |value, name, specifier| {
        VersionsOverrider::new(&parsed(&[("foo", value)]), Path::new("/workspace"))
            .could_have_written(DependencyGroup::Prod, name, specifier, Path::new("/workspace"))
    };

    assert!(could_have_written("2.0.0", "foo-cjs", "npm:foo@2.0.0"));
    assert!(!could_have_written("2.0.0", "foo-cjs", "npm:foo@1.0.0"));
    assert!(!could_have_written("2.0.0", "foo-cjs", "npm:bar@2.0.0"));
    assert!(!could_have_written("2.0.0", "foo-cjs", "2.0.0"));
    assert!(could_have_written("workspace:*", "foo-cjs", "workspace:foo@*"));
    assert!(!could_have_written("workspace:*", "foo-cjs", "workspace:*"));
    assert!(could_have_written("npm:bar@3.0.0", "foo-cjs", "npm:bar@3.0.0"));
    assert!(!could_have_written("npm:bar@3.0.0", "foo-cjs", "npm:bar@4.0.0"));
}

#[test]
fn missing_manifest_is_not_required_for_a_parent_rule_an_alias_named_rule_shadows() {
    let requires_manifest = |overrides: &[(&str, &str)]| {
        VersionsOverrider::new(&parsed(overrides), Path::new("/workspace"))
            .missing_dependency_requires_manifest(
                DependencyGroup::Prod,
                "foo-cjs",
                "npm:foo@1.9.0",
                Path::new("/workspace"),
                false,
            )
    };

    assert!(requires_manifest(&[("parent>foo", "3.0.0")]));
    assert!(!requires_manifest(&[("foo-cjs", "npm:foo@1.9.0"), ("parent>foo", "3.0.0")]));
}

#[test]
fn missing_manifest_is_required_when_a_parent_rule_can_replace_a_workspace_alias() {
    let overrider = VersionsOverrider::new(
        &parsed(&[("foo", "workspace:*"), ("parent>foo", "2.0.0")]),
        Path::new("/workspace"),
    );

    assert!(overrider.missing_dependency_requires_manifest(
        DependencyGroup::Prod,
        "foo-cjs",
        "workspace:foo@*",
        Path::new("/workspace"),
        false,
    ));
}

#[test]
fn missing_manifest_is_required_when_a_rule_matches_a_rewritten_alias() {
    let overrider = VersionsOverrider::new(&parsed(&[("bar", "4.0.0")]), Path::new("/workspace"));
    let requires_manifest = |rewritten| {
        overrider.missing_dependency_requires_manifest(
            DependencyGroup::Prod,
            "foo-cjs",
            "npm:bar@3.0.0",
            Path::new("/workspace"),
            rewritten,
        )
    };

    assert!(requires_manifest(true));
    assert!(!requires_manifest(false));
}

#[test]
fn peer_matched_through_an_alias_takes_a_range_or_another_workspace_package() {
    let cases = [
        ("workspace:^", "npm:foo@^1.0.0", false),
        ("workspace:foo-fork@*", "workspace:foo-fork@*", true),
        ("^2.0.0", "npm:foo@^2.0.0", true),
    ];
    for (value, expected, applied) in cases {
        eprintln!("override foo:peer: {value}");
        let overrider =
            VersionsOverrider::new(&parsed(&[("foo:peer", value)]), Path::new("/workspace"));
        let mut manifest = manifest_from_value(json!({
            "name": "parent",
            "version": "1.0.0",
            "peerDependencies": { "foo-cjs": "npm:foo@^1.0.0" },
        }));
        overrider.apply(&mut manifest, None);

        assert_eq!(dep_spec(&manifest, "peerDependencies", "foo-cjs"), Some(expected));
        assert_eq!(overrider.applied_selectors().contains("foo:peer"), applied);
    }
}
