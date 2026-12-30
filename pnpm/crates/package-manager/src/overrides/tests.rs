use super::VersionsOverrider;
use pnpm_catalogs_types::Catalogs;
use pnpm_config_parse_overrides::parse_overrides_iter;
use pnpm_package_manifest::PackageManifest;
use pnpm_workspace_projects_graph::{
    BaseProject,
    DependencyGroups,
    DependencyRewriter,
    GraphProject,
};
use serde_json::{
    Value,
    json,
};
use std::path::{
    Path,
    PathBuf,
};

mod aliased_packages;
mod applied_selectors;
mod catalog_references;
mod specificity;

fn parsed(map: &[(&str, &str)]) -> Vec<pnpm_config_parse_overrides::VersionOverride> {
    let owned: Vec<(String, String)> = map
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    parse_overrides_iter(
        owned
            .iter()
            .map(|(key, value)| (key, value)),
        &Catalogs::new(),
    )
    .expect("parse_overrides fixture")
}

/// Build an in-memory `PackageManifest` from a JSON value. The path
/// is a stub (the overrider reads `value()` / `value_mut()` only).
fn manifest_from_value(value: Value) -> PackageManifest {
    PackageManifest::from_value(PathBuf::from("package.json"), value)
}

fn dep_spec<'a>(manifest: &'a PackageManifest, group: &str, name: &str) -> Option<&'a str> {
    manifest
        .value()
        .get(group)?
        .get(name)?
        .as_str()
}

/// [`VersionsOverrider::override_for_undeclared_dependency`] for an edge
/// added to `/workspace/pkg`.
fn undeclared(overrider: &VersionsOverrider, name: &str, spec: &str) -> Option<String> {
    overrider.override_for_undeclared_dependency(name, spec, Path::new("/workspace/pkg"))
}

#[test]
fn generic_override_rewrites_dependencies_spec() {
    let overrides = parsed(&[("foo", "1.0.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "dependencies", "foo"), Some("1.0.0"));
}

#[test]
fn override_rewrites_optional_and_dev_dependencies() {
    let overrides = parsed(&[("foo", "1.0.0"), ("bar", "2.0.0"), ("baz", "3.0.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1" },
        "devDependencies": { "bar": "^0.1" },
        "optionalDependencies": { "baz": "^0.1" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "dependencies", "foo"), Some("1.0.0"));
    assert_eq!(dep_spec(&manifest, "devDependencies", "bar"), Some("2.0.0"));
    assert_eq!(dep_spec(&manifest, "optionalDependencies", "baz"), Some("3.0.0"));
}

#[test]
fn override_dash_deletes_dependency() {
    let overrides = parsed(&[("foo", "-")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1", "bar": "^1" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert!(
        manifest
            .value()
            .get("dependencies")
            .unwrap()
            .get("foo")
            .is_none(),
    );
    assert_eq!(dep_spec(&manifest, "dependencies", "bar"), Some("^1"));
}

#[test]
fn version_scoped_target_only_matches_intersecting_range() {
    let overrides = parsed(&[("foo@^1", "1.5.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut intersecting = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^1.2" },
    }));
    overrider.apply(&mut intersecting, Some(Path::new("/workspace")));
    assert_eq!(
        dep_spec(&intersecting, "dependencies", "foo"),
        Some("1.5.0"),
        "override fires when target range intersects the dep spec",
    );

    let mut non_intersecting = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^2" },
        "devDependencies": { "foo": "npm:bar@>=1.0.0 <2.0.0" },
    }));
    overrider.apply(&mut non_intersecting, Some(Path::new("/workspace")));
    assert_eq!(
        dep_spec(&non_intersecting, "dependencies", "foo"),
        Some("^2"),
        "override is dormant when ranges don't intersect",
    );
    assert_eq!(
        dep_spec(&non_intersecting, "devDependencies", "foo"),
        Some("npm:bar@>=1.0.0 <2.0.0"),
        "override does not match an npm alias with space-separated comparators",
    );
}

#[test]
fn parent_scoped_override_only_fires_on_matching_parent() {
    let overrides = parsed(&[("parent>foo", "9.9.9")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut not_parent = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^1" },
    }));
    overrider.apply(&mut not_parent, Some(Path::new("/workspace")));
    assert_eq!(
        dep_spec(&not_parent, "dependencies", "foo"),
        Some("^1"),
        "parent constraint blocks the override on non-matching manifest",
    );

    let mut is_parent = manifest_from_value(json!({
        "name": "parent",
        "version": "1.0.0",
        "dependencies": { "foo": "^1" },
    }));
    overrider.apply(&mut is_parent, Some(Path::new("/workspace")));
    assert_eq!(
        dep_spec(&is_parent, "dependencies", "foo"),
        Some("9.9.9"),
        "override fires when manifest name matches parentPkg",
    );
}

#[test]
fn parent_scoped_override_takes_precedence_over_generic() {
    let overrides = parsed(&[("parent>foo", "9.9.9"), ("foo", "1.0.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut parent = manifest_from_value(json!({
        "name": "parent",
        "version": "1.0.0",
        "dependencies": { "foo": "^1" },
    }));
    overrider.apply(&mut parent, Some(Path::new("/workspace")));
    assert_eq!(dep_spec(&parent, "dependencies", "foo"), Some("9.9.9"));

    let mut other = manifest_from_value(json!({
        "name": "other",
        "version": "1.0.0",
        "dependencies": { "foo": "^1" },
    }));
    overrider.apply(&mut other, Some(Path::new("/workspace")));
    assert_eq!(
        dep_spec(&other, "dependencies", "foo"),
        Some("1.0.0"),
        "non-matching parent falls back to generic",
    );
}

#[test]
fn link_protocol_override_absolute_path_written_verbatim() {
    let abs = if cfg!(windows) { r"C:\workspace\local-foo" } else { "/tmp/local-foo" };
    let spec = format!("link:{abs}");
    let overrides = parsed(&[("foo", &spec)]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    let rewritten = dep_spec(&manifest, "dependencies", "foo").unwrap();
    assert!(rewritten.starts_with("link:"));
    // Absolute paths are emitted with forward slashes on Windows, but the
    // absolute prefix is host-specific.
    let stripped = rewritten.strip_prefix("link:").unwrap();
    let normalized_abs = if cfg!(windows) { abs.replace('\\', "/") } else { abs.to_string() };
    assert_eq!(stripped, normalized_abs);
}

#[test]
fn link_protocol_override_relative_path_reanchored_against_pkg_dir() {
    let overrides = parsed(&[("foo", "link:./local-foo")]);
    let root_dir = PathBuf::from("/workspace");
    let overrider = VersionsOverrider::new(&overrides, &root_dir);

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1" },
    }));
    overrider.apply(&mut manifest, Some(&root_dir));

    let rewritten = dep_spec(&manifest, "dependencies", "foo").unwrap();
    assert_eq!(rewritten, "link:local-foo");
}

#[test]
fn file_protocol_override_rewrites_with_file_prefix() {
    let overrides = parsed(&[("foo", "file:./vendor/foo")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    let rewritten = dep_spec(&manifest, "dependencies", "foo").unwrap();
    assert!(rewritten.starts_with("file:"));
    assert!(rewritten.contains("vendor/foo"), "got {rewritten}");
}

#[test]
fn empty_overrides_leaves_manifest_untouched() {
    let overrides = parsed(&[]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1", "bar": "^1.0" },
        "devDependencies": { "baz": "^2.0" },
    }));
    let before = manifest.value().clone();
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));
    assert_eq!(manifest.value(), &before);
}

#[test]
fn override_for_missing_dep_does_not_add_entry() {
    let overrides = parsed(&[("foo", "1.0.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "bar": "^1" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert!(
        manifest
            .value()
            .get("dependencies")
            .unwrap()
            .get("foo")
            .is_none(),
    );
    assert_eq!(dep_spec(&manifest, "dependencies", "bar"), Some("^1"));
}

#[test]
fn override_with_valid_peer_range_rewrites_peer_dependencies() {
    let overrides = parsed(&[("ajv@>=7.0.0-alpha.0 <8.18.0", ">=8.18.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "schema-validator",
        "version": "1.0.0",
        "peerDependencies": { "ajv": "^8.12.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "peerDependencies", "ajv"), Some(">=8.18.0"));
    assert_eq!(dep_spec(&manifest, "dependencies", "ajv"), None);
}

#[test]
fn override_with_non_peer_range_leaves_peer_dependencies_unchanged_and_out_of_dependencies() {
    let overrides = parsed(&[("istanbul-reports", "npm:@zkochan/istanbul-reports")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "reporter-host",
        "version": "1.0.0",
        "peerDependencies": { "istanbul-reports": "^3.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "peerDependencies", "istanbul-reports"), Some("^3.0.0"));
    assert_eq!(dep_spec(&manifest, "dependencies", "istanbul-reports"), None);
}

#[test]
fn dash_override_deletes_the_peer_dependency() {
    let overrides = parsed(&[("unwanted-peer", "-")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "peerDependencies": { "unwanted-peer": "^1.0.0", "kept": "^2.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "peerDependencies", "unwanted-peer"), None);
    assert_eq!(dep_spec(&manifest, "peerDependencies", "kept"), Some("^2.0.0"));
}

#[test]
fn dash_override_deletes_optional_peer_metadata() {
    for selector in ["unwanted-peer", "my-app>unwanted-peer"] {
        let overrides = parsed(&[(selector, "-")]);
        let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));
        let mut manifest = manifest_from_value(json!({
            "name": "my-app",
            "version": "1.0.0",
            "peerDependencies": { "unwanted-peer": "^1.0.0", "kept": "^2.0.0" },
            "peerDependenciesMeta": {
                "unwanted-peer": { "optional": true },
                "kept": { "optional": true },
            },
        }));
        overrider.apply(&mut manifest, Some(Path::new("/workspace")));

        assert_eq!(dep_spec(&manifest, "peerDependencies", "unwanted-peer"), None);
        assert_eq!(dep_spec(&manifest, "peerDependencies", "kept"), Some("^2.0.0"));
        assert_eq!(
            manifest.value()["peerDependenciesMeta"],
            json!({ "kept": { "optional": true } }),
        );
    }
}

#[test]
fn a_version_override_supplies_a_range_for_an_implicit_optional_peer() {
    let overrides = parsed(&[("parent@1>debug", "4.4.3")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));
    let metadata = json!({
        "debug": { "optional": true },
        "other": { "optional": true },
    });
    for peers in [None, Some(Value::Null), Some(json!([]))] {
        let mut manifest = json!({
            "name": "parent",
            "version": "1.0.0",
            "peerDependenciesMeta": metadata,
        });
        if let Some(peers) = peers {
            manifest["peerDependencies"] = peers;
        }
        let updated = overrider.apply_to_arc(std::sync::Arc::new(manifest), None);

        dbg!(&updated);
        assert_eq!(updated["peerDependencies"], json!({ "debug": "4.4.3" }));
        assert_eq!(updated["peerDependenciesMeta"], metadata);
    }
}

#[test]
fn dash_override_deletes_an_optional_peer_declared_only_in_metadata() {
    for selector in ["unwanted-peer", "my-app>unwanted-peer"] {
        let overrides = parsed(&[(selector, "-")]);
        let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));
        let original = std::sync::Arc::new(json!({
            "name": "my-app",
            "version": "1.0.0",
            "peerDependenciesMeta": {
                "unwanted-peer": { "optional": true },
                "kept": { "optional": true },
            },
        }));
        let updated = overrider.apply_to_arc(original, None);

        assert_eq!(updated["peerDependenciesMeta"], json!({ "kept": { "optional": true } }));
    }
}

#[test]
fn convergence_override_rewrites_only_edges_its_version_satisfies() {
    let overrides = parsed(&[("form-data@", "4.0.6")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut satisfied = manifest_from_value(json!({
        "dependencies": { "form-data": "^4.0.5" },
        "optionalDependencies": { "other-form-data": "^3.0.0" },
    }));
    overrider.apply(&mut satisfied, Some(Path::new("/workspace")));
    assert_eq!(dep_spec(&satisfied, "dependencies", "form-data"), Some("4.0.6"));
    assert_eq!(dep_spec(&satisfied, "optionalDependencies", "other-form-data"), Some("^3.0.0"));

    // Incompatible with 4.0.6, so the edge keeps its own resolution.
    let mut incompatible = manifest_from_value(json!({
        "dependencies": { "form-data": "^3.0.0" },
    }));
    overrider.apply(&mut incompatible, Some(Path::new("/workspace")));
    assert_eq!(dep_spec(&incompatible, "dependencies", "form-data"), Some("^3.0.0"));
}

#[test]
fn convergence_override_skips_non_range_specifiers() {
    let overrides = parsed(&[("foo@", "4.0.6")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "dependencies": { "foo": "github:org/foo" },
        "devDependencies": { "foo": "workspace:^" },
        "optionalDependencies": { "foo": "npm:bar@>=4.0.0 <5.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "dependencies", "foo"), Some("github:org/foo"));
    assert_eq!(dep_spec(&manifest, "devDependencies", "foo"), Some("workspace:^"));
    assert_eq!(dep_spec(&manifest, "optionalDependencies", "foo"), Some("npm:bar@>=4.0.0 <5.0.0"));
}

#[test]
fn convergence_override_treats_an_empty_declared_spec_as_match_all() {
    let overrides = parsed(&[("foo@", "4.0.6")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "dependencies": { "foo": "" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "dependencies", "foo"), Some("4.0.6"));
    let declared_ranges = overrider.converge_declared_ranges();
    dbg!(&declared_ranges);
    let expected = std::collections::HashMap::from([(
        "foo".to_string(),
        std::collections::HashSet::from([String::new()]),
    )]);
    assert_eq!(declared_ranges, expected);
}

#[test]
fn convergence_override_rewrites_peer_dependencies_it_satisfies() {
    let overrides = parsed(&[("foo@", "4.0.6")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "peerDependencies": { "foo": "^4.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "peerDependencies", "foo"), Some("4.0.6"));
    assert_eq!(dep_spec(&manifest, "dependencies", "foo"), None);
}

#[test]
fn convergence_override_governs_an_implicit_optional_peer() {
    for (version, expected_peers) in
        [("4.0.6", json!({ "foo": "4.0.6" })), ("4.0.6-rc.1", Value::Null)]
    {
        let overrides = parsed(&[("foo@", version)]);
        let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));
        let metadata = json!({
            "foo": { "optional": true },
            "other": { "optional": true },
        });
        let manifest = std::sync::Arc::new(json!({ "peerDependenciesMeta": metadata }));
        let updated = overrider.apply_to_arc(manifest, None);

        dbg!(&updated);
        assert_eq!(updated["peerDependencies"], expected_peers);
        assert_eq!(updated["peerDependenciesMeta"], metadata);
        let expected_ranges = std::collections::HashMap::from([(
            "foo".to_string(),
            std::collections::HashSet::from(["*".to_string()]),
        )]);
        assert_eq!(overrider.converge_declared_ranges(), expected_ranges);
    }
}

#[test]
fn version_overrides_ignore_peer_metadata_that_declares_no_optional_peer() {
    for selector in ["foo", "foo@"] {
        let overrides = parsed(&[(selector, "4.0.6")]);
        let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));
        let original = std::sync::Arc::new(json!({
            "peerDependenciesMeta": { "foo": { "optional": false } },
        }));
        let updated = overrider.apply_to_arc(std::sync::Arc::clone(&original), None);

        assert!(std::sync::Arc::ptr_eq(&original, &updated));
        assert!(overrider.converge_declared_ranges().is_empty());
    }
}

#[test]
fn explicit_overrides_win_over_a_convergence_override() {
    let overrides = parsed(&[("foo@^4.0.0", "4.0.9"), ("foo@", "4.0.6")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "dependencies": { "foo": "^4.0.5", "bar": "1.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "dependencies", "foo"), Some("4.0.9"));
    assert_eq!(dep_spec(&manifest, "dependencies", "bar"), Some("1.0.0"));
}

#[test]
fn collects_declared_ranges_of_convergence_governed_packages() {
    let overrides = parsed(&[("foo@", "4.0.6")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut first = manifest_from_value(json!({
        "dependencies": { "foo": "^4.0.5", "bar": "^1.0.0" },
    }));
    overrider.apply(&mut first, Some(Path::new("/workspace")));
    let mut second = manifest_from_value(json!({
        "dependencies": { "foo": "^3.0.0" },
        "devDependencies": { "foo": "workspace:^" },
    }));
    overrider.apply(&mut second, Some(Path::new("/workspace")));

    let declared_ranges = overrider.converge_declared_ranges();
    dbg!(&declared_ranges);
    let expected = std::collections::HashMap::from([(
        "foo".to_string(),
        std::collections::HashSet::from(["^4.0.5".to_string(), "^3.0.0".to_string()]),
    )]);
    assert_eq!(declared_ranges, expected);
}

#[test]
fn apply_to_arc_records_declared_ranges_when_nothing_rewrites() {
    let overrides = parsed(&[("foo@", "4.0.6")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let original = std::sync::Arc::new(json!({
        "dependencies": { "foo": "^3.0.0" },
    }));
    let updated = overrider.apply_to_arc(std::sync::Arc::clone(&original), None);

    assert!(
        std::sync::Arc::ptr_eq(&original, &updated),
        "an unsatisfied convergence override must not clone",
    );
    let declared_ranges = overrider.converge_declared_ranges();
    dbg!(&declared_ranges);
    let expected = std::collections::HashMap::from([(
        "foo".to_string(),
        std::collections::HashSet::from(["^3.0.0".to_string()]),
    )]);
    assert_eq!(declared_ranges, expected);
}

#[test]
fn apply_to_arc_skips_the_dev_dependency_ranges_of_a_dependency() {
    let overrides = parsed(&[("foo@", "4.0.6")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let unchanged = std::sync::Arc::new(json!({
        "dependencies": { "foo": "^3.0.0" },
        "devDependencies": { "foo": "^2.0.0" },
    }));
    let _unchanged = overrider.apply_to_arc(unchanged, None);
    let rewritten = std::sync::Arc::new(json!({
        "dependencies": { "foo": "^4.0.0" },
        "devDependencies": { "foo": "^1.0.0" },
    }));
    let rewritten = overrider.apply_to_arc(rewritten, None);

    assert_eq!(rewritten["dependencies"]["foo"], "4.0.6");
    let declared_ranges = overrider.converge_declared_ranges();
    dbg!(&declared_ranges);
    let expected = std::collections::HashMap::from([(
        "foo".to_string(),
        std::collections::HashSet::from(["^3.0.0".to_string(), "^4.0.0".to_string()]),
    )]);
    assert_eq!(declared_ranges, expected);
}

#[test]
fn collects_the_dev_dependency_ranges_of_an_importer() {
    let overrides = parsed(&[("foo@", "4.0.6")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "devDependencies": { "foo": "^4.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "devDependencies", "foo"), Some("4.0.6"));
    let declared_ranges = overrider.converge_declared_ranges();
    dbg!(&declared_ranges);
    let expected = std::collections::HashMap::from([(
        "foo".to_string(),
        std::collections::HashSet::from(["^4.0.0".to_string()]),
    )]);
    assert_eq!(declared_ranges, expected);
}

#[test]
fn apply_to_arc_clones_when_only_a_peer_matches() {
    let overrides = parsed(&[("ajv@<8.18.0", ">=8.18.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let original = std::sync::Arc::new(json!({
        "name": "schema-validator",
        "version": "1.0.0",
        "peerDependencies": { "ajv": "^8.12.0" },
    }));
    let updated = overrider.apply_to_arc(std::sync::Arc::clone(&original), None);

    assert!(!std::sync::Arc::ptr_eq(&original, &updated), "peer-only match must clone");
    assert_eq!(
        updated
            .get("peerDependencies")
            .and_then(|peers| peers.get("ajv"))
            .and_then(Value::as_str),
        Some(">=8.18.0"),
    );
}

#[test]
fn override_for_undeclared_dependency_applies_generic_overrides() {
    let overrides = parsed(&[("react", "npm:react@19.2.0"), ("zoo@^1", "1.0.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    assert_eq!(undeclared(&overrider, "react", "^18.0.0").as_deref(), Some("npm:react@19.2.0"));
    assert_eq!(undeclared(&overrider, "zoo", "^1.5.0").as_deref(), Some("1.0.0"));
    assert_eq!(undeclared(&overrider, "zoo", "^2.0.0"), None);
    assert_eq!(undeclared(&overrider, "qar", "^1.0.0"), None);
}

#[test]
fn override_for_undeclared_dependency_resolves_a_local_target_relative_to_the_package_dir() {
    let overrides = parsed(&[("qar", "link:../qar")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    assert_eq!(undeclared(&overrider, "qar", "^1.0.0").as_deref(), Some("link:../../qar"));
}

#[test]
fn override_for_undeclared_dependency_ignores_parent_scoped_overrides() {
    let overrides = parsed(&[("foo>react", "19.2.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    assert_eq!(undeclared(&overrider, "react", "^18.0.0"), None);
}

#[test]
fn override_for_undeclared_dependency_applies_converge_only_within_range() {
    let overrides = parsed(&[("react@", "18.3.1")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    assert_eq!(undeclared(&overrider, "react", "^18.0.0").as_deref(), Some("18.3.1"));
    assert_eq!(undeclared(&overrider, "react", "^19.0.0"), None);
    assert!(overrider.converge_declared_ranges().is_empty());
}
/// An override is written once, at the workspace root, and applied to
/// every package that matches. A bare path has to move with it the way
/// its `link:` spelling does, or it names a directory inside whichever
/// package the override landed on.
#[test]
fn bare_path_override_is_reanchored_against_pkg_dir() {
    let overrides = parsed(&[("foo", "./local-foo")]);
    let root_dir = PathBuf::from("/workspace");
    let overrider = VersionsOverrider::new(&overrides, &root_dir);

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1" },
    }));
    overrider.apply(&mut manifest, Some(&root_dir.join("packages/app")));

    assert_eq!(
        dep_spec(&manifest, "dependencies", "foo"),
        Some("../../local-foo"),
        "a bare path override names the workspace's directory, not the package's",
    );
}

/// The shape pnpm/pnpm#11131 reports: a tarball reached by a path prefix
/// lands on the local resolver like any other path, so it moves with the
/// file that declared it.
#[test]
fn bare_tarball_override_is_reanchored_against_pkg_dir() {
    let overrides = parsed(&[("foo", "./tarballs/foo.tgz")]);
    let root_dir = PathBuf::from("/workspace");
    let overrider = VersionsOverrider::new(&overrides, &root_dir);

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1" },
    }));
    overrider.apply(&mut manifest, Some(&root_dir.join("packages/app")));

    assert_eq!(
        dep_spec(&manifest, "dependencies", "foo"),
        Some("../../tarballs/foo.tgz"),
        "a bare tarball override names the workspace's directory, not the package's",
    );
}

/// The shape pnpm/pnpm#17010 reports: a `workspace:` path moves with the
/// file that declared it, the way its `link:` spelling does.
#[test]
fn workspace_path_override_is_reanchored_against_pkg_dir() {
    let overrides = parsed(&[("foo", "workspace:./packages/foo")]);
    let root_dir = PathBuf::from("/workspace");
    let overrider = VersionsOverrider::new(&overrides, &root_dir);

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1" },
    }));
    overrider.apply(&mut manifest, Some(&root_dir.join("packages/deep/app")));

    assert_eq!(dep_spec(&manifest, "dependencies", "foo"), Some("workspace:../../foo"));
}

#[test]
fn workspace_path_override_is_anchored_without_a_pkg_dir() {
    let overrides = parsed(&[("foo", "workspace:./packages/foo")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-dep",
        "version": "1.0.0",
        "dependencies": { "foo": "^0.1" },
    }));
    overrider.apply(&mut manifest, None);

    assert_eq!(
        dep_spec(&manifest, "dependencies", "foo"),
        Some("workspace:/workspace/packages/foo"),
    );
}

/// The shapes the resolver chain claims before the local resolver keep
/// their own meaning, so an override naming a git shorthand or a
/// registry range is passed through untouched.
#[test]
fn override_that_another_resolver_claims_is_not_reanchored() {
    let root_dir = PathBuf::from("/workspace");
    for value in ["user/repo", "repo.tgz", "^1.2.3", "npm:other@^1"] {
        let overrides = parsed(&[("foo", value)]);
        let overrider = VersionsOverrider::new(&overrides, &root_dir);
        let mut manifest = manifest_from_value(json!({
            "name": "my-app",
            "version": "1.0.0",
            "dependencies": { "foo": "^0.1" },
        }));
        overrider.apply(&mut manifest, Some(&root_dir.join("packages/app")));

        assert_eq!(
            dep_spec(&manifest, "dependencies", "foo"),
            Some(value),
            "{value} is not a local path",
        );
    }
}

#[test]
fn dependency_type_pseudo_selectors_only_rewrite_matching_group() {
    let overrides =
        parsed(&[("foo:prod", "1.1.1"), ("foo:optional", "3.3.3"), ("foo:peer", "4.4.4")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^1.0.0" },
        "devDependencies": { "foo": "^2.0.0" },
        "optionalDependencies": { "foo": "^3.0.0" },
        "peerDependencies": { "foo": "^4.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "dependencies", "foo"), Some("1.1.1"));
    assert_eq!(dep_spec(&manifest, "devDependencies", "foo"), Some("^2.0.0"));
    assert_eq!(dep_spec(&manifest, "optionalDependencies", "foo"), Some("3.3.3"));
    assert_eq!(dep_spec(&manifest, "peerDependencies", "foo"), Some("4.4.4"));
}

#[test]
fn peer_removal_leaves_regular_dependency_intact() {
    let overrides = parsed(&[("react-dom>react:peer", "-")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "react-dom",
        "version": "18.3.1",
        "dependencies": { "react": "18.3.1" },
        "peerDependencies": { "react": "^18.0.0" },
        "peerDependenciesMeta": { "react": { "optional": false } },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "dependencies", "react"), Some("18.3.1"));
    assert_eq!(dep_spec(&manifest, "peerDependencies", "react"), None);
    assert_eq!(manifest.value()["peerDependenciesMeta"], json!({}));
}

#[test]
fn optional_dash_override_also_removes_duplicate_from_dependencies() {
    let overrides = parsed(&[("@esbuild/*:optional", "-"), ("fsevents:optional", "-")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "esbuild",
        "version": "0.20.0",
        "dependencies": {
            "fsevents": "^2.3.2",
            "only-prod": "^1.0.0",
        },
        "optionalDependencies": {
            "fsevents": "^2.3.2",
            "@esbuild/linux-x64": "0.20.0",
            "kept-opt": "^1.0.0",
        },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "optionalDependencies", "fsevents"), None);
    assert_eq!(dep_spec(&manifest, "optionalDependencies", "@esbuild/linux-x64"), None);
    assert_eq!(dep_spec(&manifest, "optionalDependencies", "kept-opt"), Some("^1.0.0"));
    assert_eq!(
        dep_spec(&manifest, "dependencies", "fsevents"),
        None,
        "duplicate in dependencies must also be cleared when removed from optionalDependencies",
    );
    assert_eq!(dep_spec(&manifest, "dependencies", "only-prod"), Some("^1.0.0"));
}

#[test]
fn optional_dash_override_does_not_remove_prod_only_dependency() {
    let overrides = parsed(&[("fsevents:optional", "-")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "fsevents": "^2.3.2" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "dependencies", "fsevents"), Some("^2.3.2"));
}

#[test]
fn wildcard_and_typed_overrides_respect_specificity() {
    let overrides = parsed(&[
        ("@babel/*:peer", "*"),
        ("@babel/core:peer", "^7.20.0"),
        ("react", "18.3.1"),
        ("react:peer", "^18.0.0"),
        ("@mui/*>react:peer", "17 || 18"),
        ("@mui/material>react:peer", "^18.2.0"),
    ]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut plugin = manifest_from_value(json!({
        "name": "my-plugin",
        "version": "1.0.0",
        "dependencies": { "react": "^18.0.0" },
        "peerDependencies": {
            "@babel/core": "^7.0.0",
            "@babel/preset-env": "^7.0.0",
            "react": "^17.0.0",
        },
    }));
    overrider.apply(&mut plugin, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&plugin, "dependencies", "react"), Some("18.3.1"));
    assert_eq!(dep_spec(&plugin, "peerDependencies", "react"), Some("^18.0.0"));
    assert_eq!(dep_spec(&plugin, "peerDependencies", "@babel/core"), Some("^7.20.0"));
    assert_eq!(dep_spec(&plugin, "peerDependencies", "@babel/preset-env"), Some("*"));

    let mut mui_button = manifest_from_value(json!({
        "name": "@mui/button",
        "version": "5.0.0",
        "peerDependencies": { "react": "^17.0.0" },
    }));
    overrider.apply(&mut mui_button, Some(Path::new("/workspace")));
    assert_eq!(dep_spec(&mui_button, "peerDependencies", "react"), Some("17 || 18"));

    let mut mui_material = manifest_from_value(json!({
        "name": "@mui/material",
        "version": "5.0.0",
        "peerDependencies": { "react": "^17.0.0" },
    }));
    overrider.apply(&mut mui_material, Some(Path::new("/workspace")));
    assert_eq!(dep_spec(&mui_material, "peerDependencies", "react"), Some("^18.2.0"));
}

#[test]
fn version_scoped_override_matches_catalog_dependency_by_catalog_specifier() {
    use pnpm_package_manifest::DependencyGroup;
    use std::collections::BTreeMap;

    let mut catalogs = Catalogs::new();
    catalogs.insert(
        "default".to_string(),
        BTreeMap::from([
            ("ms".to_string(), "~2.1.0".to_string()),
            ("foo".to_string(), "^1.1.0".to_string()),
        ]),
    );
    catalogs.insert(
        "legacy".to_string(),
        BTreeMap::from([("ms".to_string(), "^1.0.0".to_string())]),
    );
    let overrides = parsed(&[("ms@^2.0.0", "2.1.1"), ("app>foo@^1.0.0", "1.2.3")]);
    let overrider =
        VersionsOverrider::new(&overrides, Path::new("/workspace")).with_catalogs(&catalogs);

    let mut matching = manifest_from_value(json!({
        "name": "app",
        "version": "1.0.0",
        "dependencies": {
            "ms": "catalog:",
            "foo": "catalog:",
        },
    }));
    overrider.apply(&mut matching, Some(Path::new("/workspace")));
    assert_eq!(dep_spec(&matching, "dependencies", "ms"), Some("2.1.1"));
    assert_eq!(dep_spec(&matching, "dependencies", "foo"), Some("1.2.3"));

    let mut non_matching = manifest_from_value(json!({
        "name": "other",
        "version": "1.0.0",
        "dependencies": {
            "ms": "catalog:legacy",
            "foo": "catalog:",
        },
    }));
    overrider.apply(&mut non_matching, Some(Path::new("/workspace")));
    assert_eq!(dep_spec(&non_matching, "dependencies", "ms"), Some("catalog:legacy"));
    assert_eq!(dep_spec(&non_matching, "dependencies", "foo"), Some("catalog:"));

    let app_manifest = json!({ "name": "app", "version": "1.0.0" });
    let matcher = overrider.dependency_matcher(&app_manifest);
    assert!(matcher.matches(DependencyGroup::Prod, "ms", "catalog:"));
    assert!(!matcher.matches(DependencyGroup::Prod, "ms", "catalog:legacy"));
    assert!(matcher.matches(DependencyGroup::Prod, "foo", "catalog:"));

    assert_eq!(undeclared(&overrider, "ms", "catalog:").as_deref(), Some("2.1.1"));
    assert_eq!(undeclared(&overrider, "ms", "catalog:legacy"), None);
}

/// A workspace project as [`crate::overrides_dependency_rewriter`]'s
/// hook sees it: a root dir, the manifest's `name` / `version`, and its
/// dependency groups.
struct GraphProjectFixture {
    root_dir: PathBuf,
    name: String,
    groups: DependencyGroups,
}

impl BaseProject for GraphProjectFixture {
    fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    fn manifest_name(&self) -> Option<&str> {
        Some(&self.name)
    }
}

impl GraphProject for GraphProjectFixture {
    fn manifest_version(&self) -> Option<&str> {
        Some("1.0.0")
    }

    fn dependency_groups(&self, _ignore_dev_deps: bool) -> DependencyGroups {
        self.groups.clone()
    }
}

fn pairs(dependencies: &[(&str, &str)]) -> Vec<(String, String)> {
    dependencies
        .iter()
        .map(|(name, spec)| ((*name).to_string(), (*spec).to_string()))
        .collect()
}

/// The merged dependency list `overrider` rewrites for the project `name`
/// at `/workspace/packages/<name>`.
fn rewritten(
    overrider: &VersionsOverrider,
    name: &str,
    groups: DependencyGroups,
) -> Vec<(String, String)> {
    let project = GraphProjectFixture {
        root_dir: PathBuf::from("/workspace/packages").join(name),
        name: name.to_string(),
        groups,
    };
    let mut groups = project.dependency_groups(false);
    overrider.rewrite_dependencies(&project, &mut groups);
    groups.merge()
}

fn prod_only(dependencies: &[(&str, &str)]) -> DependencyGroups {
    DependencyGroups { prod: pairs(dependencies), ..DependencyGroups::default() }
}

#[test]
fn rewrite_dependencies_applies_workspace_and_local_protocol_overrides() {
    let overrides =
        parsed(&[("lib", "workspace:*"), ("qar", "link:./packages/qar"), ("baz", "file:../baz")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    assert_eq!(
        rewritten(
            &overrider,
            "app",
            prod_only(&[("lib", "^1.0.0"), ("qar", "^2.0.0"), ("baz", "^3.0.0")]),
        ),
        pairs(&[("lib", "workspace:*"), ("qar", "link:../qar"), ("baz", "file:../../../baz")]),
    );
}

#[test]
fn rewrite_dependencies_drops_deleted_dependencies() {
    let overrides = parsed(&[("qar", "-")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    assert_eq!(
        rewritten(&overrider, "app", prod_only(&[("lib", "^1.0.0"), ("qar", "^2.0.0")])),
        pairs(&[("lib", "^1.0.0")]),
    );
}

#[test]
fn rewrite_dependencies_applies_a_parent_scoped_override_to_its_parent_only() {
    let overrides = parsed(&[("app>lib", "workspace:*")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    assert_eq!(
        rewritten(&overrider, "app", prod_only(&[("lib", "^1.0.0")])),
        pairs(&[("lib", "workspace:*")]),
    );
    assert_eq!(
        rewritten(&overrider, "other", prod_only(&[("lib", "^1.0.0")])),
        pairs(&[("lib", "^1.0.0")]),
    );
}

#[test]
fn rewrite_dependencies_applies_a_dependency_type_selector_to_its_group_only() {
    let overrides = parsed(&[("lib:optional", "workspace:*")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let groups = DependencyGroups {
        optional: pairs(&[("lib", "^1.0.0")]),
        prod: pairs(&[("other", "^1.0.0")]),
        ..DependencyGroups::default()
    };
    assert_eq!(
        rewritten(&overrider, "app", groups),
        pairs(&[("lib", "workspace:*"), ("other", "^1.0.0")]),
    );
    assert_eq!(
        rewritten(&overrider, "app", prod_only(&[("lib", "^1.0.0")])),
        pairs(&[("lib", "^1.0.0")]),
    );
}
