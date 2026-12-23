use super::{
    super::VersionsOverrider,
    dep_spec,
    manifest_from_value,
    parsed,
    undeclared,
};
use serde_json::json;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashSet,
    },
    path::Path,
};

#[test]
fn records_each_override_that_rewrote_an_edge() {
    let overrides = parsed(&[
        ("foo", "1.0.0"),
        ("parent>bar", "1.5.0"),
        ("delete-me", "-"),
        ("never-matches", "9.9.9"),
    ]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "parent",
        "version": "1.0.0",
        "dependencies": {
            "foo": "^1.0.0",
            "delete-me": "^3.0.0",
            "bar": "^1.0.0",
        },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(
        overrider.applied_selectors(),
        HashSet::from(["delete-me".to_string(), "foo".to_string(), "parent>bar".to_string()]),
    );
}

#[test]
fn stays_empty_when_no_override_matches() {
    let overrides = parsed(&[("foo", "1.0.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "bar": "^1.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(overrider.applied_selectors(), HashSet::new());
}

#[test]
fn records_overrides_applied_to_peer_and_undeclared_edges() {
    let overrides = parsed(&[("react", "18.2.0"), ("lodash", "4.17.21")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-lib",
        "version": "1.0.0",
        "peerDependencies": { "react": "^18.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));
    assert_eq!(overrider.applied_selectors(), HashSet::from(["react".to_string()]));

    assert_eq!(undeclared(&overrider, "lodash", "^4.0.0"), Some("4.17.21".to_string()));
    assert_eq!(
        overrider.applied_selectors(),
        HashSet::from(["lodash".to_string(), "react".to_string()]),
    );
}

#[test]
fn never_records_convergence_overrides() {
    let overrides = parsed(&[("foo@", "1.2.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^1.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(overrider.applied_selectors(), HashSet::new());
}

#[test]
fn records_equally_specific_overrides_that_lost_by_declaration_order() {
    let overrides = parsed(&[
        ("foo@>=1.0.0 <1.5.0", "1.0.0"),
        ("foo@>=1.3.0 <2", "1.6.0"),
        ("foo@^1.0.0 || ^2.0.0", "1.0.0"),
    ]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^1.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(
        overrider.override_conflicts(),
        BTreeMap::from([(
            "foo@>=1.0.0 <1.5.0".to_string(),
            BTreeSet::from(["foo@>=1.3.0 <2".to_string()]),
        )]),
    );
    assert_eq!(overrider.applied_selectors(), HashSet::from(["foo@>=1.0.0 <1.5.0".to_string()]));
}

#[test]
fn records_no_conflict_when_the_narrower_override_wins() {
    let overrides = parsed(&[("foo@^1.0.0", "1.9.0"), ("foo@~1.2.0", "1.2.5")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "1.2.3" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "dependencies", "foo"), Some("1.2.5"));
    assert_eq!(overrider.applied_selectors(), HashSet::from(["foo@~1.2.0".to_string()]));
    assert_eq!(overrider.override_conflicts(), BTreeMap::new());
}

#[test]
fn equally_specific_overrides_with_the_same_value_both_count_as_applied() {
    let overrides = parsed(&[("foo@>=1.0.0 <1.5.0", "1.4.0"), ("foo@>=1.3.0 <2", "1.4.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-app",
        "version": "1.0.0",
        "dependencies": { "foo": "^1.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(overrider.override_conflicts(), BTreeMap::new());
    assert_eq!(
        overrider.applied_selectors(),
        HashSet::from(["foo@>=1.0.0 <1.5.0".to_string(), "foo@>=1.3.0 <2".to_string()]),
    );
}

#[test]
fn records_a_conflict_on_a_meta_only_peer_removal() {
    let overrides = parsed(&[("foo@>=1.0.0 <1.5.0:peer", "-"), ("foo@>=1.3.0 <2:peer", "1.4.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-lib",
        "version": "1.0.0",
        "peerDependenciesMeta": { "foo": { "optional": true } },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(
        overrider.override_conflicts(),
        BTreeMap::from([(
            "foo@>=1.0.0 <1.5.0:peer".to_string(),
            BTreeSet::from(["foo@>=1.3.0 <2:peer".to_string()]),
        )]),
    );
}

#[test]
fn records_no_conflict_when_the_peer_replacement_leaves_the_range_unchanged() {
    let overrides =
        parsed(&[("foo@>=1.0.0 <1.5.0:peer", "file:./foo.tgz"), ("foo@>=1.3.0 <2:peer", "1.6.0")]);
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));

    let mut manifest = manifest_from_value(json!({
        "name": "my-lib",
        "version": "1.0.0",
        "peerDependencies": { "foo": "^1.0.0" },
    }));
    overrider.apply(&mut manifest, Some(Path::new("/workspace")));

    assert_eq!(dep_spec(&manifest, "peerDependencies", "foo"), Some("^1.0.0"));
    assert_eq!(overrider.override_conflicts(), BTreeMap::new());
    assert_eq!(
        overrider.applied_selectors(),
        HashSet::from(["foo@>=1.0.0 <1.5.0:peer".to_string(), "foo@>=1.3.0 <2:peer".to_string(),]),
    );
}
