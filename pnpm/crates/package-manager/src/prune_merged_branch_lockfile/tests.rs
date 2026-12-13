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
fn restores_a_link_in_a_fold_added_importer_to_the_reconciled_publish_directory() {
    let merged = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  packages/app:
    dependencies:
      dep:
        specifier: workspace:*
        version: link:../dep/build
  packages/dep:
    publishDirectory: build
",
    );
    let pre_merge = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  packages/dep:
    publishDirectory: dist
",
    );
    let app = manifest(json!({ "dependencies": { "dep": "workspace:*" } }));
    let dep = manifest(json!({ "name": "dep", "publishConfig": { "directory": "dist" } }));
    let manifests = [("packages/app".to_string(), &app), ("packages/dep".to_string(), &dep)];

    let pruned = prune_merged_branch_lockfile(&merged, &pre_merge.importers, &manifests, true)
        .expect("reconciled lockfile");

    assert_eq!(pruned.importers["packages/dep"].publish_directory.as_deref(), Some("dist"));
    let app_deps =
        pruned.importers["packages/app"].dependencies.as_ref().expect("app dependencies");
    assert_eq!(
        app_deps[&"dep".parse().expect("package name")].version.to_string(),
        "link:../dep/dist",
    );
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

#[test]
fn keeps_a_fold_added_link_to_a_target_an_unselected_importer_shares() {
    let merged = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  packages/app:
    dependencies:
      b:
        specifier: workspace:*
        version: link:../shared/build
  packages/a:
    publishDirectory: ../shared/build
  packages/b:
    publishDirectory: ../shared/build
",
    );
    let pre_merge = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  packages/a:
    publishDirectory: dist
",
    );
    let app = manifest(json!({ "dependencies": { "b": "workspace:*" } }));
    let selected = manifest(json!({ "name": "a", "publishConfig": { "directory": "dist" } }));
    let manifests = [("packages/app".to_string(), &app), ("packages/a".to_string(), &selected)];

    let pruned = prune_merged_branch_lockfile(&merged, &pre_merge.importers, &manifests, true)
        .expect("reconciled lockfile");

    assert_eq!(pruned.importers["packages/a"].publish_directory.as_deref(), Some("dist"));
    let app_deps =
        pruned.importers["packages/app"].dependencies.as_ref().expect("app dependencies");
    assert_eq!(
        app_deps[&"b".parse().expect("package name")].version.to_string(),
        "link:../shared/build",
    );
}

/// How the injected `app` of [`fold_injected_app`] is set up.
#[derive(Clone, Copy)]
struct InjectedApp<'a> {
    /// How `app` declares `dep`.
    specifier: &'a str,
    /// The peer suffix of `app`'s snapshot key.
    suffix: &'a str,
    /// `app`'s own `publishConfig.directory`.
    publish_dir: Option<&'a str>,
    /// What the snapshot's `dependencies` record for `dep-opt`, which `app`
    /// declares as optional.
    dep_opt_in_dependencies: Option<&'a str>,
    /// How `app`'s manifest also declares `dep-opt` in `dependencies`.
    dep_opt_prod_specifier: Option<&'a str>,
}

const WORKSPACE_APP: InjectedApp<'static> = InjectedApp {
    specifier: "workspace:*",
    suffix: "",
    publish_dir: None,
    dep_opt_in_dependencies: None,
    dep_opt_prod_specifier: None,
};

/// A workspace with the injected `app` that depends on `dep`, whose
/// `publishDirectory` is `dep_publish_dir`.
fn injected_app_lockfile(dep_publish_dir: &str, app: InjectedApp) -> Lockfile {
    let app_link = match app.specifier.strip_prefix("link:") {
        Some(path) => path.to_string(),
        None => format!("../dep/{dep_publish_dir}"),
    };
    let snapshot_link = app_link.replace("../", "packages/");
    let app_dir = match app.publish_dir {
        Some(dir) => format!("packages/app/{dir}"),
        None => "packages/app".to_string(),
    };
    let app_publish_directory = app.publish_dir
        .map(|dir| format!("\n    publishDirectory: {dir}/"))
        .unwrap_or_default();
    let dep_opt_in_dependencies = app.dep_opt_in_dependencies
        .map(|reference| format!("\n      dep-opt: {reference}"))
        .unwrap_or_default();
    let suffix = app.suffix;
    lockfile(&format!(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      app:
        specifier: workspace:*
        version: file:{app_dir}{suffix}
    dependenciesMeta:
      app:
        injected: true
  packages/app:
    dependencies:
      dep:
        specifier: {specifier}
        version: link:{app_link}
    optionalDependencies:
      dep-opt:
        specifier: workspace:dep@*
        version: link:../dep/{dep_publish_dir}{app_publish_directory}
  packages/dep:
    publishDirectory: {dep_publish_dir}/
packages:
  app@file:{app_dir}:
    resolution:
      type: directory
      directory: {app_dir}
  dep@file:packages/dep:
    resolution:
      type: directory
      directory: packages/dep
snapshots:
  app@file:{app_dir}{suffix}:
    dependencies:
      dep: link:{snapshot_link}
      types: link:<root>/typings{dep_opt_in_dependencies}
    optionalDependencies:
      dep-opt: link:packages/dep/{dep_publish_dir}/
  dep@file:packages/dep: {{}}
",
        specifier = app.specifier,
    ))
}

/// `app`'s snapshot links after folding.
struct FoldedLinks {
    dep: String,
    types: String,
    dep_opt: String,
    dep_opt_in_dependencies: Option<String>,
}

/// Fold the `build` branch lockfile into a workspace whose `dep` now
/// publishes from `dist`.
fn fold_injected_app(app: InjectedApp) -> FoldedLinks {
    let merged = injected_app_lockfile("build", app);
    let pre_merge = injected_app_lockfile("dist", app);
    let root = manifest(json!({ "dependencies": { "app": "workspace:*" } }));
    let mut dependencies = json!({ "dep": app.specifier });
    if let Some(specifier) = app.dep_opt_prod_specifier {
        dependencies["dep-opt"] = json!(specifier);
    }
    let app_manifest = manifest(json!({
        "dependencies": dependencies,
        "optionalDependencies": { "dep-opt": "workspace:dep@*" },
        "publishConfig": app.publish_dir.map(|dir| json!({ "directory": format!("{dir}/") })),
    }));
    let dep = manifest(json!({ "name": "dep", "publishConfig": { "directory": "dist/" } }));
    let manifests = [
        (".".to_string(), &root),
        ("packages/app".to_string(), &app_manifest),
        ("packages/dep".to_string(), &dep),
    ];

    let pruned = prune_merged_branch_lockfile(&merged, &pre_merge.importers, &manifests, true)
        .expect("reconciled lockfile");

    assert_eq!(pruned.importers["packages/dep"].publish_directory.as_deref(), Some("dist/"));
    let snapshots = pruned.snapshots.as_ref().expect("snapshots");
    let app_dir = match app.publish_dir {
        Some(dir) => format!("packages/app/{dir}"),
        None => "packages/app".to_string(),
    };
    let app_snapshot =
        &snapshots[&format!("app@file:{app_dir}{}", app.suffix).parse().expect("snapshot key")];
    let dependencies = app_snapshot.dependencies.as_ref().expect("app snapshot dependencies");
    let optional_dependencies =
        app_snapshot.optional_dependencies.as_ref().expect("app snapshot optional dependencies");
    let dep_opt = "dep-opt".parse().expect("package name");
    FoldedLinks {
        dep: dependencies[&"dep".parse().expect("package name")].to_string(),
        types: dependencies[&"types".parse().expect("package name")].to_string(),
        dep_opt: optional_dependencies[&dep_opt].to_string(),
        dep_opt_in_dependencies: dependencies.get(&dep_opt).map(ToString::to_string),
    }
}

#[test]
fn restores_a_snapshot_link_to_the_reconciled_publish_directory_of_a_workspace_dependency() {
    let links = fold_injected_app(WORKSPACE_APP);
    assert_eq!(links.dep, "link:packages/dep/dist");
    assert_eq!(links.types, "link:<root>/typings");
    assert_eq!(links.dep_opt, "link:packages/dep/dist");
}

#[test]
fn restores_the_snapshot_links_of_an_injected_package_that_publishes_from_a_subdirectory() {
    let links = fold_injected_app(InjectedApp { publish_dir: Some("lib"), ..WORKSPACE_APP });
    assert_eq!(links.dep, "link:packages/dep/dist");
    assert_eq!(links.dep_opt, "link:packages/dep/dist");
}

#[test]
fn rewrites_only_the_group_that_holds_the_stale_snapshot_link() {
    let links =
        fold_injected_app(InjectedApp { dep_opt_in_dependencies: Some("1.0.0"), ..WORKSPACE_APP });
    assert_eq!(links.dep_opt, "link:packages/dep/dist");
    assert_eq!(links.dep_opt_in_dependencies.as_deref(), Some("1.0.0"));
}

#[test]
fn keeps_an_explicit_snapshot_link_to_the_previous_publish_directory() {
    let links = fold_injected_app(InjectedApp { specifier: "link:../dep/build", ..WORKSPACE_APP });
    assert_eq!(links.dep, "link:packages/dep/build");
    assert_eq!(links.dep_opt, "link:packages/dep/dist");
}

#[test]
fn keeps_a_snapshot_link_that_the_snapshot_key_binds_as_a_peer() {
    let links =
        fold_injected_app(InjectedApp { suffix: "(dep@packages+dep+build)", ..WORKSPACE_APP });
    assert_eq!(links.dep, "link:packages/dep/build");
    assert_eq!(links.dep_opt, "link:packages/dep/dist");
}

#[test]
fn keeps_the_snapshot_links_of_a_key_whose_peer_hash_cannot_be_recovered() {
    let links = fold_injected_app(InjectedApp {
        suffix: "(0123456789abcdef0123456789abcdef)",
        ..WORKSPACE_APP
    });
    assert_eq!(links.dep, "link:packages/dep/build");
    assert_eq!(links.dep_opt, "link:packages/dep/build/");
}

#[test]
fn keeps_a_snapshot_link_the_injected_child_declares_as_an_explicit_link() {
    let links = fold_injected_app(InjectedApp {
        dep_opt_prod_specifier: Some("link:../dep/build"),
        ..WORKSPACE_APP
    });
    assert_eq!(links.dep, "link:packages/dep/dist");
    assert_eq!(links.dep_opt, "link:packages/dep/build/");
}
