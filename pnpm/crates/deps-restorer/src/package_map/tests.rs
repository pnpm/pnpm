use super::{
    HoistedPackageMapOptions,
    PackageMapOptions,
    absolute_package_url,
    dependencies_graph_to_package_map,
    link_target_id,
    lockfile_to_package_map,
    make_node_package_map_option,
    make_node_require_option,
    to_relative_url,
};
use crate::{
    DependenciesGraphNode,
    LockfileToDepGraphResult,
    VirtualStoreLayout,
};
use pnpm_lockfile::{
    ComVer,
    Lockfile,
    LockfileResolution,
    LockfileVersion,
    PackageKey,
    PackageMetadata,
    PkgIdWithPatchHash,
    PkgName,
    ProjectSnapshot,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
    SnapshotDepRef,
    SnapshotEntry,
    TarballResolution,
};
use pnpm_modules_yaml::DepPath;
use pnpm_package_manifest::PackageManifest;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
    },
    path::{
        Path,
        PathBuf,
    },
};

#[test]
fn builds_package_map_from_lockfile() {
    let cwd = std::env::current_dir().expect("current dir");
    let layout = VirtualStoreLayout::legacy(cwd.join("node_modules/.pnpm"), 120);
    let root_manifest = manifest("root");
    let app_manifest = manifest("app");
    let linked_manifest = manifest("linked");
    let project_manifests = vec![
        (cwd.clone(), &root_manifest),
        (cwd.join("packages/app#?%20"), &app_manifest),
        (cwd.join("packages/linked"), &linked_manifest),
    ];
    let package_map = lockfile_to_package_map(
        &Lockfile {
            importers: HashMap::from([
                (
                    ".".to_string(),
                    ProjectSnapshot {
                        dependencies: Some(deps(&[
                            ("dep1", "1.0.0"),
                            ("dep2-alias", "foo@2.0.0"),
                            ("linked", "link:packages/linked"),
                        ])),
                        ..ProjectSnapshot::default()
                    },
                ),
                (
                    "packages/app#?%20".to_string(),
                    ProjectSnapshot {
                        dependencies: Some(deps(&[
                            ("dep1", "1.0.0"),
                            ("linked", "link:../linked"),
                        ])),
                        dev_dependencies: Some(deps(&[("dep2-alias", "foo@2.0.0")])),
                        ..ProjectSnapshot::default()
                    },
                ),
                (
                    "packages/linked".to_string(),
                    ProjectSnapshot {
                        dependencies: Some(deps(&[("qar", "3.0.0")])),
                        ..ProjectSnapshot::default()
                    },
                ),
            ]),
            snapshots: Some(HashMap::from([
                ("dep1@1.0.0".parse().unwrap(), snapshot_deps(&[("dep2-alias", "foo@2.0.0")])),
                ("foo@2.0.0".parse().unwrap(), snapshot_optional_deps(&[("qar", "3.0.0")])),
                ("qar@3.0.0".parse().unwrap(), SnapshotEntry::default()),
            ])),
            ..empty_lockfile()
        },
        &PackageMapOptions {
            lockfile_dir: &cwd,
            modules_dir: &cwd.join("node_modules"),
            package_map_type: pnpm_config::NodePackageMapType::Standard,
            layout: &layout,
            project_manifests: &project_manifests,
        },
    );

    assert_eq!(
        serde_json::to_value(&package_map).expect("serialize package map"),
        serde_json::json!({
            "packages": {
                ".": {
                    "url": "..",
                    "dependencies": {
                        "dep1": "dep1@1.0.0",
                        "dep2-alias": "foo@2.0.0",
                        "linked": "packages/linked",
                        "root": "."
                    }
                },
                "dep1@1.0.0": {
                    "url": "./.pnpm/dep1@1.0.0/node_modules/dep1",
                    "dependencies": {
                        "dep1": "dep1@1.0.0",
                        "dep2-alias": "foo@2.0.0"
                    }
                },
                "foo@2.0.0": {
                    "url": "./.pnpm/foo@2.0.0/node_modules/foo",
                    "dependencies": {
                        "foo": "foo@2.0.0",
                        "qar": "qar@3.0.0"
                    }
                },
                "packages/app#?%20": {
                    "url": "../packages/app%23%3F%2520",
                    "dependencies": {
                        "app": "packages/app#?%20",
                        "dep1": "dep1@1.0.0",
                        "dep2-alias": "foo@2.0.0",
                        "linked": "packages/linked"
                    }
                },
                "packages/linked": {
                    "url": "../packages/linked",
                    "dependencies": {
                        "linked": "packages/linked",
                        "qar": "qar@3.0.0"
                    }
                },
                "qar@3.0.0": {
                    "url": "./.pnpm/qar@3.0.0/node_modules/qar",
                    "dependencies": {
                        "qar": "qar@3.0.0"
                    }
                }
            }
        }),
    );
}

#[test]
fn lockfile_package_map_uses_global_virtual_store_layout() {
    let cwd = std::env::current_dir().expect("current dir");
    let mut config = pnpm_config::Config::new();
    config.enable_global_virtual_store = true;
    config.global_virtual_store_dir = cwd.join("store/links");
    config.install_state_dir = cwd.join("node_modules/.pnpm");

    let snapshots =
        HashMap::from([("dep1@1.0.0".parse::<PackageKey>().unwrap(), SnapshotEntry::default())]);
    // GVS precomputes a `<name>/<version>/<hash>` slot per snapshot; the
    // package map must read those locations rather than the flat depPath name.
    let layout = VirtualStoreLayout::new(&config, None, Some(&snapshots), None, None, None);

    let root_manifest = manifest("root");
    let project_manifests = vec![(cwd.clone(), &root_manifest)];
    let package_map = lockfile_to_package_map(
        &Lockfile {
            importers: HashMap::from([(
                ".".to_string(),
                ProjectSnapshot {
                    dependencies: Some(deps(&[("dep1", "1.0.0")])),
                    ..ProjectSnapshot::default()
                },
            )]),
            snapshots: Some(snapshots),
            ..empty_lockfile()
        },
        &PackageMapOptions {
            lockfile_dir: &cwd,
            modules_dir: &cwd.join("node_modules"),
            package_map_type: pnpm_config::NodePackageMapType::Standard,
            layout: &layout,
            project_manifests: &project_manifests,
        },
    );

    let url = &package_map.packages["dep1@1.0.0"].url;
    assert!(
        url.contains("store/links/") && url.contains("/dep1/1.0.0/"),
        "expected a nested GVS slot url, got {url:?}",
    );
    assert!(
        !url.contains("dep1@1.0.0/node_modules"),
        "must not fall back to the flat local layout, got {url:?}",
    );
}

#[test]
fn lockfile_package_map_omits_metadata_keys_of_peer_suffixed_snapshots() {
    // pnpm/pnpm#14938
    let cwd = std::env::current_dir().expect("current dir");
    let mut config = pnpm_config::Config::new();
    config.enable_global_virtual_store = true;
    config.global_virtual_store_dir = cwd.join("store/links");
    config.install_state_dir = cwd.join("node_modules/.pnpm");

    let snapshot_key = "dep1@1.0.0(dep2@2.0.0)".parse::<PackageKey>().unwrap();
    let snapshots = HashMap::from([(snapshot_key.clone(), SnapshotEntry::default())]);
    let layout = VirtualStoreLayout::new(&config, None, Some(&snapshots), None, None, None);

    let root_manifest = manifest("root");
    let project_manifests = vec![(cwd.clone(), &root_manifest)];
    let package_map = lockfile_to_package_map(
        &Lockfile {
            importers: HashMap::from([(
                ".".to_string(),
                ProjectSnapshot {
                    dependencies: Some(deps(&[("dep1", "1.0.0(dep2@2.0.0)")])),
                    ..ProjectSnapshot::default()
                },
            )]),
            packages: Some(HashMap::from([(snapshot_key.without_peer(), package_metadata())])),
            snapshots: Some(snapshots),
            ..empty_lockfile()
        },
        &PackageMapOptions {
            lockfile_dir: &cwd,
            modules_dir: &cwd.join("node_modules"),
            package_map_type: pnpm_config::NodePackageMapType::Standard,
            layout: &layout,
            project_manifests: &project_manifests,
        },
    );

    let snapshot_url = &package_map.packages["dep1@1.0.0(dep2@2.0.0)"].url;
    assert!(
        snapshot_url.contains("store/links/") && snapshot_url.contains("/dep1/1.0.0/"),
        "snapshot entry must use the GVS slot, got {snapshot_url:?}",
    );
    assert!(
        !package_map.packages.contains_key("dep1@1.0.0"),
        "the peer-stripped key has no slot of its own, got {:?}",
        package_map.packages.keys().collect::<Vec<_>>(),
    );
    assert_eq!(
        package_map.packages["."].dependencies.get("dep1").map(String::as_str),
        Some("dep1@1.0.0(dep2@2.0.0)"),
    );
}

#[test]
fn link_target_id_uses_link_prefix_when_relative_path_cannot_be_computed() {
    let dir = PathBuf::from("/outside/store/pkg");
    assert_eq!(link_target_id(None, &dir), "link:/outside/store/pkg");
}

#[test]
fn lockfile_package_map_loose_mode_includes_physical_ancestor_dependencies() {
    let cwd = std::env::current_dir().expect("current dir");
    let layout = VirtualStoreLayout::legacy(cwd.join("node_modules/.pnpm"), 120);
    let root_manifest = manifest("root");
    let project_manifests = vec![(cwd.clone(), &root_manifest)];
    let lockfile = Lockfile {
        importers: HashMap::from([(
            ".".to_string(),
            ProjectSnapshot {
                dependencies: Some(deps(&[("dep1", "1.0.0"), ("linked", "link:packages/linked")])),
                ..ProjectSnapshot::default()
            },
        )]),
        snapshots: Some(HashMap::from([("dep1@1.0.0".parse().unwrap(), SnapshotEntry::default())])),
        ..empty_lockfile()
    };
    let standard_package_map = lockfile_to_package_map(
        &lockfile,
        &PackageMapOptions {
            lockfile_dir: &cwd,
            modules_dir: &cwd.join("node_modules"),
            package_map_type: pnpm_config::NodePackageMapType::Standard,
            layout: &layout,
            project_manifests: &project_manifests,
        },
    );
    let loose_package_map = lockfile_to_package_map(
        &lockfile,
        &PackageMapOptions {
            lockfile_dir: &cwd,
            modules_dir: &cwd.join("node_modules"),
            package_map_type: pnpm_config::NodePackageMapType::Loose,
            layout: &layout,
            project_manifests: &project_manifests,
        },
    );

    assert_eq!(
        standard_package_map.packages["dep1@1.0.0"].dependencies,
        BTreeMap::from([("dep1".to_string(), "dep1@1.0.0".to_string())]),
    );
    assert_eq!(
        loose_package_map.packages["dep1@1.0.0"].dependencies,
        BTreeMap::from([
            ("dep1".to_string(), "dep1@1.0.0".to_string()),
            ("linked".to_string(), "packages/linked".to_string()),
        ]),
    );
}

#[test]
fn hoisted_package_map_loose_mode_includes_physical_ancestor_dependencies() {
    let cwd = std::env::current_dir().expect("current dir");
    let root_modules_dir = cwd.join("node_modules");
    let dep1_dir = root_modules_dir.join("dep1");
    let root_manifest = manifest("root");
    let project_manifests = vec![(cwd.clone(), &root_manifest)];
    let mut graph = LockfileToDepGraphResult::default();
    graph.direct_dependencies_by_importer_id.insert(
        ".".to_string(),
        BTreeMap::from([("dep1".to_string(), dep1_dir.clone())]),
    );
    graph.graph.insert(dep1_dir.clone(), graph_node("dep1", "1.0.0", &dep1_dir));
    let lockfile = Lockfile {
        importers: HashMap::from([(
            ".".to_string(),
            ProjectSnapshot {
                dependencies: Some(deps(&[("dep1", "1.0.0"), ("linked", "link:packages/linked")])),
                ..ProjectSnapshot::default()
            },
        )]),
        snapshots: Some(HashMap::from([("dep1@1.0.0".parse().unwrap(), SnapshotEntry::default())])),
        ..empty_lockfile()
    };

    let package_map = dependencies_graph_to_package_map(
        &lockfile,
        &graph,
        &HoistedPackageMapOptions {
            lockfile_dir: &cwd,
            modules_dir: &root_modules_dir,
            package_map_type: pnpm_config::NodePackageMapType::Loose,
            project_manifests: &project_manifests,
        },
    );

    assert_eq!(
        package_map.packages["dep1"].dependencies,
        BTreeMap::from([
            ("dep1".to_string(), "dep1".to_string()),
            ("linked".to_string(), "../packages/linked".to_string()),
        ]),
    );
}

#[test]
fn hoisted_package_map_standard_mode_uses_declared_importer_dependencies_only() {
    let cwd = std::env::current_dir().expect("current dir");
    let root_modules_dir = cwd.join("node_modules");
    let dep1_dir = root_modules_dir.join("dep1");
    let dep2_dir = root_modules_dir.join("dep2");
    let root_manifest = manifest("root");
    let project_manifests = vec![(cwd.clone(), &root_manifest)];
    let mut graph = LockfileToDepGraphResult::default();
    graph.graph.insert(dep1_dir.clone(), graph_node("dep1", "1.0.0", &dep1_dir));
    graph.graph.insert(dep2_dir.clone(), graph_node("dep2", "1.0.0", &dep2_dir));
    let lockfile = Lockfile {
        importers: HashMap::from([(
            ".".to_string(),
            ProjectSnapshot {
                dependencies: Some(deps(&[("dep1", "1.0.0")])),
                ..ProjectSnapshot::default()
            },
        )]),
        snapshots: Some(HashMap::from([
            ("dep1@1.0.0".parse().unwrap(), SnapshotEntry::default()),
            ("dep2@1.0.0".parse().unwrap(), SnapshotEntry::default()),
        ])),
        ..empty_lockfile()
    };

    let standard_package_map = dependencies_graph_to_package_map(
        &lockfile,
        &graph,
        &HoistedPackageMapOptions {
            lockfile_dir: &cwd,
            modules_dir: &root_modules_dir,
            package_map_type: pnpm_config::NodePackageMapType::Standard,
            project_manifests: &project_manifests,
        },
    );
    let loose_package_map = dependencies_graph_to_package_map(
        &lockfile,
        &graph,
        &HoistedPackageMapOptions {
            lockfile_dir: &cwd,
            modules_dir: &root_modules_dir,
            package_map_type: pnpm_config::NodePackageMapType::Loose,
            project_manifests: &project_manifests,
        },
    );

    assert_eq!(
        standard_package_map.packages["."].dependencies,
        BTreeMap::from([
            ("dep1".to_string(), "dep1".to_string()),
            ("root".to_string(), ".".to_string()),
        ]),
    );
    assert_eq!(
        loose_package_map.packages["."].dependencies,
        BTreeMap::from([
            ("dep1".to_string(), "dep1".to_string()),
            ("dep2".to_string(), "dep2".to_string()),
            ("root".to_string(), ".".to_string()),
        ]),
    );
}

#[test]
fn package_map_node_options_replaces_existing_package_map_option() {
    assert_eq!(
        make_node_package_map_option(
            Path::new("/repo/node_modules/.package-map.json"),
            Some("--require ./hook.cjs --experimental-package-map=old.json --trace-warnings"),
        ),
        "--require ./hook.cjs --trace-warnings --experimental-package-map=/repo/node_modules/.package-map.json",
    );
    assert_eq!(
        make_node_package_map_option(
            Path::new("/repo with spaces/node_modules/.package-map.json"),
            Some("--experimental-package-map old.json"),
        ),
        r#"--experimental-package-map="/repo with spaces/node_modules/.package-map.json""#,
    );
    // A backslash path (e.g. Windows) must be quoted and the separators escaped
    // so Node's NODE_OPTIONS parser does not consume them as escapes.
    assert_eq!(
        make_node_package_map_option(
            Path::new(r"C:\repo\node_modules\.package-map.json"),
            Some(""),
        ),
        r#"--experimental-package-map="C:\\repo\\node_modules\\.package-map.json""#,
    );
    // An existing flag whose quoted path contains an escaped quote must be
    // stripped in full, so the rebuilt NODE_OPTIONS is not corrupted.
    assert_eq!(
        make_node_package_map_option(
            Path::new("/new/.package-map.json"),
            Some(r#"--experimental-package-map="/quo\"te/old.json" --inspect"#),
        ),
        "--inspect --experimental-package-map=/new/.package-map.json",
    );
}

#[test]
fn pnp_node_options_preserve_existing_options_and_quote_the_loader_path() {
    assert_eq!(
        make_node_require_option(Path::new("/repo/.pnp.cjs"), Some("--max-old-space-size=4096")),
        "--max-old-space-size=4096 --require=/repo/.pnp.cjs",
    );
    assert_eq!(
        make_node_require_option(Path::new("/repo with spaces/.pnp.cjs"), Some("")),
        r#"--require="/repo with spaces/.pnp.cjs""#,
    );
    assert_eq!(
        make_node_require_option(Path::new(r"C:\repo\.pnp.cjs"), Some("")),
        r#"--require="C:\\repo\\.pnp.cjs""#,
    );
}

#[test]
fn link_target_id_uses_link_prefix_for_paths_above_the_lockfile_dir() {
    let dir = PathBuf::from("/outside/pkg");
    assert_eq!(link_target_id(Some(PathBuf::from("../outside/pkg")), &dir), "link:/outside/pkg");
}

#[test]
fn relative_url_uses_a_file_url_when_relative_path_cannot_be_computed() {
    assert_eq!(
        absolute_package_url(Path::new("/outside/pkg with space")),
        "file:///outside/pkg%20with%20space",
    );
}

#[test]
fn relative_url_keeps_same_volume_paths_relative() {
    assert_eq!(
        to_relative_url(
            Path::new("/workspace/node_modules"),
            Path::new("/workspace/node_modules/.pnpm/foo")
        ),
        "./.pnpm/foo",
    );
}

fn manifest(name: &str) -> PackageManifest {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut manifest = PackageManifest::create_if_needed(dir.path().join("package.json"))
        .expect("create package manifest");
    manifest.value_mut()["name"] = serde_json::json!(name);
    manifest
}

/// A metadata record whose value the package-map builder never inspects,
/// only the `packages:` key it is filed under matters.
fn package_metadata() -> PackageMetadata {
    PackageMetadata {
        specifiers: None,
        resolution: LockfileResolution::Tarball(TarballResolution {
            tarball: String::new(),
            integrity: None,
            revision: None,
            git_hosted: None,
            path: None,
        }),
        version: None,
        engines: None,
        cpu: None,
        os: None,
        libc: None,
        deprecated: None,
        has_bin: None,
        prepare: None,
        bundled_dependencies: None,
        peer_dependencies: None,
        peer_dependencies_meta: None,
    }
}

fn deps(entries: &[(&str, &str)]) -> ResolvedDependencyMap {
    entries
        .iter()
        .map(|(alias, version)| {
            (
                pkg(alias),
                ResolvedDependencySpec {
                    specifier: (*version).to_string(),
                    version: (*version).parse().unwrap(),
                },
            )
        })
        .collect()
}

fn snapshot_deps(entries: &[(&str, &str)]) -> SnapshotEntry {
    SnapshotEntry { dependencies: Some(snapshot_dep_map(entries)), ..SnapshotEntry::default() }
}

fn snapshot_optional_deps(entries: &[(&str, &str)]) -> SnapshotEntry {
    SnapshotEntry {
        optional_dependencies: Some(snapshot_dep_map(entries)),
        ..SnapshotEntry::default()
    }
}

fn snapshot_dep_map(entries: &[(&str, &str)]) -> HashMap<PkgName, SnapshotDepRef> {
    entries
        .iter()
        .map(|(alias, version)| (pkg(alias), version.parse().unwrap()))
        .collect()
}

fn pkg(name: &str) -> PkgName {
    name.parse().unwrap()
}

fn empty_lockfile() -> Lockfile {
    Lockfile {
        lockfile_version: LockfileVersion::<9>::try_from(ComVer { major: 9, minor: 0 }).unwrap(),
        settings: None,
        catalogs: None,
        overrides: None,
        package_extensions_checksum: None,
        pnpmfile_checksum: None,
        ignored_optional_dependencies: None,
        patched_dependencies: None,
        importers: HashMap::new(),
        packages: None,
        snapshots: None,
        time: None,
        extra: pnpm_lockfile::LockfileExtra::default(),
    }
}

fn graph_node(name: &str, version: &str, dir: &Path) -> DependenciesGraphNode {
    let key: PackageKey = format!("{name}@{version}").parse().unwrap();
    DependenciesGraphNode {
        package: crate::HoistedPackageMetadata {
            dep_path: DepPath::from(key.to_string()),
            pkg_id_with_patch_hash: PkgIdWithPatchHash::from(key.to_string()),
            name: name.to_string(),
            version: version.to_string(),
            has_bin: false,
            has_bundled_dependencies: false,
            patch: None,
            resolution: LockfileResolution::Tarball(TarballResolution {
                tarball: String::new(),
                integrity: None,
                revision: None,
                git_hosted: None,
                path: None,
            }),
        },
        alias: Some(name.to_string()),
        dir: dir.to_path_buf(),
        modules: dir
            .parent()
            .expect("package dir has parent")
            .to_path_buf(),
        optional: false,
        optional_dependencies: BTreeSet::new(),
        present: false,
        children: BTreeMap::new(),
    }
}

#[test]
fn execution_finds_the_package_map_in_the_lockfile_directory() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let lockfile_dir = temp.path().join("lockfiles");
    for modules_dir in [
        lockfile_dir.join("vendor"),
        lockfile_dir.join("../vendor"),
        temp.path().join("absolute/vendor"),
    ] {
        std::fs::create_dir_all(&modules_dir).unwrap();
        let map_path = modules_dir.join(super::PACKAGE_MAP_FILENAME);
        std::fs::write(&map_path, "{}").unwrap();
        let config = pnpm_config::Config {
            workspace_dir: Some(workspace.clone()),
            lockfile_dir: Some(lockfile_dir.clone()),
            modules_dir,
            node_package_map_mode: pnpm_config::NodePackageMapMode::Load,
            ..Default::default()
        };
        assert_eq!(super::package_map_path_for_execution(&config, &workspace), Some(map_path));
    }
}

#[test]
fn a_project_cannot_import_its_tool() {
    let cwd = std::env::current_dir().expect("current dir");
    let layout = VirtualStoreLayout::legacy(cwd.join("node_modules/.pnpm"), 120);
    let package_map = lockfile_to_package_map(
        &Lockfile {
            importers: HashMap::from([(
                ".".to_string(),
                ProjectSnapshot {
                    dev_dependencies: Some(deps(&[("cli", "1.0.0"), ("lib", "1.0.0")])),
                    dependencies_meta: Some(serde_json::json!({ "cli": { "tool": true } })),
                    ..ProjectSnapshot::default()
                },
            )]),
            snapshots: Some(HashMap::from([
                ("cli@1.0.0".parse().unwrap(), SnapshotEntry::default()),
                ("lib@1.0.0".parse().unwrap(), SnapshotEntry::default()),
            ])),
            ..empty_lockfile()
        },
        &PackageMapOptions {
            lockfile_dir: &cwd,
            modules_dir: &cwd.join("node_modules"),
            package_map_type: pnpm_config::NodePackageMapType::Standard,
            layout: &layout,
            project_manifests: &[],
        },
    );

    let package_map = serde_json::to_value(&package_map).expect("serialize package map");
    assert_eq!(
        package_map["packages"]["."]["dependencies"],
        serde_json::json!({ "lib": "lib@1.0.0" }),
    );
    assert!(package_map["packages"]["cli@1.0.0"].is_object(), "{package_map}");
}
