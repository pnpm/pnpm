//! Unit tests for the hoist algorithm.
//!
//! These exercise [`super::get_hoisted_dependencies`] in isolation
//! against synthetic graphs, the full install integration tests live
//! in `crates/package-manager/tests/` and `crates/cli/tests/`.

mod external_virtual_store;

use super::{
    DirectDepsByImporter,
    HoistGraphNode,
    HoistInputs,
    HoistedDependencies,
    build_direct_deps_by_importer,
    build_hoist_graph,
    get_hoisted_dependencies,
};
use indexmap::IndexMap;
use pnpm_lockfile::{
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    PkgName,
    PkgVerPeer,
    ProjectSnapshot,
    RegistryResolution,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
    SnapshotDepRef,
    SnapshotEntry,
};
use pnpm_matcher::create_matcher;
use pnpm_modules_yaml::HoistKind;
use pnpm_package_manifest::DependencyGroup;
use pretty_assertions::assert_eq;
use ssri::Integrity;
use std::collections::{
    HashMap,
    HashSet,
};

fn name(text: &str) -> PkgName {
    PkgName::parse(text).expect("parse pkg name")
}

fn ver(text: &str) -> PkgVerPeer {
    text.parse().expect("parse PkgVerPeer")
}

fn key(name_text: &str, version: &str) -> PackageKey {
    PackageKey::new(name(name_text), ver(version))
}

fn integrity() -> Integrity {
    "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
        .parse()
        .expect("parse integrity")
}

fn metadata(has_bin: bool) -> PackageMetadata {
    PackageMetadata {
        specifiers: None,
        resolution: LockfileResolution::Registry(RegistryResolution {
            integrity: integrity(),
            revision: None,
        }),
        version: None,
        engines: None,
        cpu: None,
        os: None,
        libc: None,
        deprecated: None,
        has_bin: Some(has_bin),
        prepare: None,
        bundled_dependencies: None,
        peer_dependencies: None,
        peer_dependencies_meta: None,
    }
}

fn pats<const LEN: usize>(patterns: [&str; LEN]) -> Vec<String> {
    patterns
        .iter()
        .map(std::string::ToString::to_string)
        .collect()
}

/// `(alias, dep_name, dep_version)` triple describing one entry in
/// a snapshot's dependency map. `alias == dep_name` for plain deps;
/// `alias != dep_name` denotes an npm-alias.
type LockfileDataDep<'a> = (&'a str, &'a str, &'a str);

/// `(name, version, dependencies, has_bin)` row describing one
/// snapshot entry to be assembled by [`make_lockfile_data`].
type LockfileDataRow<'a> = (&'a str, &'a str, &'a [LockfileDataDep<'a>], bool);

/// Helper: build (snapshots, packages) from a flat list of
/// `(name, ver, deps_by_alias_to_(name,ver), has_bin)` tuples.
fn make_lockfile_data(
    rows: &[LockfileDataRow<'_>],
) -> (HashMap<PackageKey, SnapshotEntry>, HashMap<PackageKey, PackageMetadata>) {
    let mut snapshots: HashMap<PackageKey, SnapshotEntry> = HashMap::new();
    let mut packages: HashMap<PackageKey, PackageMetadata> = HashMap::new();
    for (n, v, deps, has_bin) in rows {
        let pkg_key = key(n, v);
        let mut dep_map: HashMap<PkgName, SnapshotDepRef> = HashMap::new();
        for (alias, dep_name, dep_ver) in *deps {
            let dep_alias = name(alias);
            let dep_ref = if alias == dep_name {
                SnapshotDepRef::Plain(ver(dep_ver))
            } else {
                // npm-alias: alias != target name
                SnapshotDepRef::Alias(PackageKey::new(name(dep_name), ver(dep_ver)))
            };
            dep_map.insert(dep_alias, dep_ref);
        }
        let snapshot = SnapshotEntry {
            dependencies: if dep_map.is_empty() { None } else { Some(dep_map) },
            ..Default::default()
        };
        snapshots.insert(pkg_key.clone(), snapshot);
        packages.insert(pkg_key, metadata(*has_bin));
    }
    (snapshots, packages)
}

fn root_direct_deps(pairs: &[(&str, &str, &str)]) -> DirectDepsByImporter {
    let mut deps = IndexMap::new();
    for (alias, n, v) in pairs {
        deps.insert(alias.to_string(), key(n, v));
    }
    IndexMap::from([(".".to_string(), deps)])
}

#[test]
fn empty_graph_returns_none() {
    let graph: HashMap<PackageKey, HoistGraphNode> = HashMap::new();
    let direct = DirectDepsByImporter::new();
    let skipped: HashSet<PackageKey> = HashSet::new();
    let input = HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    };
    assert!(get_hoisted_dependencies(&input).is_none());
}

#[test]
fn star_pattern_hoists_all_transitives_privately() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("a", "1.0.0", &[("b", "b", "1.0.0")], false),
        ("b", "1.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct = root_direct_deps(&[("a", "a", "1.0.0")]);
    let skipped = HashSet::new();
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    assert_eq!(
        kinds_for(&result.hoisted_dependencies, "b@1.0.0"),
        vec![("b".to_string(), HoistKind::Private)],
    );
    assert!(
        !result.hoisted_dependencies.contains_key("a@1.0.0"),
        "direct deps must not be hoisted: {:?}",
        result.hoisted_dependencies.get("a@1.0.0"),
    );
}

#[test]
fn star_public_pattern_hoists_all_publicly() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("a", "1.0.0", &[("b", "b", "1.0.0")], false),
        ("b", "1.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct = root_direct_deps(&[("a", "a", "1.0.0")]);
    let skipped = HashSet::new();
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&[]),
        public_pattern: create_matcher(&pats(["*"])),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    assert_eq!(
        kinds_for(&result.hoisted_dependencies, "b@1.0.0"),
        vec![("b".to_string(), HoistKind::Public)],
    );
}

#[test]
fn public_pattern_wins_ties() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("eslint-x", "1.0.0", &[("eslint-y", "eslint-y", "1.0.0")], false),
        ("eslint-y", "1.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct = root_direct_deps(&[("eslint-x", "eslint-x", "1.0.0")]);
    let skipped = HashSet::new();
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&pats(["*eslint*"])),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    assert_eq!(
        kinds_for(&result.hoisted_dependencies, "eslint-y@1.0.0"),
        vec![("eslint-y".to_string(), HoistKind::Public)],
    );
}

#[test]
fn negation_pattern_excludes_alias() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("a", "1.0.0", &[("banned", "banned", "1.0.0"), ("ok", "ok", "1.0.0")], false),
        ("banned", "1.0.0", &[], false),
        ("ok", "1.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct = root_direct_deps(&[("a", "a", "1.0.0")]);
    let skipped = HashSet::new();
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&pats(["*", "!banned"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    assert!(result.hoisted_dependencies.contains_key("ok@1.0.0"));
    assert!(
        !result.hoisted_dependencies.contains_key("banned@1.0.0"),
        "banned must be excluded by `!banned` ignore pattern",
    );
}

#[test]
fn first_seen_wins_per_alias() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("a", "1.0.0", &[("shared", "shared", "1.0.0")], false),
        ("b", "1.0.0", &[("shared", "shared", "2.0.0")], false),
        ("shared", "1.0.0", &[], false),
        ("shared", "2.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct = root_direct_deps(&[("a", "a", "1.0.0"), ("b", "b", "1.0.0")]);
    let skipped = HashSet::new();
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    assert!(result.hoisted_dependencies.contains_key("shared@1.0.0"));
    assert!(
        !result.hoisted_dependencies.contains_key("shared@2.0.0"),
        "second-seen alias must not be hoisted",
    );
}

#[test]
fn traversal_matches_pnpm_graph_walker_ownership() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("a", "1.0.0", &[("x", "x", "1.0.0")], false),
        ("x", "1.0.0", &[("z", "z", "1.0.0")], false),
        ("z", "1.0.0", &[("aaa-shared", "aaa-shared", "1.0.0")], false),
        ("aaa-shared", "1.0.0", &[("choice", "chosen-through-shared", "1.0.0")], false),
        ("b", "1.0.0", &[("y", "y", "1.0.0")], false),
        (
            "y",
            "1.0.0",
            &[("aaa-shared", "aaa-shared", "1.0.0"), ("zzz-competitor", "zzz-competitor", "1.0.0")],
            false,
        ),
        ("zzz-competitor", "1.0.0", &[("choice", "chosen-through-competitor", "1.0.0")], false),
        ("chosen-through-shared", "1.0.0", &[], false),
        ("chosen-through-competitor", "1.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct = root_direct_deps(&[("a", "a", "1.0.0"), ("b", "b", "1.0.0")]);
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &HashSet::new(),
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    let choices: Vec<_> = result.hoisted_dependencies
        .keys()
        .filter(|key| key.starts_with("chosen-through-"))
        .map(String::as_str)
        .collect();
    dbg!(&choices);
    assert_eq!(choices, vec!["chosen-through-competitor@1.0.0"]);
}

#[test]
fn traversal_includes_alias_collisions_from_every_importer() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("shared", "1.0.0", &[("from-one", "from-one", "1.0.0")], false),
        ("shared", "2.0.0", &[("from-two", "from-two", "1.0.0")], false),
        ("from-one", "1.0.0", &[], false),
        ("from-two", "1.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct = IndexMap::from([
        (".".to_string(), IndexMap::from([("shared".to_string(), key("shared", "1.0.0"))])),
        (
            "packages/other".to_string(),
            IndexMap::from([("shared".to_string(), key("shared", "2.0.0"))]),
        ),
    ]);
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &HashSet::new(),
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    let hoisted_keys: Vec<_> = result.hoisted_dependencies
        .keys()
        .map(String::as_str)
        .collect();
    dbg!(&hoisted_keys);
    assert!(hoisted_keys.contains(&"from-one@1.0.0"));
    assert!(hoisted_keys.contains(&"from-two@1.0.0"));
}

#[test]
fn direct_dep_blocks_same_alias_transitive() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("has-shared", "1.0.0", &[("shared", "shared", "2.0.0")], false),
        ("shared", "1.0.0", &[], false),
        ("shared", "2.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct =
        root_direct_deps(&[("has-shared", "has-shared", "1.0.0"), ("shared", "shared", "1.0.0")]);
    let skipped = HashSet::new();
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    assert!(
        !result.hoisted_dependencies.contains_key("shared@2.0.0"),
        "direct-dep `shared@1` must block hoisting of transitive `shared@2`",
    );
}

#[test]
fn skipped_snapshot_is_excluded() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("a", "1.0.0", &[("opt", "opt", "1.0.0")], false),
        ("opt", "1.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct = root_direct_deps(&[("a", "a", "1.0.0")]);
    let mut skipped = HashSet::new();
    skipped.insert(key("opt", "1.0.0"));
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    assert!(
        !result.hoisted_dependencies.contains_key("opt@1.0.0"),
        "skipped snapshot must not appear in hoistedDependencies",
    );
    // The by-node-id map records the entry before the skip check;
    // [`super::symlink_hoisted_dependencies`] is what filters skipped
    // node IDs out of the symlink work (the `graph.get(node_id)` guard
    // alone isn't enough, `build_hoist_graph` only filters by missing
    // metadata, so `graph` contains every snapshot, skipped or not).
    assert!(result.hoisted_dependencies_by_node_id.contains_key(&key("opt", "1.0.0")));
}

/// `symlink_hoisted_dependencies` filters entries whose key is in
/// the skip set. Without the filter, a prod dependency with an
/// optional transitive child would still get a dangling hoist symlink
/// to the child's virtual-store slot, which `CreateVirtualStore`
/// skipped. See PR [#485].
///
/// [#485]: https://github.com/pnpm/pacquet/pull/485
#[test]
fn symlink_skips_dropped_nodes() {
    use crate::VirtualStoreLayout;
    use pnpm_lockfile::PkgName;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let virtual_store_dir = dir.path().join("node_modules/.pacquet");
    let private_hoisted = virtual_store_dir.join("node_modules");
    let public_hoisted = dir.path().join("node_modules");
    std::fs::create_dir_all(&virtual_store_dir).unwrap();

    // Two-node hoist map: `kept@1.0.0` survives, `dropped@1.0.0` is
    // in the skip set. The "graph" entries exist for both (mirroring
    // what `build_hoist_graph` produces in production; it doesn't
    // filter by skip).
    let kept_key = key("kept", "1.0.0");
    let dropped_key = key("dropped", "1.0.0");
    let mut hoisted: HashMap<PackageKey, HashMap<String, HoistKind>> = HashMap::new();
    hoisted.insert(kept_key.clone(), HashMap::from([("kept".to_string(), HoistKind::Private)]));
    hoisted.insert(
        dropped_key.clone(),
        HashMap::from([("dropped".to_string(), HoistKind::Private)]),
    );

    let mut graph: HashMap<PackageKey, HoistGraphNode> = HashMap::new();
    graph.insert(
        kept_key.clone(),
        HoistGraphNode {
            name: PkgName::parse("kept").unwrap(),
            children: IndexMap::new(),
            sort_key: "kept@1.0.0".to_string(),
            has_bin: false,
        },
    );
    graph.insert(
        dropped_key.clone(),
        HoistGraphNode {
            name: PkgName::parse("dropped").unwrap(),
            children: IndexMap::new(),
            sort_key: "dropped@1.0.0".to_string(),
            has_bin: false,
        },
    );

    // Pre-create just the kept snapshot's slot so its symlink has a
    // valid target. The dropped snapshot's slot is intentionally
    // absent, without the skip filter, the symlink pass would try
    // to create a link pointing at it.
    let layout = VirtualStoreLayout::legacy(
        &virtual_store_dir,
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    std::fs::create_dir_all(layout.slot_dir(&kept_key).join("node_modules/kept")).unwrap();

    let mut skipped: HashSet<PackageKey> = HashSet::new();
    skipped.insert(dropped_key);

    super::symlink_hoisted_dependencies(
        &hoisted,
        &[],
        &graph,
        &layout,
        &private_hoisted,
        &public_hoisted,
        &skipped,
    )
    .expect("symlink pass must succeed");

    // Use `symlink_metadata` rather than `exists` because a
    // dangling symlink (the regression) makes `exists()` return
    // false anyway, `exists()` follows the link. Need to detect
    // the symlink itself, not its target.
    assert!(
        std::fs::symlink_metadata(private_hoisted.join("kept")).is_ok(),
        "kept alias must be hoisted (symlink present)",
    );
    assert!(
        std::fs::symlink_metadata(private_hoisted.join("dropped")).is_err(),
        "dropped (skipped) alias must NOT have a hoist symlink, would be dangling",
    );
}

/// A hoisted node whose own (lockfile-derived) name is a path traversal
/// would become the `<slot>/node_modules/<name>` symlink target and
/// escape the store. `symlink_hoisted_dependencies` must reject it.
#[test]
fn symlink_rejects_traversal_node_name() {
    use crate::VirtualStoreLayout;
    use pnpm_lockfile::PkgName;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let virtual_store_dir = dir.path().join("node_modules/.pacquet");
    let private_hoisted = virtual_store_dir.join("node_modules");
    let public_hoisted = dir.path().join("node_modules");
    std::fs::create_dir_all(&virtual_store_dir).unwrap();

    let node_key = key("evil", "1.0.0");
    let mut hoisted: HashMap<PackageKey, HashMap<String, HoistKind>> = HashMap::new();
    hoisted.insert(node_key.clone(), HashMap::from([("evil".to_string(), HoistKind::Private)]));

    let mut graph: HashMap<PackageKey, HoistGraphNode> = HashMap::new();
    graph.insert(
        node_key,
        HoistGraphNode {
            name: PkgName::parse("../../escaped").unwrap(),
            children: IndexMap::new(),
            sort_key: "evil@1.0.0".to_string(),
            has_bin: false,
        },
    );

    let layout = VirtualStoreLayout::legacy(
        &virtual_store_dir,
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let skipped: HashSet<PackageKey> = HashSet::new();

    let result = super::symlink_hoisted_dependencies(
        &hoisted,
        &[],
        &graph,
        &layout,
        &private_hoisted,
        &public_hoisted,
        &skipped,
    );
    assert!(
        matches!(result, Err(crate::SymlinkPackageError::InvalidAlias(_))),
        "a traversal hoisted node name must be rejected; got {result:?}",
    );
    assert!(!dir.path().join("escaped").exists(), "no hoist link may be created outside the store");
}

#[test]
fn symlink_rejects_traversal_workspace_alias() {
    use crate::VirtualStoreLayout;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let virtual_store_dir = dir.path().join("node_modules/.pacquet");
    let private_hoisted = virtual_store_dir.join("node_modules");
    let public_hoisted = dir.path().join("node_modules");
    let project_dir = dir.path().join("packages/project");
    std::fs::create_dir_all(&project_dir).unwrap();

    let layout = VirtualStoreLayout::legacy(
        &virtual_store_dir,
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let workspace_aliases =
        vec![("../outside/project".to_string(), HoistKind::Private, project_dir)];
    let result = super::symlink_hoisted_dependencies(
        &HashMap::new(),
        &workspace_aliases,
        &HashMap::new(),
        &layout,
        &private_hoisted,
        &public_hoisted,
        &HashSet::new(),
    );

    assert!(
        matches!(result, Err(crate::SymlinkPackageError::InvalidAlias(_))),
        "a traversal workspace alias must be rejected; got {result:?}",
    );
    assert!(
        !virtual_store_dir.join("outside").exists(),
        "no workspace hoist parent may be created outside node_modules",
    );
}

#[test]
fn symlink_rejects_workspace_alias_with_symlinked_parent() {
    use crate::VirtualStoreLayout;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let virtual_store_dir = dir.path().join("node_modules/.pacquet");
    let private_hoisted = virtual_store_dir.join("node_modules");
    let public_hoisted = dir.path().join("node_modules");
    let project_dir = dir.path().join("packages/project");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&private_hoisted).unwrap();
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    pnpm_fs::symlink_dir(&outside, &private_hoisted.join("nested")).unwrap();

    let layout = VirtualStoreLayout::legacy(
        &virtual_store_dir,
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let workspace_aliases = vec![("nested/inner".to_string(), HoistKind::Private, project_dir)];
    let result = super::symlink_hoisted_dependencies(
        &HashMap::new(),
        &workspace_aliases,
        &HashMap::new(),
        &layout,
        &private_hoisted,
        &public_hoisted,
        &HashSet::new(),
    );

    assert!(
        matches!(result, Err(crate::SymlinkPackageError::CreateParentDir { .. })),
        "a symlinked workspace hoist parent must be rejected; got {result:?}",
    );
    assert!(
        !outside.join("inner").exists(),
        "no workspace hoist may be created through a symlinked parent",
    );
}

#[test]
fn symlink_rejects_workspace_aliases_with_conflicting_destinations() {
    use crate::VirtualStoreLayout;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let virtual_store_dir = dir.path().join("node_modules/.pacquet");
    let private_hoisted = virtual_store_dir.join("node_modules");
    let public_hoisted = dir.path().join("node_modules");
    let first_project = dir.path().join("packages/first");
    let second_project = dir.path().join("packages/second");
    std::fs::create_dir_all(&first_project).unwrap();
    std::fs::create_dir_all(&second_project).unwrap();

    let layout = VirtualStoreLayout::legacy(
        &virtual_store_dir,
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let workspace_aliases = vec![
        ("nested".to_string(), HoistKind::Private, first_project),
        ("nested/inner".to_string(), HoistKind::Private, second_project),
    ];
    let result = super::symlink_hoisted_dependencies(
        &HashMap::new(),
        &workspace_aliases,
        &HashMap::new(),
        &layout,
        &private_hoisted,
        &public_hoisted,
        &HashSet::new(),
    );

    assert!(
        matches!(result, Err(crate::SymlinkPackageError::InvalidAlias(_))),
        "conflicting workspace destinations must be rejected; got {result:?}",
    );
    assert!(!private_hoisted.exists(), "a rejected plan must not create {private_hoisted:?}");
}

#[test]
fn symlink_creates_fresh_multi_component_hoist_roots() {
    use crate::VirtualStoreLayout;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let layout_root = dir.path().join("fresh/nested");
    let virtual_store_dir = layout_root.join("private/store");
    let private_hoisted = virtual_store_dir.join("node_modules");
    let public_hoisted = layout_root.join("public/node_modules");
    let project_dir = dir.path().join("packages/project");
    std::fs::create_dir_all(&project_dir).unwrap();

    let layout = VirtualStoreLayout::legacy(
        &virtual_store_dir,
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let workspace_aliases = vec![("project".to_string(), HoistKind::Private, project_dir)];
    super::symlink_hoisted_dependencies(
        &HashMap::new(),
        &workspace_aliases,
        &HashMap::new(),
        &layout,
        &private_hoisted,
        &public_hoisted,
        &HashSet::new(),
    )
    .unwrap();

    assert!(private_hoisted.join("project").exists());
    assert!(public_hoisted.is_dir());
}

#[test]
fn symlink_accepts_symlinked_hoist_root_pointing_to_real_directory() {
    use crate::VirtualStoreLayout;
    use tempfile::tempdir;

    for store_path in ["virtual-store", "node_modules/.pnpm"] {
        let dir = tempdir().unwrap();
        let virtual_store_dir = dir.path().join(store_path);
        let private_hoisted = virtual_store_dir.join("node_modules");
        let public_hoisted = dir.path().join("node_modules");
        let project_dir = dir.path().join("packages/project");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        pnpm_fs::symlink_dir(&outside, &public_hoisted).unwrap();

        let layout = VirtualStoreLayout::legacy(
            &virtual_store_dir,
            usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
        );
        let workspace_aliases = vec![("project".to_string(), HoistKind::Public, project_dir)];
        super::symlink_hoisted_dependencies(
            &HashMap::new(),
            &workspace_aliases,
            &HashMap::new(),
            &layout,
            &private_hoisted,
            &public_hoisted,
            &HashSet::new(),
        )
        .unwrap();

        assert!(outside.join("project").exists());
    }
}

#[test]
fn symlink_rejects_symlinked_hoist_root_pointing_to_file() {
    use crate::VirtualStoreLayout;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let virtual_store_dir = dir.path().join("node_modules/.pnpm");
    let private_hoisted = virtual_store_dir.join("node_modules");
    let public_hoisted = dir.path().join("node_modules");
    let project_dir = dir.path().join("packages/project");
    let outside_file = dir.path().join("outside_file");
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::write(&outside_file, b"not a dir").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside_file, &public_hoisted).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&outside_file, &public_hoisted).unwrap();

    let layout = VirtualStoreLayout::legacy(
        &virtual_store_dir,
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let workspace_aliases = vec![("project".to_string(), HoistKind::Public, project_dir)];
    let result = super::symlink_hoisted_dependencies(
        &HashMap::new(),
        &workspace_aliases,
        &HashMap::new(),
        &layout,
        &private_hoisted,
        &public_hoisted,
        &HashSet::new(),
    );

    assert!(
        matches!(result, Err(crate::SymlinkPackageError::CreateParentDir { .. })),
        "symlinked hoist root pointing to file must be rejected; got {result:?}",
    );
}

#[test]
fn symlink_rejects_dangling_symlinked_hoist_root() {
    use crate::VirtualStoreLayout;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let virtual_store_dir = dir.path().join("node_modules/.pnpm");
    let private_hoisted = virtual_store_dir.join("node_modules");
    let public_hoisted = dir.path().join("node_modules");
    let project_dir = dir.path().join("packages/project");
    std::fs::create_dir_all(&project_dir).unwrap();
    pnpm_fs::symlink_dir(&dir.path().join("missing"), &public_hoisted).unwrap();

    let layout = VirtualStoreLayout::legacy(
        &virtual_store_dir,
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let workspace_aliases = vec![("project".to_string(), HoistKind::Public, project_dir)];
    let result = super::symlink_hoisted_dependencies(
        &HashMap::new(),
        &workspace_aliases,
        &HashMap::new(),
        &layout,
        &private_hoisted,
        &public_hoisted,
        &HashSet::new(),
    );

    assert!(
        matches!(result, Err(crate::SymlinkPackageError::CreateParentDir { .. })),
        "dangling symlinked hoist root must be rejected; got {result:?}",
    );
    assert!(!dir.path().join("missing").exists());
}

#[test]
fn symlink_accepts_symlinked_external_virtual_store() {
    use crate::VirtualStoreLayout;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let outside = dir.path().join("outside");
    let virtual_store_dir = dir.path().join("store");
    let private_hoisted = virtual_store_dir.join("node_modules");
    let public_hoisted = dir.path().join("project/node_modules");
    let project_dir = dir.path().join("packages/project");
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    pnpm_fs::symlink_dir(&outside, &virtual_store_dir).unwrap();

    let layout = VirtualStoreLayout::legacy(
        &virtual_store_dir,
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let workspace_aliases = vec![("project".to_string(), HoistKind::Private, project_dir)];
    super::symlink_hoisted_dependencies(
        &HashMap::new(),
        &workspace_aliases,
        &HashMap::new(),
        &layout,
        &private_hoisted,
        &public_hoisted,
        &HashSet::new(),
    )
    .unwrap();

    assert!(outside.join("node_modules/project").exists());
}

#[test]
fn symlink_refuses_symlinked_private_hoist_ancestor() {
    use crate::VirtualStoreLayout;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let public_hoisted = dir.path().join("node_modules");
    let virtual_store_dir = public_hoisted.join(".pacquet");
    let private_hoisted = virtual_store_dir.join("node_modules");
    let project_dir = dir.path().join("packages/project");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&public_hoisted).unwrap();
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    pnpm_fs::symlink_dir(&outside, &virtual_store_dir).unwrap();

    let layout = VirtualStoreLayout::legacy(
        &virtual_store_dir,
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let workspace_aliases = vec![("project".to_string(), HoistKind::Private, project_dir)];
    let error = super::symlink_hoisted_dependencies(
        &HashMap::new(),
        &workspace_aliases,
        &HashMap::new(),
        &layout,
        &private_hoisted,
        &public_hoisted,
        &HashSet::new(),
    )
    .unwrap_err();

    assert!(
        matches!(error, crate::SymlinkPackageError::CreateParentDir { .. }),
        "symlinked ancestor below the public hoist root must be refused",
    );
    assert!(!outside.join("node_modules/project").exists());
}

#[test]
fn private_hoist_with_bins_collected_for_bin_link() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("a", "1.0.0", &[("with-bin", "with-bin", "1.0.0"), ("no-bin", "no-bin", "1.0.0")], false),
        ("with-bin", "1.0.0", &[], true),
        ("no-bin", "1.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct = root_direct_deps(&[("a", "a", "1.0.0")]);
    let skipped = HashSet::new();
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    let bin_aliases: Vec<&str> = result.hoisted_aliases_with_bins
        .iter()
        .map(|(alias, _)| alias.as_str())
        .collect();
    dbg!(&bin_aliases);
    assert!(bin_aliases.contains(&"with-bin"));
    assert!(!bin_aliases.contains(&"no-bin"));
    let (_, with_bin_key) = &result.hoisted_aliases_with_bins[0];
    assert_eq!(with_bin_key.to_string(), "with-bin@1.0.0");
}

#[test]
fn public_hoist_does_not_contribute_to_bin_aliases() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("a", "1.0.0", &[("eslint-bin", "eslint-bin", "1.0.0")], false),
        ("eslint-bin", "1.0.0", &[], true),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let direct = root_direct_deps(&[("a", "a", "1.0.0")]);
    let skipped = HashSet::new();
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&[]),
        public_pattern: create_matcher(&pats(["*eslint*"])),
        hoisted_workspace_packages: None,
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    assert!(result.hoisted_aliases_with_bins.is_empty());
}

#[test]
fn build_direct_deps_by_importer_collects_from_importers() {
    let mut importers: HashMap<String, ProjectSnapshot> = HashMap::new();
    let mut deps: ResolvedDependencyMap = HashMap::new();
    deps.insert(
        name("a"),
        ResolvedDependencySpec { specifier: "^1".to_string(), version: ver("1.0.0").into() },
    );
    importers.insert(
        ".".to_string(),
        ProjectSnapshot { dependencies: Some(deps), ..Default::default() },
    );

    let result = build_direct_deps_by_importer(
        &importers,
        [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional],
    );
    let dot = result.get(".").expect("root importer present");
    assert_eq!(dot.get("a"), Some(&key("a", "1.0.0")));
}

#[test]
fn build_direct_deps_by_importer_uses_caller_precedence() {
    let alias = name("shared");
    let project_snapshot = ProjectSnapshot {
        dependencies: Some(HashMap::from([(
            alias.clone(),
            ResolvedDependencySpec { specifier: "1.0.0".to_string(), version: ver("1.0.0").into() },
        )])),
        dev_dependencies: Some(HashMap::from([(
            alias,
            ResolvedDependencySpec { specifier: "2.0.0".to_string(), version: ver("2.0.0").into() },
        )])),
        ..Default::default()
    };
    let importers = HashMap::from([(".".to_string(), project_snapshot)]);

    let prod_first =
        build_direct_deps_by_importer(&importers, [DependencyGroup::Prod, DependencyGroup::Dev]);
    let dev_first =
        build_direct_deps_by_importer(&importers, [DependencyGroup::Dev, DependencyGroup::Prod]);

    assert_eq!(prod_first["."]["shared"], key("shared", "1.0.0"));
    assert_eq!(dev_first["."]["shared"], key("shared", "2.0.0"));
}

#[test]
fn build_hoist_graph_walks_dependencies() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("a", "1.0.0", &[("b", "b", "1.0.0")], true),
        ("b", "1.0.0", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    let a_node = graph
        .get(&key("a", "1.0.0"))
        .expect("a node");
    assert_eq!(a_node.children.get("b"), Some(&key("b", "1.0.0")));
    assert!(a_node.has_bin);

    let b_node = graph
        .get(&key("b", "1.0.0"))
        .expect("b node");
    assert!(b_node.children.is_empty());
    assert!(!b_node.has_bin);
}

#[test]
fn update_stale_hoist_symlink_replaces_virtual_store_resident_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let virtual_store_dir = dir.path().join("store/links");
    std::fs::create_dir_all(&virtual_store_dir).unwrap();
    let install_state_dir = dir.path().join("node_modules/.pnpm");
    std::fs::create_dir_all(&install_state_dir).unwrap();
    let private_hoisted = install_state_dir.join("node_modules");
    std::fs::create_dir_all(&private_hoisted).unwrap();

    let dep_dir = virtual_store_dir.join("@scope/name/1.0.0/hash/node_modules/@scope/name");
    std::fs::create_dir_all(&dep_dir).unwrap();
    let dest = private_hoisted.join("stale-dep");

    let stale_target = virtual_store_dir.join("old-dep/node_modules/old-dep");
    std::fs::create_dir_all(stale_target.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&stale_target).unwrap();
    pnpm_fs::symlink_dir(&stale_target, &dest).unwrap();

    crate::hoist::symlinks::update_stale_hoist_symlink(
        &dep_dir,
        &dest,
        &crate::VirtualStoreLayout::legacy(virtual_store_dir.clone(), usize::MAX),
        &install_state_dir,
    )
    .expect("should replace virtual-store-resident symlink");

    let new_target_raw = std::fs::read_link(&dest).unwrap();
    let new_target_abs = pnpm_fs::lexical_normalize(
        &dest
            .parent()
            .unwrap()
            .join(&new_target_raw),
    );
    assert!(
        pnpm_fs::is_subdir(&virtual_store_dir, &new_target_abs),
        "stale symlink should be replaced with new target under virtual store dir; \
         readlink returned {new_target_raw:?} → {new_target_abs:?}, expected under {virtual_store_dir:?}",
    );
}

#[test]
fn update_stale_hoist_symlink_replaces_internal_pnpm_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let virtual_store_dir = dir.path().join("store/links");
    std::fs::create_dir_all(&virtual_store_dir).unwrap();
    let install_state_dir = dir.path().join("node_modules/.pnpm");
    std::fs::create_dir_all(&install_state_dir).unwrap();
    let private_hoisted = install_state_dir.join("node_modules");
    std::fs::create_dir_all(&private_hoisted).unwrap();

    let dep_dir = virtual_store_dir.join("@scope/new-pkg/2.0.0/hash/node_modules/@scope/new-pkg");
    std::fs::create_dir_all(&dep_dir).unwrap();
    let dest = private_hoisted.join("stale-internal-dep");

    let stale_target = install_state_dir.join("old-pkg/node_modules/old-pkg");
    std::fs::create_dir_all(stale_target.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&stale_target).unwrap();
    pnpm_fs::symlink_dir(&stale_target, &dest).unwrap();

    crate::hoist::symlinks::update_stale_hoist_symlink(
        &dep_dir,
        &dest,
        &crate::VirtualStoreLayout::legacy(virtual_store_dir.clone(), usize::MAX),
        &install_state_dir,
    )
    .expect("should replace internal-pnpm-resident symlink");

    let new_target_raw = std::fs::read_link(&dest).unwrap();
    let new_target_abs = pnpm_fs::lexical_normalize(
        &dest
            .parent()
            .unwrap()
            .join(&new_target_raw),
    );
    assert!(
        pnpm_fs::is_subdir(&virtual_store_dir, &new_target_abs),
        "stale symlink should be replaced with new target under virtual store dir; \
         readlink returned {new_target_raw:?} → {new_target_abs:?}, expected under {virtual_store_dir:?}",
    );
}

#[test]
fn update_stale_hoist_symlink_preserves_external_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let virtual_store_dir = dir.path().join("store/links");
    std::fs::create_dir_all(&virtual_store_dir).unwrap();
    let install_state_dir = dir.path().join("node_modules/.pnpm");
    std::fs::create_dir_all(&install_state_dir).unwrap();
    let private_hoisted = install_state_dir.join("node_modules");
    std::fs::create_dir_all(&private_hoisted).unwrap();

    let dep_dir = virtual_store_dir.join("@scope/name/1.0.0/hash/node_modules/@scope/name");
    std::fs::create_dir_all(&dep_dir).unwrap();
    let dest = private_hoisted.join("external-dep");

    let external_target = dir.path().join("some-project/node_modules/external-pkg");
    std::fs::create_dir_all(external_target.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&external_target).unwrap();
    pnpm_fs::symlink_dir(&external_target, &dest).unwrap();

    crate::hoist::symlinks::update_stale_hoist_symlink(
        &dep_dir,
        &dest,
        &crate::VirtualStoreLayout::legacy(virtual_store_dir.clone(), usize::MAX),
        &install_state_dir,
    )
    .expect("should preserve external symlink");

    let target = std::fs::read_link(&dest).unwrap();
    let target_abs = dest.parent().unwrap().join(&target);
    assert!(
        pnpm_fs::lexical_normalize(&target_abs) == pnpm_fs::lexical_normalize(&external_target),
        "external symlink must be preserved unchanged",
    );
}

#[test]
fn update_stale_hoist_symlink_preserves_regular_directory() {
    let dir = tempfile::tempdir().unwrap();
    let virtual_store_dir = dir.path().join("store/links");
    std::fs::create_dir_all(&virtual_store_dir).unwrap();
    let install_state_dir = dir.path().join("node_modules/.pnpm");
    std::fs::create_dir_all(&install_state_dir).unwrap();
    let private_hoisted = install_state_dir.join("node_modules");
    std::fs::create_dir_all(&private_hoisted).unwrap();

    let dep_dir = virtual_store_dir.join("@scope/name/1.0.0/hash/node_modules/@scope/name");
    std::fs::create_dir_all(&dep_dir).unwrap();
    let dest = private_hoisted.join("existing-dir-dep");

    std::fs::create_dir(&dest).unwrap();

    crate::hoist::symlinks::update_stale_hoist_symlink(
        &dep_dir,
        &dest,
        &crate::VirtualStoreLayout::legacy(virtual_store_dir.clone(), usize::MAX),
        &install_state_dir,
    )
    .expect("should preserve directory");

    assert!(dest.is_dir(), "regular directory must be preserved");
}

#[cfg(unix)]
#[test]
fn update_stale_hoist_symlink_is_noop_when_already_correct() {
    use std::os::unix::fs::MetadataExt;

    let dir = tempfile::tempdir().unwrap();
    let virtual_store_dir = dir.path().join("store/links");
    std::fs::create_dir_all(&virtual_store_dir).unwrap();
    let install_state_dir = dir.path().join("node_modules/.pnpm");
    std::fs::create_dir_all(&install_state_dir).unwrap();
    let private_hoisted = install_state_dir.join("node_modules");
    std::fs::create_dir_all(&private_hoisted).unwrap();

    let dep_dir = virtual_store_dir.join("@scope/name/1.0.0/hash/node_modules/@scope/name");
    std::fs::create_dir_all(&dep_dir).unwrap();
    let dest = private_hoisted.join("already-correct-dep");
    pnpm_fs::symlink_dir(&dep_dir, &dest).unwrap();

    let ino_before = std::fs::symlink_metadata(&dest).unwrap().ino();

    crate::hoist::symlinks::update_stale_hoist_symlink(
        &dep_dir,
        &dest,
        &crate::VirtualStoreLayout::legacy(virtual_store_dir.clone(), usize::MAX),
        &install_state_dir,
    )
    .expect("should leave an already-correct symlink untouched");

    let ino_after = std::fs::symlink_metadata(&dest).unwrap().ino();
    assert_eq!(
        ino_before, ino_after,
        "an already-correct symlink must not be unlinked and recreated",
    );
}

/// Helper: extract the (alias, kind) pairs at a given snapshot key
/// for assertion purposes. Sorted for stable comparison.
fn kinds_for(map: &HoistedDependencies, key: &str) -> Vec<(String, HoistKind)> {
    let mut pairs: Vec<_> = map
        .get(key)
        .map(|inner| {
            inner
                .iter()
                .map(|(pkg_key, v)| (pkg_key.clone(), *v))
                .collect()
        })
        .unwrap_or_default();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs
}

/// `hoist-workspace-packages`: a named workspace project is placed
/// like a root-level alias (pattern-matched, symlinked to the
/// project dir) but with the lowest precedence (any direct dep wins
/// the name) and without touching `.modules.yaml`'s
/// `hoistedDependencies` (v11 leaves workspace packages out of it
/// too). A placed name claims its alias so an equally-named
/// transitive can't clobber the link.
#[test]
fn workspace_packages_hoist_privately_with_lowest_precedence() {
    let (snapshots, packages) = make_lockfile_data(&[
        ("a", "1.0.0", &[("shadowed", "shadowed", "1.0.0"), ("pkg-b", "pkg-b", "9.9.9")], false),
        ("shadowed", "1.0.0", &[], false),
        ("pkg-b", "9.9.9", &[], false),
    ]);
    let graph = build_hoist_graph(&snapshots, &packages);
    // Root directly depends on `a` and on the name `taken`.
    let direct = root_direct_deps(&[("a", "a", "1.0.0"), ("taken", "a", "1.0.0")]);
    let skipped = HashSet::new();
    let workspace_packages = IndexMap::from([
        // Free name → hoisted to the project dir.
        (
            "pkg-a".to_string(),
            ("packages/pkg-a".to_string(), std::path::PathBuf::from("/ws/packages/pkg-a")),
        ),
        // Name held by a root direct dep → never hoisted.
        (
            "taken".to_string(),
            ("packages/taken".to_string(), std::path::PathBuf::from("/ws/packages/taken")),
        ),
        // Same name as a transitive: the workspace package is placed
        // first (depth −1 beats depth 0) and claims the alias.
        (
            "pkg-b".to_string(),
            ("packages/pkg-b".to_string(), std::path::PathBuf::from("/ws/packages/pkg-b")),
        ),
    ]);
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: Some(&workspace_packages),
        hoist_root_dependencies: false,
    })
    .expect("non-empty graph");

    let mut placed: Vec<(&str, HoistKind, &str)> = result
        .hoisted_workspace_aliases
        .iter()
        .map(|(alias, kind, dir)| (alias.as_str(), *kind, dir.to_str().unwrap()))
        .collect();
    placed.sort_by_key(|(alias, _, _)| *alias);
    assert_eq!(
        placed,
        vec![
            ("pkg-a", HoistKind::Private, "/ws/packages/pkg-a"),
            ("pkg-b", HoistKind::Private, "/ws/packages/pkg-b"),
        ],
        "free names hoist to project dirs; a root direct dep's name never does",
    );
    assert!(
        !result.hoisted_dependencies.contains_key("pkg-b@9.9.9"),
        "workspace-claimed alias must block the transitive: {:?}",
        result.hoisted_dependencies.get("pkg-b@9.9.9"),
    );
    assert_eq!(
        kinds_for(&result.hoisted_dependencies, "packages/pkg-a"),
        vec![("pkg-a".to_string(), HoistKind::Private)],
    );
    assert_eq!(
        kinds_for(&result.hoisted_dependencies, "packages/pkg-b"),
        vec![("pkg-b".to_string(), HoistKind::Private)],
    );
    assert!(!result.hoisted_dependencies.contains_key("packages/taken"));
    // The transitive `shadowed@1.0.0` (a's child) still hoists, the
    // workspace pass doesn't disturb ordinary hoisting.
    assert_eq!(
        kinds_for(&result.hoisted_dependencies, "shadowed@1.0.0"),
        vec![("shadowed".to_string(), HoistKind::Private)],
    );
}

#[test]
fn workspace_packages_with_conflicting_destinations_are_not_hoisted() {
    let graph = HashMap::new();
    let direct = DirectDepsByImporter::new();
    let skipped = HashSet::new();
    let workspace_packages = IndexMap::from([
        ("nested".to_string(), ("parent".to_string(), std::path::PathBuf::from("/ws/nested"))),
        (
            "nested/inner".to_string(),
            ("child".to_string(), std::path::PathBuf::from("/ws/nested/inner")),
        ),
        (
            "nested/other".to_string(),
            ("sibling".to_string(), std::path::PathBuf::from("/ws/nested/other")),
        ),
        (
            "nested-other".to_string(),
            ("unrelated".to_string(), std::path::PathBuf::from("/ws/nested-other")),
        ),
    ]);
    let result = get_hoisted_dependencies(&HoistInputs {
        graph: &graph,
        direct_deps_by_importer: &direct,
        skipped: &skipped,
        private_pattern: create_matcher(&pats(["*"])),
        public_pattern: create_matcher(&[]),
        hoisted_workspace_packages: Some(&workspace_packages),
        hoist_root_dependencies: false,
    })
    .expect("workspace projects are present");

    assert_eq!(
        result.hoisted_workspace_aliases,
        vec![(
            "nested-other".to_string(),
            HoistKind::Private,
            std::path::PathBuf::from("/ws/nested-other"),
        )],
    );
    assert_eq!(result.hoisted_dependencies["unrelated"]["nested-other"], HoistKind::Private);
}
