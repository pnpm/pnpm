use crate::{
    ProjectSnapshot,
    importer_link_target,
    restore_moved_links,
};
use pnpm_package_manifest::PackageManifest;
use serde_json::json;
use std::{
    collections::HashMap,
    path::PathBuf,
};

fn manifest(value: serde_json::Value) -> PackageManifest {
    PackageManifest::from_value(PathBuf::from("/project/package.json"), value)
}

fn importer(source: &str) -> ProjectSnapshot {
    serde_saphyr::from_str(source).expect("parse importer")
}

#[test]
fn link_target_follows_publish_directory_unless_link_directory_is_false() {
    assert_eq!(importer_link_target("packages/dep", &importer("{}")), "packages/dep");
    assert_eq!(
        importer_link_target("packages/dep", &importer("publishDirectory: ./dist")),
        "packages/dep/dist",
    );
    assert_eq!(
        importer_link_target(
            "packages/dep",
            &importer("publishDirectory: dist\nlinkDirectory: false"),
        ),
        "packages/dep",
    );
    assert_eq!(importer_link_target(".", &importer("publishDirectory: ../out")), "../out");
    assert_eq!(
        importer_link_target("packages/dep", &importer("publishDirectory: dist/")),
        "packages/dep/dist",
    );
}

/// An importer the fold added has no `pre_merge` entry, so its `link:`
/// still points at the publish directory the fold reinstated, not the
/// reconciled one.
#[test]
fn restores_links_in_an_importer_the_fold_added() {
    let mut importers: HashMap<String, ProjectSnapshot> = [
        (
            "packages/app".to_string(),
            importer(
                r"
dependencies:
  dep:
    specifier: workspace:*
    version: link:../dep/build
",
            ),
        ),
        ("packages/dep".to_string(), importer("publishDirectory: dist")),
    ]
    .into_iter()
    .collect();
    let pre_merge: HashMap<String, ProjectSnapshot> =
        [("packages/dep".to_string(), importer("publishDirectory: dist"))]
            .into_iter()
            .collect();
    let merged_link_targets: HashMap<String, String> = [
        ("packages/app".to_string(), "packages/app".to_string()),
        ("packages/dep".to_string(), "packages/dep/build".to_string()),
    ]
    .into_iter()
    .collect();
    let app = manifest(json!({ "dependencies": { "dep": "workspace:*" } }));
    let dep = manifest(json!({ "name": "dep", "publishConfig": { "directory": "dist" } }));
    let manifests = [("packages/app".to_string(), &app), ("packages/dep".to_string(), &dep)];

    assert!(restore_moved_links(&mut importers, &pre_merge, &merged_link_targets, &manifests));
    let app_deps = importers["packages/app"].dependencies.as_ref().expect("app dependencies");
    assert_eq!(
        app_deps[&"dep".parse().expect("package name")].version.to_string(),
        "link:../dep/dist",
    );
}

/// A new edge on an importer the fold kept has no `pre_merge` entry for
/// that dependency either, so its `link:` needs the same rewrite.
#[test]
fn restores_a_link_on_a_fold_added_edge() {
    let mut importers: HashMap<String, ProjectSnapshot> = [
        (
            "packages/app".to_string(),
            importer(
                r"
dependencies:
  dep:
    specifier: workspace:*
    version: link:../dep/build
",
            ),
        ),
        ("packages/dep".to_string(), importer("publishDirectory: dist")),
    ]
    .into_iter()
    .collect();
    let pre_merge: HashMap<String, ProjectSnapshot> = [
        ("packages/app".to_string(), importer("{}")),
        ("packages/dep".to_string(), importer("publishDirectory: dist")),
    ]
    .into_iter()
    .collect();
    let merged_link_targets: HashMap<String, String> = [
        ("packages/app".to_string(), "packages/app".to_string()),
        ("packages/dep".to_string(), "packages/dep/build".to_string()),
    ]
    .into_iter()
    .collect();
    let app = manifest(json!({ "dependencies": { "dep": "workspace:*" } }));
    let dep = manifest(json!({ "name": "dep", "publishConfig": { "directory": "dist" } }));
    let manifests = [("packages/app".to_string(), &app), ("packages/dep".to_string(), &dep)];

    assert!(restore_moved_links(&mut importers, &pre_merge, &merged_link_targets, &manifests));
    let app_deps = importers["packages/app"].dependencies.as_ref().expect("app dependencies");
    assert_eq!(
        app_deps[&"dep".parse().expect("package name")].version.to_string(),
        "link:../dep/dist",
    );
}
