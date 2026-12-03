use super::{
    super::{
        GraphToLockfileOptions,
        ImporterLockfileInput,
    },
    EMPTY_NAMED_REGISTRIES,
    EMPTY_REGISTRY_OPTIONS,
    NPM_REGISTRIES,
    dependencies_graph_to_lockfile,
    make_node,
    single_importer_opts,
    write_manifest,
};
use pnpm_deps_path::DepPath;
use pnpm_resolving_deps_resolver::DependenciesGraph;
use rustc_hash::FxHashSet as HashSet;
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn excluded_catalog_links_keep_workspace_specifiers() {
    let should_auto_install_peers = false;
    let should_exclude_links_from_lockfile = true;
    for (name, reference, specifier, retained) in [
        ("default", "catalog:", "workspace:*", true),
        ("named", "catalog:named", "workspace:shared@*", true),
        ("default", "catalog:", "link:../shared", false),
        ("named", "catalog:named", "^1.0.0", false),
    ] {
        let (_tmp, manifest) = write_manifest(json!({
            "dependencies": { "shared": reference },
        }));
        let graph = DependenciesGraph::default();
        let direct =
            BTreeMap::from([("shared".to_string(), DepPath::from("link:../shared".to_string()))]);
        let catalogs = BTreeMap::from([(
            name.to_string(),
            BTreeMap::from([("shared".to_string(), specifier.to_string())]),
        )]);
        let mut opts = single_importer_opts(
            &manifest,
            &graph,
            direct,
            should_auto_install_peers,
            should_exclude_links_from_lockfile,
            None,
            None,
        );
        opts.catalogs = &catalogs;

        let lockfile = dependencies_graph_to_lockfile(opts);
        let dependency = lockfile
            .root_project()
            .unwrap()
            .dependencies
            .as_ref()
            .and_then(|dependencies| {
                dependencies.get(&pnpm_lockfile::PkgName::parse("shared").unwrap())
            });
        if retained {
            let dependency = dependency.expect("catalog workspace dependency is recorded");
            assert_eq!(dependency.specifier, reference);
            assert_eq!(
                dependency.version,
                pnpm_lockfile::ImporterDepVersion::Link("../shared".to_string()),
            );
        } else {
            assert!(dependency.is_none(), "non-workspace catalog links remain excluded");
        }
    }
}

#[test]
fn aliased_catalog_dependency_records_catalog_snapshot() {
    let (_tmp, manifest) = write_manifest(json!({
        "name": "fixture",
        "version": "1.0.0",
        "dependencies": { "js-yaml": "catalog:" },
    }));

    let zkochan_js_yaml = make_node(
        "@zkochan/js-yaml",
        "0.0.11",
        json!({ "name": "@zkochan/js-yaml", "version": "0.0.11" }),
        BTreeMap::new(),
        BTreeMap::new(),
        HashSet::default(),
    );
    let mut graph = DependenciesGraph::default();
    graph.insert(zkochan_js_yaml.dep_path.clone(), zkochan_js_yaml);

    let mut direct = BTreeMap::new();
    direct.insert("js-yaml".to_string(), DepPath::from("@zkochan/js-yaml@0.0.11".to_string()));

    let mut catalogs: pnpm_catalogs_types::Catalogs = BTreeMap::new();
    catalogs
        .entry("default".to_string())
        .or_default()
        .insert("js-yaml".to_string(), "npm:@zkochan/js-yaml@0.0.11".to_string());

    let mut importers = BTreeMap::new();
    importers.insert(
        ".".to_string(),
        ImporterLockfileInput { manifest: &manifest, direct_dependencies_by_alias: direct },
    );
    let lockfile = dependencies_graph_to_lockfile(GraphToLockfileOptions {
        importers,
        graph: &graph,
        catalogs: &catalogs,
        time: BTreeMap::new(),
        settings: pnpm_lockfile::LockfileSettings {
            resolve_platforms: None,
            gh_release_tools: None,
            auto_install_peers: false,
            dedupe_peers: None,
            exclude_links_from_lockfile: false,
            add_missing_peer_types: None,
            project_scoped_optional_peers: None,
            inject_workspace_packages: false,
            peers_suffix_max_length: None,
            integrity_target: None,
            resolution: pnpm_lockfile::ResolutionSettings::default(),
        },
        metadata_sources: crate::PackageMetadataSources {
            lockfile_format: pnpm_lockfile::LockfileFormat::V9,
            registries_by_prefix: &EMPTY_NAMED_REGISTRIES,
            registry_options_by_url: &EMPTY_REGISTRY_OPTIONS,
            registries: &NPM_REGISTRIES,
            lockfile_include_tarball_url: false,
            previous_packages: None,
        },
        manifest_settings: crate::LockfileManifestSettings {
            include_peer_dependencies: false,
            overrides: None,
            ignored_optional_dependencies: None,
            patched_dependencies: None,
            package_extensions_checksum: None,
            pnpmfile_checksum: None,
            untracked_pnpmfile_read_package_hook: None,
        },
    });

    let snapshots = lockfile.catalogs.as_ref().expect("catalogs snapshot present");
    let entry = snapshots
        .get("default")
        .and_then(|catalog| catalog.get("js-yaml"))
        .expect("aliased catalog entry recorded");
    assert_eq!(entry.specifier, "npm:@zkochan/js-yaml@0.0.11");
    assert_eq!(entry.version, "0.0.11");
}
