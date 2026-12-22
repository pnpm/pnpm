use std::{
    collections::HashMap,
    str::FromStr,
};

use pnpm_lockfile::{
    PackageKey,
    PkgName,
    SnapshotEntry,
};
use pnpm_package_manifest::PackageManifest;
use pnpm_resolving_resolver_base::{
    DIRECT_DEP_SELECTOR_WEIGHT,
    EXISTING_VERSION_SELECTOR_WEIGHT,
    VersionSelectorEntry,
    VersionSelectorType,
};
use pretty_assertions::assert_eq;

use super::{
    DirectSpecs,
    get_preferred_versions_from_lockfile_and_manifests,
    get_preferred_versions_from_lockfile_and_manifests_excluding,
};

#[expect(
    clippy::needless_pass_by_value,
    reason = "test helper called from multiple sites with owned literals; by-value keeps the call sites clean"
)]
fn fake_manifest(deps_json: serde_json::Value) -> (tempfile::TempDir, PackageManifest) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("package.json");
    std::fs::write(&path, serde_json::to_string(&deps_json).unwrap()).expect("write");
    let manifest = PackageManifest::from_path(path).expect("parse");
    (tmp, manifest)
}

fn weight_of(entry: &VersionSelectorEntry) -> u32 {
    match entry {
        VersionSelectorEntry::Plain(_) => 0,
        VersionSelectorEntry::Weighted(w) => w.weight,
    }
}

fn selector_type_of(entry: &VersionSelectorEntry) -> VersionSelectorType {
    match entry {
        VersionSelectorEntry::Plain(t) => *t,
        VersionSelectorEntry::Weighted(w) => w.selector_type,
    }
}

#[test]
fn seeds_from_manifest_only_when_no_lockfile_snapshots() {
    let (_tmp, manifest) = fake_manifest(serde_json::json!({
        "name": "root",
        "version": "0.0.0",
        "dependencies": { "foo": "^1.0.0", "bar": "2.3.4" },
        "devDependencies": { "baz": "latest" },
    }));

    let preferred = get_preferred_versions_from_lockfile_and_manifests(
        None,
        DirectSpecs::without_catalogs(&[&manifest]),
    );

    let foo = preferred.get("foo").expect("foo entry");
    assert_eq!(foo.len(), 1);
    let foo_entry = foo.get("^1.0.0").expect("foo spec entry");
    assert_eq!(selector_type_of(foo_entry), VersionSelectorType::Range);
    assert_eq!(weight_of(foo_entry), DIRECT_DEP_SELECTOR_WEIGHT);

    let bar_entry = preferred
        .get("bar")
        .unwrap()
        .get("2.3.4")
        .unwrap();
    assert_eq!(selector_type_of(bar_entry), VersionSelectorType::Version);

    let baz_entry = preferred
        .get("baz")
        .unwrap()
        .get("latest")
        .unwrap();
    assert_eq!(selector_type_of(baz_entry), VersionSelectorType::Tag);
}

#[test]
fn skips_manifest_specs_that_arent_versions_ranges_or_tags() {
    let (_tmp, manifest) = fake_manifest(serde_json::json!({
        "name": "root",
        "version": "0.0.0",
        "dependencies": {
            "good": "^1.0.0",
            "from-git": "git+ssh://example.com/repo.git",
            "from-workspace": "workspace:*",
        },
    }));

    let preferred = get_preferred_versions_from_lockfile_and_manifests(
        None,
        DirectSpecs::without_catalogs(&[&manifest]),
    );

    assert!(preferred.contains_key("good"));
    assert!(!preferred.contains_key("from-git"));
    assert!(!preferred.contains_key("from-workspace"));
}

#[test]
fn catalog_specs_seed_the_catalog_entry_they_name() {
    let (_tmp, manifest) = fake_manifest(serde_json::json!({
        "name": "root",
        "version": "0.0.0",
        "dependencies": {
            "from-default": "catalog:",
            "from-named": "catalog:tools",
            "missing": "catalog:",
        },
    }));
    let catalogs = pnpm_catalogs_types::Catalogs::from_iter([
        ("default".to_string(), [("from-default".to_string(), "1.2.3".to_string())].into()),
        ("tools".to_string(), [("from-named".to_string(), "^2.0.0".to_string())].into()),
    ]);

    let preferred = get_preferred_versions_from_lockfile_and_manifests(
        None,
        DirectSpecs { manifests: &[&manifest], catalogs: &catalogs },
    );

    let from_default = &preferred["from-default"];
    assert_eq!(from_default.keys().collect::<Vec<_>>(), ["1.2.3"]);
    assert_eq!(selector_type_of(&from_default["1.2.3"]), VersionSelectorType::Version);
    assert_eq!(weight_of(&from_default["1.2.3"]), DIRECT_DEP_SELECTOR_WEIGHT);
    let from_named = &preferred["from-named"];
    assert_eq!(from_named.keys().collect::<Vec<_>>(), ["^2.0.0"]);
    assert_eq!(selector_type_of(&from_named["^2.0.0"]), VersionSelectorType::Range);
    assert!(!preferred.contains_key("missing"));
}

#[test]
fn lockfile_snapshots_seed_existing_version_selectors() {
    let mut snapshots = HashMap::new();
    snapshots.insert(PackageKey::from_str("foo@1.0.0").unwrap(), SnapshotEntry::default());
    let (_tmp, empty) = fake_manifest(serde_json::json!({ "name": "root", "version": "0.0.0" }));

    let preferred = get_preferred_versions_from_lockfile_and_manifests(
        Some(&snapshots),
        DirectSpecs::without_catalogs(&[&empty]),
    );

    let entry = preferred
        .get("foo")
        .unwrap()
        .get("1.0.0")
        .unwrap();
    assert_eq!(selector_type_of(entry), VersionSelectorType::Version);
    assert_eq!(weight_of(entry), EXISTING_VERSION_SELECTOR_WEIGHT);
}

#[test]
fn dual_source_match_bumps_weight() {
    let mut snapshots = HashMap::new();
    snapshots.insert(PackageKey::from_str("foo@1.0.0").unwrap(), SnapshotEntry::default());
    let (_tmp, manifest) = fake_manifest(serde_json::json!({
        "name": "root",
        "version": "0.0.0",
        "dependencies": { "foo": "1.0.0" },
    }));

    let preferred = get_preferred_versions_from_lockfile_and_manifests(
        Some(&snapshots),
        DirectSpecs::without_catalogs(&[&manifest]),
    );

    let entry = preferred
        .get("foo")
        .unwrap()
        .get("1.0.0")
        .unwrap();
    assert_eq!(selector_type_of(entry), VersionSelectorType::Version);
    assert_eq!(weight_of(entry), DIRECT_DEP_SELECTOR_WEIGHT + EXISTING_VERSION_SELECTOR_WEIGHT);
}

#[test]
fn exact_version_with_build_metadata_keys_the_published_version() {
    let mut snapshots = HashMap::new();
    snapshots.insert(PackageKey::from_str("foo@1.0.0").unwrap(), SnapshotEntry::default());
    let (_tmp, manifest) = fake_manifest(serde_json::json!({
        "name": "root",
        "version": "0.0.0",
        "dependencies": { "foo": "1.0.0+build", "bar": "2.0.0+r1" },
    }));

    let preferred = get_preferred_versions_from_lockfile_and_manifests(
        Some(&snapshots),
        DirectSpecs::without_catalogs(&[&manifest]),
    );

    let foo = preferred.get("foo").unwrap();
    assert_eq!(foo.len(), 1);
    let foo_entry = foo.get("1.0.0").unwrap();
    assert_eq!(selector_type_of(foo_entry), VersionSelectorType::Version);
    assert_eq!(weight_of(foo_entry), DIRECT_DEP_SELECTOR_WEIGHT + EXISTING_VERSION_SELECTOR_WEIGHT);

    let bar = preferred.get("bar").unwrap();
    assert_eq!(bar.keys().collect::<Vec<_>>(), ["2.0.0"]);
}

#[test]
fn excluded_lockfile_pins_keep_preferences_from_every_manifest() {
    let mut snapshots = HashMap::new();
    snapshots.insert(PackageKey::from_str("foo@1.0.0").unwrap(), SnapshotEntry::default());
    snapshots.insert(PackageKey::from_str("bar@2.0.0").unwrap(), SnapshotEntry::default());
    let (_selected_tmp, selected) = fake_manifest(serde_json::json!({
        "dependencies": { "foo": "^1.0.0" },
    }));
    let (_sibling_tmp, sibling) = fake_manifest(serde_json::json!({
        "dependencies": { "foo": "1.0.0" },
    }));
    let preferred = get_preferred_versions_from_lockfile_and_manifests_excluding(
        Some(&snapshots),
        DirectSpecs::without_catalogs(&[&selected, &sibling]),
        &|key| key.name == PkgName::from_str("foo").unwrap(),
    );

    let foo = preferred.get("foo").expect("foo manifest preferences");
    assert_eq!(weight_of(foo.get("^1.0.0").unwrap()), DIRECT_DEP_SELECTOR_WEIGHT);
    assert_eq!(weight_of(foo.get("1.0.0").unwrap()), DIRECT_DEP_SELECTOR_WEIGHT);
    assert_eq!(
        weight_of(
            preferred
                .get("bar")
                .unwrap()
                .get("2.0.0")
                .unwrap()
        ),
        EXISTING_VERSION_SELECTOR_WEIGHT,
    );
}

#[test]
fn withholding_one_version_line_keeps_the_other_lines_pinned() {
    let mut snapshots = HashMap::new();
    snapshots.insert(PackageKey::from_str("foo@1.2.0").unwrap(), SnapshotEntry::default());
    snapshots.insert(PackageKey::from_str("foo@2.0.0").unwrap(), SnapshotEntry::default());
    let (_tmp, empty) = fake_manifest(serde_json::json!({ "name": "root", "version": "0.0.0" }));

    let preferred = get_preferred_versions_from_lockfile_and_manifests_excluding(
        Some(&snapshots),
        DirectSpecs::without_catalogs(&[&empty]),
        &|key| {
            key.suffix
                .version_semver()
                .is_some_and(|version| version.major == 1)
        },
    );

    let foo = preferred.get("foo").expect("foo lockfile preferences");
    assert!(foo.get("1.2.0").is_none());
    assert_eq!(weight_of(foo.get("2.0.0").unwrap()), EXISTING_VERSION_SELECTOR_WEIGHT);
}

#[test]
fn duplicate_peer_suffix_snapshots_do_not_inflate_weight() {
    let mut snapshots = HashMap::new();
    snapshots.insert(PackageKey::from_str("foo@1.0.0(a@1)").unwrap(), SnapshotEntry::default());
    snapshots.insert(PackageKey::from_str("foo@1.0.0(b@2)").unwrap(), SnapshotEntry::default());
    snapshots.insert(PackageKey::from_str("foo@1.0.0(c@3)").unwrap(), SnapshotEntry::default());
    let (_tmp, empty) = fake_manifest(serde_json::json!({ "name": "root", "version": "0.0.0" }));

    let preferred = get_preferred_versions_from_lockfile_and_manifests(
        Some(&snapshots),
        DirectSpecs::without_catalogs(&[&empty]),
    );

    let entry = preferred
        .get("foo")
        .unwrap()
        .get("1.0.0")
        .unwrap();
    assert_eq!(weight_of(entry), EXISTING_VERSION_SELECTOR_WEIGHT);
}
