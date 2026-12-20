use super::graph::{
    LockfileGraphOptions,
    LockfileGraphs,
    build_lockfile_projects_and_graphs,
};
use crate::cli_args::recursive::{
    ManifestEdges,
    overridden_project_dependencies,
};
use indexmap::IndexMap;
use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use pnpm_workspace_projects_graph::BaseProject;
use std::collections::{
    BTreeMap,
    HashMap,
};

#[test]
fn builds_all_and_prod_graphs_from_lockfile_links_publish_dir_and_injected_file_deps() {
    let yaml = r"
lockfileVersion: '9.0'
importers:
  .: {}
  packages/app:
    dependencies:
      '@org/lib':
        specifier: workspace:*
        version: link:../lib/dist
      '@org/injected':
        specifier: workspace:*
        version: file:packages/injected
      '@org/external':
        specifier: link:../../outside
        version: link:../../outside
    devDependencies:
      '@org/dev-helper':
        specifier: workspace:*
        version: link:../dev-helper
      '@org/no-link-pub':
        specifier: workspace:*
        version: link:../no-link-pub/dist
  packages/lib:
    publishDirectory: dist
  packages/dev-helper: {}
  packages/injected: {}
  packages/no-link-pub:
    publishDirectory: dist
    linkDirectory: false
packages:
  '@org/injected@file:packages/injected':
    resolution: {directory: packages/injected, type: directory}
";
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let lockfile_path = temp_dir.path().join("pnpm-lock.yaml");
    std::fs::write(&lockfile_path, yaml).expect("write lockfile");
    let lockfile =
        Lockfile::load_from_path(&lockfile_path).expect("parse lockfile").expect("lockfile exists");
    let root = temp_dir.path();

    let LockfileGraphs {
        projects,
        all_graph,
        prod_graph,
        has_missing_manifest,
    } = build_lockfile_projects_and_graphs(
        &lockfile,
        root,
        root,
        HashMap::new(),
        LockfileGraphOptions { include_prod_graph: true, include_specifiers: false },
    )
    .expect("build lockfile graphs");
    let prod_graph = prod_graph.expect("prod graph requested");
    assert!(has_missing_manifest);

    assert!(projects.is_empty());
    assert_eq!(all_graph.len(), 6);

    let app_dir = root.join("packages/app");
    let lib_dir = root.join("packages/lib");
    let dev_dir = root.join("packages/dev-helper");
    let injected_dir = root.join("packages/injected");

    let all_deps = &all_graph[&app_dir].dependencies;
    assert!(all_deps.contains(&lib_dir), "publishDirectory link should resolve to lib");
    assert!(all_deps.contains(&injected_dir), "injected directory dep should resolve to importer");
    assert!(all_deps.contains(&dev_dir), "dev link should appear in full graph");
    assert_eq!(
        all_deps.len(),
        3,
        "external link and linkDirectory: false publish target must not become edges: {all_deps:?}",
    );

    let prod_deps = &prod_graph[&app_dir].dependencies;
    assert!(prod_deps.contains(&lib_dir));
    assert!(prod_deps.contains(&injected_dir));
    assert!(!prod_deps.contains(&dev_dir), "dev link must be excluded from prod graph");
    assert_eq!(prod_deps.len(), 2);
}

#[test]
fn exposes_lockfile_specifiers_for_diff_selectors_when_requested() {
    let yaml = r"
lockfileVersion: '9.0'
importers:
  packages/app:
    dependencies:
      react:
        specifier: 'catalog:'
        version: 19.0.0
    optionalDependencies:
      fsevents:
        specifier: 'catalog:opt'
        version: 2.3.3
    devDependencies:
      vitest:
        specifier: 'catalog:dev'
        version: 3.0.0
      react:
        specifier: ^18.0.0
        version: 18.3.1
";
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let lockfile_path = temp_dir.path().join("pnpm-lock.yaml");
    std::fs::write(&lockfile_path, yaml).expect("write lockfile");
    let lockfile =
        Lockfile::load_from_path(&lockfile_path).expect("parse lockfile").expect("lockfile exists");
    let root = temp_dir.path();
    let app_dir = root.join("packages/app");

    let without_specifiers = build_lockfile_projects_and_graphs(
        &lockfile,
        root,
        root,
        HashMap::new(),
        LockfileGraphOptions::default(),
    )
    .expect("build lockfile graphs");
    assert!(without_specifiers.all_graph[&app_dir].package.merged_dependencies(false).is_empty());

    let with_specifiers = build_lockfile_projects_and_graphs(
        &lockfile,
        root,
        root,
        HashMap::new(),
        LockfileGraphOptions { include_prod_graph: false, include_specifiers: true },
    )
    .expect("build lockfile graphs");
    let node = &with_specifiers.all_graph[&app_dir].package;

    let all = node.merged_dependencies(false);
    assert!(all.contains(&("react".to_string(), "catalog:".to_string())));
    assert!(all.contains(&("fsevents".to_string(), "catalog:opt".to_string())));
    assert!(all.contains(&("vitest".to_string(), "catalog:dev".to_string())));
    assert_eq!(all.len(), 3, "prod specifier must override duplicate dev specifier: {all:?}");

    let prod_only = node.merged_dependencies(true);
    assert!(prod_only.contains(&("react".to_string(), "catalog:".to_string())));
    assert!(prod_only.contains(&("fsevents".to_string(), "catalog:opt".to_string())));
    assert!(
        !prod_only
            .iter()
            .any(|(name, _)| name == "vitest"),
    );
    assert_eq!(prod_only.len(), 2);
}

#[test]
fn overridden_project_dependencies_rewrites_lockfile_importer_catalog_overrides() {
    let yaml = r"
lockfileVersion: '9.0'
importers:
  packages/app:
    dependencies:
      react:
        specifier: ^18.0.0
        version: 19.0.0
";
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let lockfile_path = temp_dir.path().join("pnpm-lock.yaml");
    std::fs::write(&lockfile_path, yaml).expect("write lockfile");
    let lockfile =
        Lockfile::load_from_path(&lockfile_path).expect("parse lockfile").expect("lockfile exists");
    let root = temp_dir.path();
    let app_dir = root.join("packages/app");

    let graphs = build_lockfile_projects_and_graphs(
        &lockfile,
        root,
        root,
        HashMap::new(),
        LockfileGraphOptions { include_prod_graph: false, include_specifiers: true },
    )
    .expect("build lockfile graphs");
    let config = Config {
        catalogs: Some(BTreeMap::from([(
            "default".to_string(),
            BTreeMap::from([("react".to_string(), "^19.0.0".to_string())]),
        )])),
        overrides: Some(IndexMap::from([("react".to_string(), "catalog:".to_string())])),
        ..Config::default()
    };

    let deps = overridden_project_dependencies(&graphs.all_graph, &config, root)
        .expect("compute overridden deps")
        .expect("override references catalog");
    assert!(
        deps[&app_dir].contains(&("react".to_string(), "catalog:".to_string())),
        "expected rewritten catalog override in {deps:?}",
    );
}

#[test]
fn rejects_path_traversal_importer_ids() {
    let yaml = r"
lockfileVersion: '9.0'
importers:
  ../escape: {}
";
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let lockfile_path = temp_dir.path().join("pnpm-lock.yaml");
    std::fs::write(&lockfile_path, yaml).expect("write lockfile");
    let lockfile =
        Lockfile::load_from_path(&lockfile_path).expect("parse lockfile").expect("lockfile exists");

    let err = build_lockfile_projects_and_graphs(
        &lockfile,
        temp_dir.path(),
        temp_dir.path(),
        HashMap::new(),
        LockfileGraphOptions::default(),
    )
    .err()
    .expect("unsafe importer id must fail");
    assert!(err.to_string().contains("../escape"), "unexpected error: {err}");
}

#[test]
fn custom_lockfile_dir_allows_workspace_importers_and_rejects_escape() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let workspace_root = temp_dir.path();
    let lockfile_dir = workspace_root.join("cli-lock");
    std::fs::create_dir_all(&lockfile_dir).expect("create lockfile dir");

    let valid_yaml = r"
lockfileVersion: '9.0'
importers:
  ..: {}
  ../packages/app: {}
";
    let valid_path = lockfile_dir.join("pnpm-lock.yaml");
    std::fs::write(&valid_path, valid_yaml).expect("write lockfile");
    let valid_lockfile =
        Lockfile::load_from_path(&valid_path).expect("parse lockfile").expect("lockfile exists");
    let graphs = build_lockfile_projects_and_graphs(
        &valid_lockfile,
        &lockfile_dir,
        workspace_root,
        HashMap::new(),
        LockfileGraphOptions::default(),
    )
    .expect("importers inside workspace_root should be allowed");
    assert!(graphs.all_graph.contains_key(workspace_root));
    assert!(graphs.all_graph.contains_key(&workspace_root.join("packages/app")));

    let escape_yaml = r"
lockfileVersion: '9.0'
importers:
  ../../escape: {}
";
    let escape_path = lockfile_dir.join("escape-lock.yaml");
    std::fs::write(&escape_path, escape_yaml).expect("write lockfile");
    let escape_lockfile =
        Lockfile::load_from_path(&escape_path).expect("parse lockfile").expect("lockfile exists");
    let err = build_lockfile_projects_and_graphs(
        &escape_lockfile,
        &lockfile_dir,
        workspace_root,
        HashMap::new(),
        LockfileGraphOptions::default(),
    )
    .err()
    .expect("importer escaping workspace_root must fail");
    assert!(err.to_string().contains("../../escape"), "unexpected error: {err}");
}

#[test]
fn prod_dependency_overrides_dev_dependency_with_same_name_for_edges() {
    let yaml = r"
lockfileVersion: '9.0'
importers:
  packages/app:
    dependencies:
      helper:
        specifier: workspace:*
        version: link:../lib
    devDependencies:
      helper:
        specifier: workspace:*
        version: link:../overridden-dev
      dev-only:
        specifier: workspace:*
        version: link:../dev-only
  packages/lib: {}
  packages/overridden-dev: {}
  packages/dev-only: {}
";
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let lockfile_path = temp_dir.path().join("pnpm-lock.yaml");
    std::fs::write(&lockfile_path, yaml).expect("write lockfile");
    let lockfile =
        Lockfile::load_from_path(&lockfile_path).expect("parse lockfile").expect("lockfile exists");
    let root = temp_dir.path();

    let graphs = build_lockfile_projects_and_graphs(
        &lockfile,
        root,
        root,
        HashMap::new(),
        LockfileGraphOptions::default(),
    )
    .expect("build lockfile graphs");
    let deps = &graphs.all_graph[&root.join("packages/app")].dependencies;
    assert!(deps.contains(&root.join("packages/lib")));
    assert!(deps.contains(&root.join("packages/dev-only")));
    assert!(
        !deps.contains(&root.join("packages/overridden-dev")),
        "overridden dev dependency must not become an edge: {deps:?}",
    );
}

#[test]
fn manifest_edges_join_lockfile_edges_between_importers() {
    let yaml = r"
lockfileVersion: '9.0'
importers:
  packages/app:
    dependencies:
      lib:
        specifier: workspace:*
        version: link:../lib
  packages/lib: {}
  packages/peer: {}
";
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let lockfile_path = temp_dir.path().join("pnpm-lock.yaml");
    std::fs::write(&lockfile_path, yaml).expect("write lockfile");
    let lockfile =
        Lockfile::load_from_path(&lockfile_path).expect("parse lockfile").expect("lockfile exists");
    let root = temp_dir.path();
    let options = LockfileGraphOptions { include_prod_graph: true, include_specifiers: false };
    let mut graphs =
        build_lockfile_projects_and_graphs(&lockfile, root, root, HashMap::new(), options)
            .expect("build lockfile graphs");

    let app = root.join("packages/app");
    let manifest_edges = HashMap::from([
        (app.clone(), vec![root.join("packages/peer"), root.join("not-an-importer"), app.clone()]),
        (root.join("not-an-importer"), vec![root.join("packages/lib")]),
    ]);
    graphs.add_manifest_edges(&ManifestEdges {
        all: manifest_edges.clone(),
        prod: Some(manifest_edges),
    });

    let expected = vec![root.join("packages/lib"), root.join("packages/peer")];
    assert_eq!(graphs.all_graph[&app].dependencies, expected);
    let prod_graph = graphs.prod_graph.as_ref().expect("prod graph requested");
    assert_eq!(prod_graph[&app].dependencies, expected);
    assert!(!graphs.all_graph.contains_key(&root.join("not-an-importer")));
}
