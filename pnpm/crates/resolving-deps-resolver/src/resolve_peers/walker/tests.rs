//! Unit tests for reading a walk's subtree missing-peer summaries.

use super::{
    MissingSummary,
    index_missing_names,
};
use rustc_hash::FxHashSet as HashSet;
use std::sync::Arc;

fn summary(
    own: Option<(&str, &[&str])>,
    children: Vec<Arc<MissingSummary>>,
) -> Arc<MissingSummary> {
    Arc::new(MissingSummary {
        own: own.map(|(pkg_id, names)| {
            (
                pkg_id.to_string(),
                names
                    .iter()
                    .map(|name| (*name).to_string())
                    .collect(),
            )
        }),
        children,
    })
}

fn names_of<'a>(
    index: &'a rustc_hash::FxHashMap<&str, super::MissingNames<'_>>,
    pkg_id: &str,
) -> HashSet<&'a str> {
    index
        .get(pkg_id)
        .expect("package reported missing peers")
        .iter()
        .collect()
}

#[test]
fn descendants_of_every_root_are_indexed() {
    let shared = summary(Some(("deep@1.0.0", &["deep-peer"])), Vec::new());
    let roots = vec![
        summary(Some(("a@1.0.0", &["a-peer"])), vec![Arc::clone(&shared)]),
        summary(Some(("b@1.0.0", &["b-peer"])), vec![shared]),
    ];

    let index = index_missing_names(&roots);

    assert_eq!(index.len(), 3);
    assert_eq!(names_of(&index, "a@1.0.0"), HashSet::from_iter(["a-peer"]));
    assert_eq!(names_of(&index, "b@1.0.0"), HashSet::from_iter(["b-peer"]));
    assert_eq!(names_of(&index, "deep@1.0.0"), HashSet::from_iter(["deep-peer"]));
}

#[test]
fn occurrences_of_one_package_report_the_union_of_their_missing_peers() {
    let roots = vec![
        summary(Some(("pkg@1.0.0", &["first"])), Vec::new()),
        summary(Some(("pkg@1.0.0", &["second"])), Vec::new()),
        summary(Some(("pkg@1.0.0", &["third", "first"])), Vec::new()),
    ];

    let index = index_missing_names(&roots);

    assert_eq!(names_of(&index, "pkg@1.0.0"), HashSet::from_iter(["first", "second", "third"]));
}

#[test]
fn discovery_reuses_nested_providers_with_retained_bindings() {
    use super::{
        PeerWalkMode,
        walk_context::WalkResult,
    };
    use crate::{
        ResolvedTree,
        node_id::NodeId,
        resolve_peers::{
            context::{
                ParentRef,
                ParentRefs,
            },
            test_support::walker_for_tests,
        },
    };
    use pnpm_deps_path::DepPath;
    use rustc_hash::FxHashMap as HashMap;

    let mut tree = ResolvedTree::default();
    let mut walker = walker_for_tests(&mut tree);
    walker.traversal.mode = PeerWalkMode::Discovery;
    let providers = [NodeId::next(), NodeId::next()];
    let ignored = NodeId::next();
    let inner = NodeId::leaf("inner@1.0.0");
    let bindings = Arc::new(HashMap::from_iter([("inner".into(), inner)]));
    let missing = Arc::new(HashMap::default());
    let path = DepPath::from("provider@1.0.0(inner@1.0.0)");
    for node_id in providers.iter().chain([&ignored]) {
        if node_id != &ignored {
            walker.caches.parent_pkgs_of_node.insert(node_id.clone(), Arc::new(HashMap::default()));
        }
        walker.remember_resolved_node(node_id, &path);
        walker.record_walk_result(
            node_id,
            &Arc::from("provider@1.0.0"),
            &WalkResult {
                parent_refs: &ParentRefs::default(),
                dep_path: &path,
                all_resolved_peers: &bindings,
                all_missing_peers: &missing,
                missing_peers_of_children: &missing,
                subtree_missing_by_pkg: &None,
                is_pure: false,
                bad_peers: None,
            },
            &mut Vec::new(),
        );
    }
    assert_eq!(walker.nodes.external_peers.len(), 2);
    assert!(!walker.nodes.external_peers.contains_key(&ignored));
    let consumer_peers = Arc::new(HashMap::from_iter([("provider".into(), providers[0].clone())]));
    walker.record_walk_result(
        &NodeId::next(),
        &Arc::from("consumer@1.0.0"),
        &WalkResult {
            parent_refs: &ParentRefs::default(),
            dep_path: &DepPath::from("consumer@1.0.0(provider@1.0.0(inner@1.0.0))"),
            all_resolved_peers: &consumer_peers,
            all_missing_peers: &missing,
            missing_peers_of_children: &missing,
            subtree_missing_by_pkg: &None,
            is_pure: false,
            bad_peers: None,
        },
        &mut Vec::new(),
    );
    let refs = HashMap::from_iter([(
        "provider".into(),
        ParentRef {
            version: "1.0.0".into(),
            node_id: Some(providers[1].clone()),
            alias: None,
            hoisted_provider: false,
        },
    )]);
    assert!(walker.find_hit(&refs, "consumer@1.0.0").is_some());
}

/// `provider` brings the `theme` that `helper` takes. `left` and `right` depend
/// on each other, and only the walk around that cycle finds the peer of `right`
/// for `left`.
#[test]
fn peers_from_above_leave_out_the_ones_provided_on_the_way() {
    use crate::{
        ResolvedTree,
        resolve_peers::test_support::{
            child_edge,
            package,
            walker_for_tests,
        },
    };
    use rustc_hash::FxHashMap as HashMap;

    let edges = |names: &[&str]| {
        let edges = names
            .iter()
            .map(|name| child_edge(name, &format!("{name}@1.0.0")))
            .collect();
        Arc::new(edges)
    };
    let mut tree = ResolvedTree {
        packages: [
            package("provider", "1.0.0", &[], false),
            package("helper", "1.0.0", &[("theme", "*"), ("core", "*")], false),
            package("theme", "1.0.0", &[], true),
            package("left", "1.0.0", &[], false),
            package("right", "1.0.0", &[("router", "*")], false),
        ]
        .into_iter()
        .map(|package| (Arc::clone(&package.id), package))
        .collect(),
        children_by_id: HashMap::from_iter([
            (Arc::from("provider@1.0.0"), edges(&["helper", "theme", "left"])),
            (Arc::from("left@1.0.0"), edges(&["right"])),
            (Arc::from("right@1.0.0"), edges(&["left"])),
        ]),
        all_peer_dep_names: ["core", "router", "theme"]
            .map(String::from)
            .into_iter()
            .collect(),
        ..ResolvedTree::default()
    };
    let walker = walker_for_tests(&mut tree);
    let peers_of = |pkg_id: &str| {
        let mut names: Vec<_> = walker
            .peers_from_above(&Arc::from(pkg_id))
            .iter()
            .cloned()
            .collect();
        names.sort_unstable();
        names
    };

    assert_eq!(peers_of("provider@1.0.0"), ["core", "router"]);
    assert_eq!(peers_of("helper@1.0.0"), ["core", "theme"]);
    assert_eq!(peers_of("left@1.0.0"), ["router"]);
    assert_eq!(peers_of("right@1.0.0"), ["router"]);
}

/// Every package of the chain depends on both of its neighbors, so a peer of
/// one end passes through all of them to reach the other.
#[test]
fn peers_from_above_pass_through_a_long_cycle() {
    use crate::{
        ResolvedTree,
        resolve_peers::test_support::{
            child_edge,
            package,
            walker_for_tests,
        },
    };

    const LENGTH: usize = 300;
    let id = |index: usize| format!("n{index}@1.0.0");
    let mut tree = ResolvedTree::default();
    for index in 0..LENGTH {
        let peer = format!("peer{index}");
        let package = package(&format!("n{index}"), "1.0.0", &[(&peer, "*")], false);
        let neighbors = [index.checked_sub(1), Some(index + 1).filter(|next| *next < LENGTH)];
        let edges = neighbors
            .into_iter()
            .flatten()
            .map(|neighbor| child_edge(&format!("n{neighbor}"), &id(neighbor)))
            .collect();
        tree.children_by_id.insert(Arc::clone(&package.id), Arc::new(edges));
        tree.packages.insert(Arc::clone(&package.id), package);
        tree.all_peer_dep_names.insert(peer);
    }
    let walker = walker_for_tests(&mut tree);

    for index in [0, LENGTH / 2, LENGTH - 1] {
        assert_eq!(
            walker
                .peers_from_above(&Arc::from(id(index)))
                .len(),
            LENGTH,
        );
    }
}
