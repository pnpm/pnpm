use crate::prune_merged_branch_lockfile::prune_merged_branch_lockfile;
use pnpm_lockfile::{
    Lockfile,
    ProjectSnapshot,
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

fn lockfile(source: &str) -> Lockfile {
    serde_saphyr::from_str(source).expect("parse lockfile")
}

/// What `mergeLockfileChanges` leaves behind when the main branch
/// dropped `bar` after the branch lockfile was written: `bar` is back in
/// the importer, and `child` is in the graph only because `bar` reaches
/// it.
const MERGED: &str = r"
lockfileVersion: '9.0'
importers:
  .:
    specifiers:
      foo: ^1.0.0
      bar: ^2.0.0
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.1.0
      bar:
        specifier: ^2.0.0
        version: 2.0.0
packages:
  foo@1.1.0:
    resolution:
      integrity: sha512-foo
  bar@2.0.0:
    resolution:
      integrity: sha512-bar
  child@3.0.0:
    resolution:
      integrity: sha512-child
snapshots:
  foo@1.1.0: {}
  bar@2.0.0:
    dependencies:
      child: 3.0.0
  child@3.0.0: {}
";

/// The importers `main` had before the branch lockfile was folded in:
/// `bar` is the fold's own addition.
fn pre_merge_without_bar() -> HashMap<String, ProjectSnapshot> {
    let base = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    specifiers:
      foo: ^1.0.0
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.1.0
",
    );
    base.importers
}

#[test]
fn drops_the_reinstated_dependency_and_what_only_it_reached() {
    let manifest = manifest(json!({ "dependencies": { "foo": "^1.0.0" } }));
    let pruned = prune_merged_branch_lockfile(
        &lockfile(MERGED),
        &pre_merge_without_bar(),
        &[(".".to_string(), &manifest)],
        true,
    )
    .expect("the fold reinstated a dependency the manifest dropped");
    let packages = pruned.packages.as_ref().expect("packages");
    assert_eq!(packages.len(), 1);
    assert!(packages.contains_key(&"foo@1.1.0".parse().expect("package key")));
    let snapshots = pruned.snapshots.as_ref().expect("snapshots");
    assert_eq!(snapshots.len(), 1);
    assert!(snapshots.contains_key(&"foo@1.1.0".parse().expect("package key")));
}

#[test]
fn leaves_a_merge_the_manifests_still_declare_alone() {
    let merged = lockfile(MERGED);
    let manifest = manifest(json!({ "dependencies": { "foo": "^1.0.0", "bar": "^2.0.0" } }));
    assert!(
        prune_merged_branch_lockfile(
            &merged,
            &pre_merge_without_bar(),
            &[(".".to_string(), &manifest)],
            true,
        )
        .is_none(),
    );
}

/// `mergeGitBranchLockfilesBranchPattern` leaves merge mode on for every
/// install on a matched branch, so an undeclared entry the read lockfile
/// already carried must survive for the freshness check to report.
#[test]
fn leaves_drift_the_fold_did_not_introduce_alone() {
    let merged = lockfile(MERGED);
    let manifest = manifest(json!({ "dependencies": { "foo": "^1.0.0" } }));
    assert!(
        prune_merged_branch_lockfile(
            &merged,
            &merged.importers,
            &[(".".to_string(), &manifest)],
            true,
        )
        .is_none(),
    );
}

/// A filtered install names only the projects it selected, and the
/// packages an unselected project reaches have to survive its absence.
#[test]
fn keeps_what_an_unnamed_importer_reaches() {
    let merged = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    specifiers:
      foo: ^1.0.0
      bar: ^2.0.0
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.1.0
      bar:
        specifier: ^2.0.0
        version: 2.0.0
  packages/other:
    specifiers:
      bar: ^2.0.0
    dependencies:
      bar:
        specifier: ^2.0.0
        version: 2.0.0
packages:
  foo@1.1.0:
    resolution:
      integrity: sha512-foo
  bar@2.0.0:
    resolution:
      integrity: sha512-bar
snapshots:
  foo@1.1.0: {}
  bar@2.0.0: {}
",
    );
    let manifest = manifest(json!({ "dependencies": { "foo": "^1.0.0" } }));
    let pruned = prune_merged_branch_lockfile(
        &merged,
        &pre_merge_without_bar(),
        &[(".".to_string(), &manifest)],
        true,
    )
    .expect("the root importer lost a dependency");
    assert!(pruned.importers["packages/other"].dependencies.is_some());
    assert_eq!(
        pruned.packages
            .as_ref()
            .expect("packages")
            .len(),
        2,
    );
}

/// Severing the last non-optional path to a package makes it optional,
/// the same recomputation an absorbed importer edit runs.
#[test]
fn recomputes_the_optional_flag_of_a_surviving_package() {
    let merged = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    specifiers:
      foo: ^1.0.0
      bar: ^2.0.0
    dependencies:
      bar:
        specifier: ^2.0.0
        version: 2.0.0
    optionalDependencies:
      foo:
        specifier: ^1.0.0
        version: 1.1.0
packages:
  foo@1.1.0:
    resolution:
      integrity: sha512-foo
  bar@2.0.0:
    resolution:
      integrity: sha512-bar
snapshots:
  foo@1.1.0: {}
  bar@2.0.0:
    dependencies:
      foo: 1.1.0
",
    );
    let manifest = manifest(json!({ "optionalDependencies": { "foo": "^1.0.0" } }));
    let pruned = prune_merged_branch_lockfile(
        &merged,
        &pre_merge_without_bar(),
        &[(".".to_string(), &manifest)],
        true,
    )
    .expect("the root importer lost a dependency");
    let snapshots = pruned.snapshots.as_ref().expect("snapshots");
    assert!(snapshots[&"foo@1.1.0".parse().expect("package key")].optional);
}

#[test]
fn reconciles_importer_metadata_even_when_no_dependency_edge_was_dropped() {
    let merged = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    publishDirectory: dist
    linkDirectory: false
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.1.0
    dependenciesMeta:
      foo:
        injected: true
packages:
  foo@1.1.0:
    resolution:
      integrity: sha512-foo
snapshots:
  foo@1.1.0: {}
",
    );
    let manifest = manifest(json!({ "dependencies": { "foo": "^1.0.0" } }));
    let pruned = prune_merged_branch_lockfile(
        &merged,
        &pre_merge_without_bar(),
        &[(".".to_string(), &manifest)],
        true,
    )
    .expect("fold-introduced metadata is reconciled");
    let root = &pruned.importers["."];
    assert_eq!(root.publish_directory, None);
    assert_eq!(root.link_directory, None);
    assert_eq!(root.dependencies_meta, None);
}

#[test]
fn prunes_unreachable_injected_package_when_reconciling_back_to_link() {
    let pre_merge = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      dep:
        specifier: workspace:*
        version: link:packages/dep
  packages/dep: {}
",
    );
    let merged = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      dep:
        specifier: workspace:*
        version: file:packages/dep
    dependenciesMeta:
      dep:
        injected: true
  packages/dep: {}
packages:
  dep@file:packages/dep:
    resolution:
      type: directory
      directory: packages/dep
snapshots:
  dep@file:packages/dep: {}
",
    );
    let manifest = manifest(json!({ "dependencies": { "dep": "workspace:*" } }));
    let pruned = prune_merged_branch_lockfile(
        &merged,
        &pre_merge.importers,
        &[(".".to_string(), &manifest)],
        true,
    )
    .expect("injected file edge is reconciled and pruned");
    let root = &pruned.importers["."];
    assert_eq!(root.dependencies_meta, None);
    assert_eq!(
        root.dependencies.as_ref().expect("dependencies")[&"dep".parse().expect("pkg name")]
            .version
            .to_string(),
        "link:packages/dep",
    );
    assert!(pruned.packages.as_ref().is_none_or(HashMap::is_empty));
    assert!(pruned.snapshots.as_ref().is_none_or(HashMap::is_empty));
}

#[test]
fn restores_a_link_to_the_reconciled_publish_directory_of_a_workspace_dependency() {
    let merged = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  packages/app:
    dependencies:
      dep:
        specifier: workspace:*
        version: link:../dep/build
      other:
        specifier: workspace:*
        version: link:../moved-other
  packages/dep:
    publishDirectory: build/
",
    );
    let pre_merge = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  packages/app:
    dependencies:
      dep:
        specifier: workspace:*
        version: link:../dep/dist
      other:
        specifier: workspace:*
        version: link:../other
  packages/dep:
    publishDirectory: dist/
",
    );
    let app = manifest(json!({ "dependencies": { "dep": "workspace:*", "other": "workspace:*" } }));
    let dep = manifest(json!({ "name": "dep", "publishConfig": { "directory": "dist/" } }));
    let manifests = [("packages/app".to_string(), &app), ("packages/dep".to_string(), &dep)];

    let pruned = prune_merged_branch_lockfile(&merged, &pre_merge.importers, &manifests, true)
        .expect("reconciled lockfile");

    assert_eq!(pruned.importers["packages/dep"].publish_directory.as_deref(), Some("dist/"));
    let app_deps =
        pruned.importers["packages/app"].dependencies.as_ref().expect("app dependencies");
    let version_of =
        |name: &str| app_deps[&name.parse().expect("package name")].version.to_string();
    assert_eq!(version_of("dep"), "link:../dep/dist");
    assert_eq!(version_of("other"), "link:../moved-other");
}

/// A workspace with an injected `app` that depends on `dep`, whose
/// `publishDirectory` is `publish_dir`. `app_specifier` is how `app`
/// declares `dep`, and `app_suffix` is the peer suffix of `app`'s snapshot
/// key.
fn injected_app_lockfile(publish_dir: &str, app_specifier: &str, app_suffix: &str) -> Lockfile {
    let app_link = match app_specifier.strip_prefix("link:") {
        Some(path) => path.to_string(),
        None => format!("../dep/{publish_dir}"),
    };
    let snapshot_link = app_link.replace("../", "packages/");
    lockfile(&format!(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      app:
        specifier: workspace:*
        version: file:packages/app{app_suffix}
    dependenciesMeta:
      app:
        injected: true
  packages/app:
    dependencies:
      dep:
        specifier: {app_specifier}
        version: link:{app_link}
    optionalDependencies:
      dep-opt:
        specifier: workspace:dep@*
        version: link:../dep/{publish_dir}
  packages/dep:
    publishDirectory: {publish_dir}/
packages:
  app@file:packages/app:
    resolution:
      type: directory
      directory: packages/app
  dep@file:packages/dep:
    resolution:
      type: directory
      directory: packages/dep
snapshots:
  app@file:packages/app{app_suffix}:
    dependencies:
      dep: link:{snapshot_link}
      types: link:<root>/typings
    optionalDependencies:
      dep-opt: link:packages/dep/{publish_dir}/
  dep@file:packages/dep: {{}}
",
    ))
}

/// Fold the `build` branch lockfile into a workspace whose `dep` now
/// publishes from `dist`, and return `app`'s snapshot links as
/// `(dep, types, dep-opt)`.
fn fold_injected_app(app_specifier: &str, app_suffix: &str) -> (String, String, String) {
    let merged = injected_app_lockfile("build", app_specifier, app_suffix);
    let pre_merge = injected_app_lockfile("dist", app_specifier, app_suffix);
    let root = manifest(json!({ "dependencies": { "app": "workspace:*" } }));
    let app = manifest(json!({
        "dependencies": { "dep": app_specifier },
        "optionalDependencies": { "dep-opt": "workspace:dep@*" },
    }));
    let dep = manifest(json!({ "name": "dep", "publishConfig": { "directory": "dist/" } }));
    let manifests = [
        (".".to_string(), &root),
        ("packages/app".to_string(), &app),
        ("packages/dep".to_string(), &dep),
    ];

    let pruned = prune_merged_branch_lockfile(&merged, &pre_merge.importers, &manifests, true)
        .expect("reconciled lockfile");

    assert_eq!(pruned.importers["packages/dep"].publish_directory.as_deref(), Some("dist/"));
    let snapshots = pruned.snapshots.as_ref().expect("snapshots");
    let app_snapshot =
        &snapshots[&format!("app@file:packages/app{app_suffix}").parse().expect("snapshot key")];
    let dependencies = app_snapshot.dependencies.as_ref().expect("app snapshot dependencies");
    let optional_dependencies =
        app_snapshot.optional_dependencies.as_ref().expect("app snapshot optional dependencies");
    (
        dependencies[&"dep".parse().expect("package name")].to_string(),
        dependencies[&"types".parse().expect("package name")].to_string(),
        optional_dependencies[&"dep-opt".parse().expect("package name")].to_string(),
    )
}

#[test]
fn restores_a_snapshot_link_to_the_reconciled_publish_directory_of_a_workspace_dependency() {
    let (dep, types, dep_opt) = fold_injected_app("workspace:*", "");
    assert_eq!(dep, "link:packages/dep/dist");
    assert_eq!(types, "link:<root>/typings");
    assert_eq!(dep_opt, "link:packages/dep/dist");
}

#[test]
fn keeps_an_explicit_snapshot_link_to_the_previous_publish_directory() {
    let (dep, _, dep_opt) = fold_injected_app("link:../dep/build", "");
    assert_eq!(dep, "link:packages/dep/build");
    assert_eq!(dep_opt, "link:packages/dep/dist");
}

#[test]
fn keeps_a_snapshot_link_that_the_snapshot_key_binds_as_a_peer() {
    let (dep, _, dep_opt) = fold_injected_app("workspace:*", "(dep@packages+dep+build)");
    assert_eq!(dep, "link:packages/dep/build");
    assert_eq!(dep_opt, "link:packages/dep/dist");
}
