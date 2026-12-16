use super::super::{
    super::{
        NextImporter,
        NextImporterDep,
        NextRef,
        NextResolvedDep,
        NextSections,
        NextSnapshotEntry,
        RestoreContext,
        restore_sections,
    },
    Graph,
};
use crate::{
    ImporterDepVersion,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    PkgName,
    PkgVerPeer,
    RegistryResolution,
    SnapshotDepRef,
};
use std::{
    collections::{
        BTreeSet,
        HashMap,
    },
    sync::Arc,
};

fn pkg_key(name: &str, version: &str) -> PackageKey {
    format!("{name}@{version}").parse().expect("valid package key")
}

fn ver(version: &str) -> PkgVerPeer {
    version.parse().expect("valid version")
}

fn pkg_name(name: &str) -> PkgName {
    PkgName::parse(name).expect("valid package name")
}

fn metadata_with_peers(peers: impl IntoIterator<Item = String>) -> PackageMetadata {
    let peer_dependencies: HashMap<String, String> = peers
        .into_iter()
        .map(|name| (name, "*".to_string()))
        .collect();
    PackageMetadata {
        resolution: LockfileResolution::Registry(RegistryResolution {
            integrity: "sha512-AAAA".parse().expect("valid integrity"),
            revision: None,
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
        peer_dependencies: (!peer_dependencies.is_empty()).then_some(peer_dependencies),
        peer_dependencies_meta: None,
        specifiers: None,
    }
}

fn root_importer(entry_pkg: &str) -> HashMap<String, NextImporter> {
    let dep = NextResolvedDep {
        specifier: "1.0.0".to_string(),
        version: ImporterDepVersion::Regular(ver("1.0.0")),
        peers: None,
        injected: false,
        optional: false,
        tool: false,
    };
    HashMap::from([(
        ".".to_string(),
        NextImporter {
            name: None,
            dependencies: Some(HashMap::from([(
                pkg_name(entry_pkg),
                NextImporterDep::Resolved(Box::new(dep)),
            )])),
            dev_dependencies: None,
            optional_dependencies: None,
            publish_directory: None,
            link_directory: None,
        },
    )])
}

fn build_scc_sections(
    member_count: usize,
    leaf_peer_count: usize,
) -> (NextSections, HashMap<PackageKey, PackageMetadata>) {
    let mut packages = HashMap::new();
    let mut snapshots = HashMap::new();
    let leaf_key = pkg_key("leaf", "1.0.0");
    packages.insert(
        leaf_key.clone(),
        metadata_with_peers((0..leaf_peer_count).map(|i| format!("peer-{i}"))),
    );
    snapshots.insert(leaf_key, vec![NextSnapshotEntry::default()]);

    for i in 0..member_count {
        let name = format!("scc-{i}");
        let key = pkg_key(&name, "1.0.0");
        packages.insert(key.clone(), metadata_with_peers(std::iter::empty()));
        let next_name = format!("scc-{}", (i + 1) % member_count);
        let mut deps = HashMap::from([(
            pkg_name(&next_name),
            NextRef::Plain(SnapshotDepRef::Plain(ver("1.0.0"))),
        )]);
        if i == 0 {
            deps.insert(pkg_name("leaf"), NextRef::Plain(SnapshotDepRef::Plain(ver("1.0.0"))));
        }
        snapshots.insert(
            key,
            vec![NextSnapshotEntry { dependencies: Some(deps), ..NextSnapshotEntry::default() }],
        );
    }

    let sections = NextSections { importers: root_importer("scc-0"), snapshots: Some(snapshots) };
    (sections, packages)
}

fn build_chain_sections(
    length: usize,
    add_peer_per_level: bool,
    leaf_peer_count: usize,
) -> (NextSections, HashMap<PackageKey, PackageMetadata>) {
    let mut packages = HashMap::new();
    let mut snapshots = HashMap::new();
    for i in 0..length {
        let name = format!("chain-{i}");
        let key = pkg_key(&name, "1.0.0");
        let mut peers = Vec::new();
        if add_peer_per_level {
            peers.push(format!("peer-{i}"));
        }
        if i + 1 == length {
            peers.extend((0..leaf_peer_count).map(|p| format!("leaf-peer-{p}")));
        }
        packages.insert(key.clone(), metadata_with_peers(peers));
        let dependencies = (i + 1 < length).then(|| {
            HashMap::from([(
                pkg_name(&format!("chain-{}", i + 1)),
                NextRef::Plain(SnapshotDepRef::Plain(ver("1.0.0"))),
            )])
        });
        snapshots.insert(
            key,
            vec![NextSnapshotEntry { dependencies, ..NextSnapshotEntry::default() }],
        );
    }
    let sections = NextSections { importers: root_importer("chain-0"), snapshots: Some(snapshots) };
    (sections, packages)
}

#[test]
fn large_scc_shares_one_peer_set_across_all_members() {
    let (sections, packages) = build_scc_sections(200, 150);
    let context =
        RestoreContext { packages: Some(&packages), settings: None, patched_dependencies: None };
    let graph = Graph::new(sections.snapshots.as_ref().unwrap(), &sections.importers);
    let unbound = graph.unbound_peers(context);
    let scc_sids: Vec<usize> = (0..200)
        .map(|i| {
            let key = pkg_key(&format!("scc-{i}"), "1.0.0");
            graph.keys
                .iter()
                .position(|k| **k == key)
                .expect("scc sid")
        })
        .collect();
    let first_component = unbound.component_of[scc_sids[0]];
    let first_arc = unbound.components[first_component].as_ref().expect("shared peer set");
    for &sid in &scc_sids[1..] {
        assert_eq!(unbound.component_of[sid], first_component);
        let member_arc =
            unbound.components[unbound.component_of[sid]].as_ref().expect("shared peer set");
        assert!(Arc::ptr_eq(first_arc, member_arc));
    }

    let restored = restore_sections(&sections, context);
    let restored_snapshots = restored.snapshots.expect("restored snapshots");
    let expected: BTreeSet<String> = (0..150)
        .map(|i| format!("peer-{i}"))
        .collect();
    for i in 0..200 {
        let key = pkg_key(&format!("scc-{i}"), "1.0.0");
        let actual: BTreeSet<String> = restored_snapshots[&key]
            .transitive_peer_dependencies
            .iter()
            .flatten()
            .cloned()
            .collect();
        assert_eq!(actual, expected, "member {i}");
    }
    assert_eq!(restored_snapshots[&pkg_key("leaf", "1.0.0")].transitive_peer_dependencies, None);
}

#[test]
fn deep_peer_chain_propagates_distinct_unbound_peers() {
    let (sections, packages) = build_chain_sections(250, true, 0);
    let context =
        RestoreContext { packages: Some(&packages), settings: None, patched_dependencies: None };
    let restored = restore_sections(&sections, context);
    let restored_snapshots = restored.snapshots.expect("restored snapshots");
    for i in 0..250 {
        let key = pkg_key(&format!("chain-{i}"), "1.0.0");
        let actual: BTreeSet<String> = restored_snapshots[&key]
            .transitive_peer_dependencies
            .iter()
            .flatten()
            .cloned()
            .collect();
        let expected: BTreeSet<String> = (i + 1..250)
            .map(|j| format!("peer-{j}"))
            .collect();
        assert_eq!(actual, expected, "level {i}");
    }
}

#[test]
fn chain_without_new_peers_reuses_child_arc() {
    let (sections, packages) = build_chain_sections(120, false, 64);
    let context =
        RestoreContext { packages: Some(&packages), settings: None, patched_dependencies: None };
    let graph = Graph::new(sections.snapshots.as_ref().unwrap(), &sections.importers);
    let unbound = graph.unbound_peers(context);
    let leaf_key = pkg_key("chain-119", "1.0.0");
    let leaf_sid = graph.keys
        .iter()
        .position(|k| **k == leaf_key)
        .expect("leaf sid");
    let leaf_arc =
        unbound.components[unbound.component_of[leaf_sid]].as_ref().expect("leaf peer set");
    for i in 0..119 {
        let key = pkg_key(&format!("chain-{i}"), "1.0.0");
        let sid = graph.keys
            .iter()
            .position(|k| **k == key)
            .expect("node sid");
        let node_arc =
            unbound.components[unbound.component_of[sid]].as_ref().expect("node peer set");
        assert!(Arc::ptr_eq(leaf_arc, node_arc), "chain-{i} should share leaf Arc");
    }
}
