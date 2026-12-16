use super::{
    FastCatalogUpdate,
    importer_catalog_lookup,
    try_fast_update_catalogs,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_lockfile::Lockfile;

fn lockfile(source: &str) -> Lockfile {
    serde_saphyr::from_str(source).expect("parse lockfile")
}

#[test]
fn retains_a_version_that_satisfies_the_updated_range() {
    let lockfile = lockfile(
        r"
lockfileVersion: '9.0'
catalogs:
  default:
    foo:
      specifier: ^1.0.0
      version: 1.1.0
importers:
  .:
    dependencies:
      foo:
        specifier: 'catalog:'
        version: 1.1.0
",
    );
    let catalogs = Catalogs::from([(
        "default".to_string(),
        [("foo".to_string(), ">=1 <2".to_string())].into(),
    )]);

    let FastCatalogUpdate::Updated(updated) = try_fast_update_catalogs(&lockfile, &catalogs, false)
    else {
        panic!("compatible catalog update should succeed");
    };
    let entry = &updated.catalogs.expect("catalog snapshots")["default"]["foo"];
    assert_eq!(entry.specifier, ">=1 <2");
    assert_eq!(entry.version, "1.1.0");
}

#[test]
fn rejects_an_updated_range_that_excludes_the_locked_version() {
    let lockfile = lockfile(
        r"
lockfileVersion: '9.0'
catalogs:
  default:
    foo:
      specifier: ^1.0.0
      version: 1.1.0
importers:
  .:
    dependencies:
      foo:
        specifier: 'catalog:'
        version: 1.1.0
",
    );
    let catalogs =
        Catalogs::from([("default".to_string(), [("foo".to_string(), "^2".to_string())].into())]);

    assert!(matches!(
        try_fast_update_catalogs(&lockfile, &catalogs, false),
        FastCatalogUpdate::Unsupported
    ));
}

#[test]
fn rejects_a_malformed_locked_version() {
    let lockfile = lockfile(
        r"
lockfileVersion: '9.0'
catalogs:
  default:
    foo:
      specifier: ^1.0.0
      version: not-a-version
importers:
  .:
    dependencies:
      foo:
        specifier: 'catalog:'
        version: 1.1.0
",
    );
    let catalogs = Catalogs::from([(
        "default".to_string(),
        [("foo".to_string(), ">=1 <2".to_string())].into(),
    )]);

    assert!(matches!(
        try_fast_update_catalogs(&lockfile, &catalogs, false),
        FastCatalogUpdate::Unsupported
    ));
}

#[test]
fn catalog_backed_overrides_do_not_disable_reuse_when_catalogs_are_unchanged() {
    let lockfile = lockfile(
        r"
lockfileVersion: '9.0'
catalogs:
  default:
    foo:
      specifier: ^1.0.0
      version: 1.1.0
importers:
  .:
    dependencies:
      foo:
        specifier: 'catalog:'
        version: 1.1.0
",
    );
    let catalogs = Catalogs::from([(
        "default".to_string(),
        [("foo".to_string(), "^1.0.0".to_string())].into(),
    )]);

    assert!(matches!(
        try_fast_update_catalogs(&lockfile, &catalogs, true),
        FastCatalogUpdate::Unchanged
    ));
}

#[test]
fn unreferenced_configured_catalogs_need_no_lockfile_snapshots() {
    let lockfile = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .: {}
",
    );
    let catalogs =
        Catalogs::from([("default".to_string(), [("foo".to_string(), "^1".to_string())].into())]);

    assert!(matches!(
        try_fast_update_catalogs(&lockfile, &catalogs, false),
        FastCatalogUpdate::Unchanged
    ));
}

#[test]
fn a_catalog_reference_without_lockfile_catalogs_requires_a_resolution() {
    let lockfile = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      foo:
        specifier: 'catalog:'
        version: 1.0.0
",
    );
    let catalogs =
        Catalogs::from([("default".to_string(), [("foo".to_string(), "^1".to_string())].into())]);

    assert!(matches!(
        try_fast_update_catalogs(&lockfile, &catalogs, false),
        FastCatalogUpdate::Unsupported
    ));
}

#[test]
fn referenced_catalog_entries_require_lockfile_snapshots() {
    let lockfile = lockfile(
        r"
lockfileVersion: '9.0'
catalogs:
  default:
    bar:
      specifier: ^1
      version: 1.0.0
importers:
  .:
    dependencies:
      foo:
        specifier: 'catalog:'
        version: 1.0.0
",
    );
    let catalogs =
        Catalogs::from([("default".to_string(), [("foo".to_string(), "^1".to_string())].into())]);

    assert!(matches!(
        try_fast_update_catalogs(&lockfile, &catalogs, false),
        FastCatalogUpdate::Unsupported
    ));
}

#[test]
fn removes_an_unreferenced_stale_snapshot() {
    let lockfile = lockfile(
        r"
lockfileVersion: '9.0'
catalogs:
  default:
    foo:
      specifier: ^1.0.0
      version: 1.1.0
importers:
  .: {}
",
    );

    let FastCatalogUpdate::Updated(updated) =
        try_fast_update_catalogs(&lockfile, &Catalogs::new(), false)
    else {
        panic!("unreferenced snapshot should be removable");
    };
    assert!(updated.catalogs.is_none());
}

#[test]
fn rejects_removing_a_snapshot_referenced_by_the_default_catalog() {
    for specifier in ["catalog:", "catalog:default"] {
        let lockfile = lockfile(&format!(
            r"
lockfileVersion: '9.0'
catalogs:
  default:
    foo:
      specifier: ^1.0.0
      version: 1.1.0
importers:
  .:
    dependencies:
      foo:
        specifier: '{specifier}'
        version: 1.1.0
",
        ));

        let update = try_fast_update_catalogs(&lockfile, &Catalogs::new(), false);
        assert!(
            matches!(update, FastCatalogUpdate::Unsupported),
            "default catalog reference {specifier} should prevent snapshot removal",
        );
    }
}

#[test]
fn retargets_and_drops_multiple_catalog_entries_across_many_importers() {
    let subject = lockfile(
        r"
lockfileVersion: '9.0'
catalogs:
  default:
    kept:
      specifier: ^1.0.0
      version: 1.1.0
    '@scope/retarget':
      specifier: ^1.0.0
      version: 1.1.0
    dropped-a:
      specifier: ^1.0.0
      version: 1.1.0
  ui:
    '@scope/ui-drop':
      specifier: ^2.0.0
      version: 2.0.0
importers:
  packages/a:
    dependencies:
      kept:
        specifier: 'catalog:'
        version: 1.1.0
  packages/b:
    devDependencies:
      '@scope/retarget':
        specifier: 'catalog:default'
        version: 1.1.0
  packages/c: {}
",
    );
    let catalogs = Catalogs::from([(
        "default".to_string(),
        [
            ("kept".to_string(), "^1.0.0".to_string()),
            ("@scope/retarget".to_string(), ">=1 <2".to_string()),
        ]
        .into(),
    )]);

    let FastCatalogUpdate::Updated(updated) = try_fast_update_catalogs(&subject, &catalogs, false)
    else {
        panic!("retargeting and dropping unreferenced catalog entries should succeed");
    };
    let updated_catalogs = updated.catalogs.expect("catalogs");
    assert!(!updated_catalogs.contains_key("ui"));
    assert_eq!(updated_catalogs["default"].len(), 2);
    assert_eq!(updated_catalogs["default"]["@scope/retarget"].specifier, ">=1 <2");
    assert_eq!(updated_catalogs["default"]["kept"].specifier, "^1.0.0");
}

#[test]
fn rejects_dropping_scoped_or_named_catalog_entry_still_referenced_in_any_importer() {
    let subject = lockfile(
        r"
lockfileVersion: '9.0'
catalogs:
  default:
    unreferenced:
      specifier: ^1.0.0
      version: 1.1.0
  ui:
    '@scope/widget':
      specifier: ^2.0.0
      version: 2.1.0
importers:
  packages/a: {}
  packages/b:
    optionalDependencies:
      '@scope/widget':
        specifier: 'catalog:ui'
        version: 2.1.0
",
    );

    assert!(
        matches!(
            try_fast_update_catalogs(&subject, &Catalogs::new(), false),
            FastCatalogUpdate::Unsupported
        ),
        "referenced scoped named-catalog entry in later importer must reject drop",
    );
}

#[test]
fn importer_catalog_lookup_indexes_scoped_named_and_default_references() {
    let subject = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  packages/a:
    dependencies:
      foo:
        specifier: 'catalog:'
        version: 1.0.0
  packages/b:
    devDependencies:
      bar:
        specifier: 'catalog:build'
        version: 2.0.0
  packages/c:
    optionalDependencies:
      '@scope/widget':
        specifier: 'catalog:ui'
        version: 3.0.0
",
    );

    let lookup = importer_catalog_lookup(&subject);
    assert!(lookup("default", "foo"));
    assert!(lookup("build", "bar"));
    assert!(lookup("ui", "@scope/widget"));
    assert!(!lookup("default", "bar"));
    assert!(!lookup("ui", "foo"));
    assert!(!lookup("ui", "@scope/missing"));
    assert!(!lookup("default", "foo/bar"), "unreferenced unscoped slash alias returns false");
    assert!(lookup("default", ""), "invalid empty alias stays conservative");
    assert!(lookup("default", "@scope"), "invalid scoped alias without bare stays conservative");
}
