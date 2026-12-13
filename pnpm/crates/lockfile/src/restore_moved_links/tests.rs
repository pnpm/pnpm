use crate::{
    Lockfile,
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

/// [`restore_moved_links`] on a lockfile that holds only `importers`.
fn restore(
    importers: &mut HashMap<String, ProjectSnapshot>,
    pre_merge: &HashMap<String, ProjectSnapshot>,
    merged_link_targets: &HashMap<String, String>,
    manifests: &[(String, &PackageManifest)],
) -> bool {
    let mut lockfile: Lockfile =
        serde_saphyr::from_str("lockfileVersion: '9.0'\n").expect("parse lockfile");
    lockfile.importers = std::mem::take(importers);
    let restored = restore_moved_links(&mut lockfile, pre_merge, merged_link_targets, manifests);
    *importers = lockfile.importers;
    restored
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
        std::iter::once(("packages/dep".to_string(), importer("publishDirectory: dist"))).collect();
    let merged_link_targets: HashMap<String, String> = [
        ("packages/app".to_string(), "packages/app".to_string()),
        ("packages/dep".to_string(), "packages/dep/build".to_string()),
    ]
    .into_iter()
    .collect();
    let app = manifest(json!({ "dependencies": { "dep": "workspace:*" } }));
    let dep = manifest(json!({ "name": "dep", "publishConfig": { "directory": "dist" } }));
    let manifests = [("packages/app".to_string(), &app), ("packages/dep".to_string(), &dep)];

    assert!(restore(&mut importers, &pre_merge, &merged_link_targets, &manifests));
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

    assert!(restore(&mut importers, &pre_merge, &merged_link_targets, &manifests));
    let app_deps = importers["packages/app"].dependencies.as_ref().expect("app dependencies");
    assert_eq!(
        app_deps[&"dep".parse().expect("package name")].version.to_string(),
        "link:../dep/dist",
    );
}

/// An explicit `link:` names a fixed directory, not a
/// publish-directory-derived workspace target, so a fold-added edge
/// declaring one keeps its target even when the publish directory moved.
#[test]
fn keeps_an_explicit_link_target_on_a_fold_added_edge() {
    let mut importers: HashMap<String, ProjectSnapshot> = [
        (
            "packages/app".to_string(),
            importer(
                r"
dependencies:
  dep:
    specifier: link:../dep/build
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
    let app = manifest(json!({ "dependencies": { "dep": "link:../dep/build" } }));
    let dep = manifest(json!({ "name": "dep", "publishConfig": { "directory": "dist" } }));
    let manifests = [("packages/app".to_string(), &app), ("packages/dep".to_string(), &dep)];

    assert!(!restore(&mut importers, &pre_merge, &merged_link_targets, &manifests));
    let app_deps = importers["packages/app"].dependencies.as_ref().expect("app dependencies");
    assert_eq!(
        app_deps[&"dep".parse().expect("package name")].version.to_string(),
        "link:../dep/build",
    );
}

#[test]
fn restores_a_link_in_the_root_importer_the_fold_added() {
    let mut importers: HashMap<String, ProjectSnapshot> = [
        (
            ".".to_string(),
            importer(
                r"
dependencies:
  dep:
    specifier: workspace:*
    version: link:packages/dep/build
",
            ),
        ),
        ("packages/dep".to_string(), importer("publishDirectory: dist")),
    ]
    .into_iter()
    .collect();
    let pre_merge: HashMap<String, ProjectSnapshot> =
        std::iter::once(("packages/dep".to_string(), importer("publishDirectory: dist"))).collect();
    let merged_link_targets: HashMap<String, String> = [
        (".".to_string(), ".".to_string()),
        ("packages/dep".to_string(), "packages/dep/build".to_string()),
    ]
    .into_iter()
    .collect();
    let root = manifest(json!({ "dependencies": { "dep": "workspace:*" } }));
    let dep = manifest(json!({ "name": "dep", "publishConfig": { "directory": "dist" } }));
    let manifests = [(".".to_string(), &root), ("packages/dep".to_string(), &dep)];

    assert!(restore(&mut importers, &pre_merge, &merged_link_targets, &manifests));
    let root_deps = importers["."].dependencies.as_ref().expect("root dependencies");
    assert_eq!(
        root_deps[&"dep".parse().expect("package name")].version.to_string(),
        "link:packages/dep/dist",
    );
}

/// Two importers that shared a link target cannot tell which one a
/// fold-added link meant, so the link is left alone.
#[test]
fn keeps_a_fold_added_link_to_a_target_two_importers_shared() {
    let mut importers: HashMap<String, ProjectSnapshot> = [
        (
            "packages/app".to_string(),
            importer(
                r"
dependencies:
  a:
    specifier: workspace:*
    version: link:../shared/build
",
            ),
        ),
        ("packages/a".to_string(), importer("publishDirectory: dist")),
        ("packages/b".to_string(), importer("publishDirectory: dist")),
    ]
    .into_iter()
    .collect();
    let pre_merge: HashMap<String, ProjectSnapshot> = HashMap::new();
    let merged_link_targets: HashMap<String, String> = [
        ("packages/app".to_string(), "packages/app".to_string()),
        ("packages/a".to_string(), "packages/shared/build".to_string()),
        ("packages/b".to_string(), "packages/shared/build".to_string()),
    ]
    .into_iter()
    .collect();
    let app = manifest(json!({ "dependencies": { "a": "workspace:*" } }));
    let manifests = [("packages/app".to_string(), &app)];

    assert!(!restore(&mut importers, &pre_merge, &merged_link_targets, &manifests));
    let app_deps = importers["packages/app"].dependencies.as_ref().expect("app dependencies");
    assert_eq!(
        app_deps[&"a".parse().expect("package name")].version.to_string(),
        "link:../shared/build",
    );
}

#[test]
fn rewrites_a_fold_added_link_to_the_dependent_itself_as_dot() {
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
        ("packages/dep".to_string(), importer("publishDirectory: ../app")),
    ]
    .into_iter()
    .collect();
    let pre_merge: HashMap<String, ProjectSnapshot> = HashMap::new();
    let merged_link_targets: HashMap<String, String> = [
        ("packages/app".to_string(), "packages/app".to_string()),
        ("packages/dep".to_string(), "packages/dep/build".to_string()),
    ]
    .into_iter()
    .collect();
    let app = manifest(json!({ "dependencies": { "dep": "workspace:*" } }));
    let manifests = [("packages/app".to_string(), &app)];

    assert!(restore(&mut importers, &pre_merge, &merged_link_targets, &manifests));
    let app_deps = importers["packages/app"].dependencies.as_ref().expect("app dependencies");
    assert_eq!(app_deps[&"dep".parse().expect("package name")].version.to_string(), "link:.");
}
