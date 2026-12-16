use super::{
    WITH_CATALOG_DEP,
    manifest_from,
    parsed_lockfile,
    try_fast_update_importers,
};
use pnpm_lockfile::PkgName;
use serde_json::json;

#[test]
fn prunes_a_catalog_entry_its_last_referent_dropped() {
    let manifest = manifest_from(json!({ "dependencies": { "bar": "^2.0.0" } }));

    let updated = try_fast_update_importers(
        &parsed_lockfile(WITH_CATALOG_DEP),
        &[(".".to_string(), &manifest)],
    )
    .expect("dropping the catalog referent needs no resolution");

    assert!(updated.catalogs.is_none(), "the orphaned catalog entry goes with its referent");
}
#[test]
fn keeps_a_catalog_entry_another_importer_references() {
    let mut lockfile = parsed_lockfile(WITH_CATALOG_DEP);
    let importer = lockfile.importers["."].clone();
    lockfile.importers.insert("pkg-a".to_string(), importer);
    let manifest = manifest_from(json!({ "dependencies": { "bar": "^2.0.0" } }));
    let other = manifest_from(json!({ "dependencies": { "foo": "catalog:", "bar": "^2.0.0" } }));

    let updated = try_fast_update_importers(
        &lockfile,
        &[(".".to_string(), &manifest), ("pkg-a".to_string(), &other)],
    )
    .expect("the other importer still references the catalog entry");

    assert!(
        updated.catalogs
            .as_ref()
            .is_some_and(|catalogs| catalogs["default"].contains_key("foo")),
        "the still-referenced catalog entry stays",
    );
}
#[test]
fn keeps_a_catalog_entry_referenced_with_the_catalog_default_spelling() {
    let mut lockfile = parsed_lockfile(WITH_CATALOG_DEP);
    let mut importer = lockfile.importers["."].clone();
    let alias: PkgName = "foo".parse().expect("alias");
    importer.dependencies
        .as_mut()
        .expect("dependencies")
        .get_mut(&alias)
        .expect("foo")
        .specifier = "catalog:default".to_string();
    lockfile.importers.insert("pkg-a".to_string(), importer);
    let manifest = manifest_from(json!({ "dependencies": { "bar": "^2.0.0" } }));
    let other =
        manifest_from(json!({ "dependencies": { "foo": "catalog:default", "bar": "^2.0.0" } }));

    let updated = try_fast_update_importers(
        &lockfile,
        &[(".".to_string(), &manifest), ("pkg-a".to_string(), &other)],
    )
    .expect("the other importer still references the catalog entry");

    assert!(
        updated.catalogs
            .as_ref()
            .is_some_and(|catalogs| catalogs["default"].contains_key("foo")),
        "the catalog:default spelling counts as a reference to the default catalog",
    );
}

#[test]
fn prunes_only_unreferenced_entries_across_multiple_catalogs_and_scoped_names() {
    let lockfile = parsed_lockfile(
        r"
lockfileVersion: '9.0'
catalogs:
  default:
    '@scope/dropped':
      specifier: ^1.0.0
      version: 1.0.0
    kept-default:
      specifier: ^1.0.0
      version: 1.0.0
  ui:
    '@scope/kept-ui':
      specifier: ^2.0.0
      version: 2.0.0
    dropped-ui:
      specifier: ^2.0.0
      version: 2.0.0
importers:
  packages/a:
    dependencies:
      '@scope/dropped':
        specifier: 'catalog:'
        version: 1.0.0
      kept-default:
        specifier: 'catalog:default'
        version: 1.0.0
  packages/b:
    dependencies:
      kept-default:
        specifier: 'catalog:'
        version: 1.0.0
      '@scope/kept-ui':
        specifier: 'catalog:ui'
        version: 2.0.0
packages:
  '@scope/dropped@1.0.0':
    resolution:
      integrity: sha512-dropped
  kept-default@1.0.0:
    resolution:
      integrity: sha512-kept-default
  '@scope/kept-ui@2.0.0':
    resolution:
      integrity: sha512-kept-ui
snapshots:
  '@scope/dropped@1.0.0': {}
  kept-default@1.0.0: {}
  '@scope/kept-ui@2.0.0': {}
",
    );
    let manifest_a =
        manifest_from(json!({ "dependencies": { "kept-default": "catalog:default" } }));
    let manifest_b = manifest_from(json!({
        "dependencies": { "kept-default": "catalog:", "@scope/kept-ui": "catalog:ui" }
    }));

    let updated = try_fast_update_importers(
        &lockfile,
        &[("packages/a".to_string(), &manifest_a), ("packages/b".to_string(), &manifest_b)],
    )
    .expect("pruning unreferenced scoped and named catalog entries needs no resolution");

    let catalogs = updated.catalogs.as_ref().expect("catalogs");
    assert_eq!(catalogs["default"].keys().collect::<Vec<_>>(), vec!["kept-default"]);
    assert_eq!(catalogs["ui"].keys().collect::<Vec<_>>(), vec!["@scope/kept-ui"]);
}
