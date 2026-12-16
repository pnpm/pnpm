use super::{
    super::{
        super::test_support::manifest_result,
        ChildrenOwner,
        RecordedChildrenContext,
        WorkspaceTreeCtx,
        claim_children_owner,
        lock_recoverable,
        record_children,
        recorded_children_match,
        register_shadowable_dep_names,
    },
    split_check::subtree_changes_owner_split,
};
use crate::{
    ParentPkgAliases,
    PeerSet,
    peer_provider::peer_shadowed_dependencies,
    resolve_dependency_tree::TreeCtx,
    resolved_tree::{
        AncestorPkgIds,
        ChildEdge,
        ResolvedPackage,
        ResolvedPackageInput,
    },
};
use pnpm_resolving_resolver_base::ResolveOptions;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::sync::Arc;

struct TestGraph {
    ctx: TreeCtx,
}

impl TestGraph {
    fn new(auto_install_peers: bool) -> Self {
        let workspace =
            Arc::new(WorkspaceTreeCtx::default().with_auto_install_peers(auto_install_peers));
        let ctx = TreeCtx::with_workspace(workspace, ResolveOptions::default());
        Self { ctx }
    }

    fn add_package(&self, pkg_id: &str, manifest: serde_json::Value, is_leaf: bool) {
        let mut res = manifest_result(manifest);
        res.id = pkg_id.to_string().into();
        let pkg = ResolvedPackage::new(ResolvedPackageInput {
            id: Arc::from(pkg_id),
            result: Arc::new(res),
            peer_set: PeerSet::default(),
            optional: false,
            is_leaf,
        });
        lock_recoverable(&self.ctx.workspace.tree.packages).insert(Arc::from(pkg_id), pkg);
        self.ctx.workspace.children.split_cache.bump_insertion();
    }

    fn record_node(
        &self,
        pkg_id: &str,
        owner: &ChildrenOwner,
        peer_shadowed: &[&str],
        edges: &[(&str, &str)],
    ) {
        let pkg_arc: Arc<str> = Arc::from(pkg_id);
        let shadowed: HashSet<String> = peer_shadowed
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let claim =
            claim_children_owner(&self.ctx, &pkg_arc, owner.depth, &owner.parent_path, shadowed);
        assert!(claim.owns_children);
        let child_edges: Vec<ChildEdge> = edges
            .iter()
            .map(|(alias, target)| ChildEdge {
                alias: (*alias).to_string(),
                pkg_id: Arc::from(*target),
                optional: false,
            })
            .collect();
        let context = RecordedChildrenContext {
            peer_shadowed: claim.peer_shadowed,
            prior_key: None,
            reused: false,
            update_active: owner.update_active,
            children_scope: ParentPkgAliases::root(HashSet::default()),
        };
        record_children(&self.ctx, &pkg_arc, &claim.owner, child_edges, context);
    }
}

fn make_owner(
    depth: i32,
    importer_order: usize,
    path: &[&str],
    importer_id: &str,
) -> ChildrenOwner {
    let parent_path: AncestorPkgIds = Arc::new(
        path.iter()
            .map(|id| Arc::from(*id))
            .collect(),
    );
    ChildrenOwner {
        update_active: false,
        depth,
        importer_order,
        parent_path,
        importer_id: importer_id.to_string(),
    }
}

fn scope_with(names: &[&str]) -> Arc<ParentPkgAliases> {
    ParentPkgAliases::root(
        names
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
    )
}

fn shadowable_manifest(name: &str, dep_peers: &[(&str, bool)]) -> serde_json::Value {
    let mut deps = serde_json::Map::new();
    let mut peers = serde_json::Map::new();
    let mut meta = serde_json::Map::new();
    for &(peer_name, is_optional) in dep_peers {
        deps.insert(peer_name.to_string(), "1.0.0".into());
        peers.insert(peer_name.to_string(), "*".into());
        if is_optional {
            meta.insert(peer_name.to_string(), serde_json::json!({ "optional": true }));
        }
    }
    serde_json::json!({
        "name": name,
        "version": "1.0.0",
        "dependencies": deps,
        "peerDependencies": peers,
        "peerDependenciesMeta": meta,
    })
}

fn plain_manifest(name: &str) -> serde_json::Value {
    serde_json::json!({ "name": name, "version": "1.0.0" })
}

#[test]
fn diamond_winner_determines_shadowing_and_cycle_ancestor_shifts_winner() {
    let graph = TestGraph::new(false);
    let pin = "pin".to_string();
    register_shadowable_dep_names(&graph.ctx, [&pin]);

    for name in ["root@1.0.0", "a-mid@1.0.0", "b-mid@1.0.0", "a-wrap@1.0.0", "b-wrap@1.0.0"] {
        graph.add_package(name, plain_manifest(name), false);
    }
    graph.add_package("shared@1.0.0", shadowable_manifest("shared", &[("pin", false)]), false);
    graph.add_package("pin@1.0.0", plain_manifest("pin"), true);

    let initial_owner = make_owner(10, 100, &[], "seed");
    graph.record_node(
        "root@1.0.0",
        &initial_owner,
        &[],
        &[("a-mid", "a-mid@1.0.0"), ("b-mid", "b-mid@1.0.0")],
    );
    graph.record_node("a-mid@1.0.0", &initial_owner, &[], &[("a-wrap", "a-wrap@1.0.0")]);
    graph.record_node("a-wrap@1.0.0", &initial_owner, &[], &[("shared", "shared@1.0.0")]);
    graph.record_node(
        "b-mid@1.0.0",
        &initial_owner,
        &[],
        &[("pin", "pin@1.0.0"), ("b-wrap", "b-wrap@1.0.0")],
    );
    graph.record_node("b-wrap@1.0.0", &initial_owner, &[], &[("shared", "shared@1.0.0")]);
    graph.record_node("shared@1.0.0", &initial_owner, &[], &[("pin", "pin@1.0.0")]);

    let fresh_owner = make_owner(0, 0, &["imp@1.0.0"], "imp");
    let empty_scope = scope_with(&[]);
    assert!(
        !subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &fresh_owner, &empty_scope),
        "a-mid -> a-wrap wins shared without pin, matching standing unshadowed split",
    );

    // When a-mid is already an ancestor, cycle skip drops a-mid path and b-mid provides pin to shared.
    let cyclic_owner = make_owner(0, 0, &["imp@1.0.0", "a-mid@1.0.0"], "imp");
    assert!(
        subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &cyclic_owner, &empty_scope),
        "skipping a-mid as cycle ancestor promotes b-mid, changing shared's split",
    );
}

#[test]
fn non_winning_branch_is_pruned_and_other_diamond_branch_takes_over() {
    let graph = TestGraph::new(false);
    let pin = "pin".to_string();
    register_shadowable_dep_names(&graph.ctx, [&pin]);

    for name in ["root@1.0.0", "a-mid@1.0.0", "b-mid@1.0.0", "b-wrap@1.0.0"] {
        graph.add_package(name, plain_manifest(name), false);
    }
    graph.add_package("shared@1.0.0", shadowable_manifest("shared", &[("pin", false)]), false);

    let high_priority = make_owner(0, 0, &[], "top");
    let low_priority = make_owner(10, 50, &[], "seed");
    graph.record_node(
        "root@1.0.0",
        &low_priority,
        &[],
        &[("a-mid", "a-mid@1.0.0"), ("b-mid", "b-mid@1.0.0")],
    );
    graph.record_node("a-mid@1.0.0", &high_priority, &[], &[("shared", "shared@1.0.0")]);
    graph.record_node(
        "b-mid@1.0.0",
        &low_priority,
        &[],
        &[("pin", "pin@1.0.0"), ("b-wrap", "b-wrap@1.0.0")],
    );
    graph.record_node("b-wrap@1.0.0", &low_priority, &[], &[("shared", "shared@1.0.0")]);
    graph.record_node("shared@1.0.0", &low_priority, &[], &[]);

    let mid_priority = make_owner(1, 10, &["imp@1.0.0"], "imp");
    assert!(
        subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &mid_priority, &scope_with(&[])),
        "a-mid loses wins_or_ties against depth 0, so b-mid -> b-wrap reaches shared with pin",
    );
}

#[test]
fn deep_chain_evaluates_iteratively_without_stack_overflow() {
    let graph = TestGraph::new(false);
    let pin = "pin".to_string();
    register_shadowable_dep_names(&graph.ctx, [&pin]);

    let depth = 1500usize;
    let seed_owner = make_owner(i32::try_from(depth).unwrap() + 10, 100, &[], "seed");
    for idx in 0..depth {
        let id = format!("chain-{idx:04}@1.0.0");
        let manifest = if idx + 1 == depth {
            shadowable_manifest(&id, &[("pin", false)])
        } else {
            plain_manifest(&id)
        };
        graph.add_package(&id, manifest, false);
    }
    for idx in 0..depth {
        let id = format!("chain-{idx:04}@1.0.0");
        let child = format!("chain-{:04}@1.0.0", idx + 1);
        let edges: Vec<(&str, &str)> =
            if idx + 1 < depth { vec![("next", child.as_str())] } else { vec![] };
        graph.record_node(&id, &seed_owner, &[], &edges);
    }

    let query_owner = make_owner(0, 0, &["imp@1.0.0"], "imp");
    assert!(!subtree_changes_owner_split(
        &graph.ctx,
        "chain-0000@1.0.0",
        &query_owner,
        &scope_with(&[]),
    ));
    assert!(subtree_changes_owner_split(
        &graph.ctx,
        "chain-0000@1.0.0",
        &query_owner,
        &scope_with(&["pin"]),
    ));
}

#[test]
fn cache_invalidates_on_manifest_upgrade_and_recorded_child_rewrite() {
    let graph = TestGraph::new(false);
    let pin = "pin".to_string();
    register_shadowable_dep_names(&graph.ctx, [&pin]);

    graph.add_package("root@1.0.0", plain_manifest("root"), false);
    graph.add_package("child@1.0.0", plain_manifest("child"), false);

    let owner = make_owner(5, 5, &[], "seed");
    graph.record_node("root@1.0.0", &owner, &[], &[("child", "child@1.0.0")]);
    graph.record_node("child@1.0.0", &owner, &[], &[]);

    let query_owner = make_owner(0, 0, &["imp@1.0.0"], "imp");
    let ctx_with_pin = RecordedChildrenContext {
        peer_shadowed: Arc::default(),
        prior_key: None,
        reused: false,
        update_active: false,
        children_scope: scope_with(&["pin"]),
    };
    assert!(recorded_children_match(&graph.ctx, "root@1.0.0", &query_owner, &ctx_with_pin));

    // Upgrade child@1.0.0 manifest via set_result + bump_mutation, simulating fresh resolve after reuse.
    {
        let mut packages = lock_recoverable(&graph.ctx.workspace.tree.packages);
        let child_pkg = packages.get_mut("child@1.0.0").unwrap();
        let mut upgraded = manifest_result(shadowable_manifest("child", &[("pin", false)]));
        upgraded.id = "child@1.0.0".to_string().into();
        child_pkg.set_result(Arc::new(upgraded));
        graph.ctx.workspace.children.split_cache.bump_mutation();
    }
    assert!(
        !recorded_children_match(&graph.ctx, "root@1.0.0", &query_owner, &ctx_with_pin),
        "upgraded manifest introduces shadowable dep, invalidating cached summary",
    );
}

#[test]
fn handles_more_than_128_distinct_shadowable_aliases() {
    let graph = TestGraph::new(false);
    let alias_names: Vec<String> = (0..140)
        .map(|idx| format!("peer-{idx:03}"))
        .collect();
    register_shadowable_dep_names(&graph.ctx, &alias_names);

    let pairs: Vec<(&str, bool)> = alias_names
        .iter()
        .map(|name| (name.as_str(), false))
        .collect();
    graph.add_package("root@1.0.0", plain_manifest("root"), false);
    graph.add_package("heavy@1.0.0", shadowable_manifest("heavy", &pairs), false);

    let seed = make_owner(5, 5, &[], "seed");
    graph.record_node("root@1.0.0", &seed, &[], &[("heavy", "heavy@1.0.0")]);
    graph.record_node("heavy@1.0.0", &seed, &[], &[]);

    let query = make_owner(0, 0, &["imp@1.0.0"], "imp");
    assert!(!subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &query, &scope_with(&[])));
    assert!(subtree_changes_owner_split(
        &graph.ctx,
        "root@1.0.0",
        &query,
        &scope_with(&["peer-135"]),
    ));

    // Also exercise FastBfs when an internal edge provides one of the >128 aliases
    // and passes an extended mask through an intermediate node.
    let next_seed = make_owner(4, 5, &[], "seed");
    graph.add_package("mid@1.0.0", plain_manifest("mid"), false);
    graph.add_package("hop@1.0.0", plain_manifest("hop"), false);
    graph.add_package("pin@1.0.0", plain_manifest("pin"), true);
    graph.record_node(
        "root@1.0.0",
        &next_seed,
        &[],
        &[("peer-135", "pin@1.0.0"), ("mid", "mid@1.0.0")],
    );
    graph.record_node("mid@1.0.0", &next_seed, &[], &[("hop", "hop@1.0.0")]);
    graph.record_node("hop@1.0.0", &next_seed, &[], &[("heavy", "heavy@1.0.0")]);
    assert!(subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &query, &scope_with(&[])));
}

#[test]
fn wide_package_with_duplicate_and_batched_targets_matches_reference() {
    let graph = TestGraph::new(false);
    let pin = "pin".to_string();
    register_shadowable_dep_names(&graph.ctx, [&pin]);

    let child_count = 100usize;
    graph.add_package("root@1.0.0", plain_manifest("root"), false);
    graph.add_package("leaf@1.0.0", shadowable_manifest("leaf", &[("pin", false)]), false);
    let seed = make_owner(5, 5, &[], "seed");
    let mut root_edges = Vec::new();
    for idx in 0..child_count {
        let id = format!("wide-{idx:03}@1.0.0");
        let manifest = if idx + 1 == child_count {
            shadowable_manifest(&id, &[("pin", false)])
        } else {
            plain_manifest(&id)
        };
        graph.add_package(&id, manifest, false);
        graph.record_node(&id, &seed, &[], &[]);
        root_edges.push((format!("dep-{idx:03}"), id.clone()));
        // Duplicate target with distinct alias exercises O(1) child deduplication.
        root_edges.push((format!("dup-{idx:03}"), id));
    }
    // Leave `leaf@1.0.0` unrecorded in `by_id` to exercise leaf fallback warming.
    root_edges.push(("leaf".to_string(), "leaf@1.0.0".to_string()));
    let edge_refs: Vec<(&str, &str)> = root_edges
        .iter()
        .map(|(alias, pkg)| (alias.as_str(), pkg.as_str()))
        .collect();
    graph.record_node("root@1.0.0", &seed, &[], &edge_refs);

    let leaf_arc: Arc<str> = Arc::from("leaf@1.0.0");
    claim_children_owner(&graph.ctx, &leaf_arc, 6, &Arc::default(), HashSet::default());

    let query = make_owner(0, 0, &["imp@1.0.0"], "imp");
    assert_eq!(
        subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &query, &scope_with(&[])),
        reference_subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &query, &scope_with(&[])),
    );
    assert!(subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &query, &scope_with(&["pin"]),));
    assert!(reference_subtree_changes_owner_split(
        &graph.ctx,
        "root@1.0.0",
        &query,
        &scope_with(&["pin"]),
    ));
}

#[test]
fn cache_invalidates_on_claim_shadowed_change_and_edge_rewrite() {
    let graph = TestGraph::new(false);
    let pin = "pin".to_string();
    register_shadowable_dep_names(&graph.ctx, [&pin]);

    graph.add_package("root@1.0.0", plain_manifest("root"), false);
    graph.add_package("child@1.0.0", shadowable_manifest("child", &[("pin", false)]), false);
    graph.add_package("alt@1.0.0", plain_manifest("alt"), true);

    let low = make_owner(10, 10, &[], "seed");
    graph.record_node("root@1.0.0", &low, &[], &[("child", "child@1.0.0")]);
    graph.record_node("child@1.0.0", &low, &[], &[]);

    let high = make_owner(0, 0, &["imp@1.0.0"], "imp");
    assert!(!subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &high, &scope_with(&[])));

    // Updating child@1.0.0's standing peer_shadowed via claim_children_owner must invalidate cache.
    let child_arc: Arc<str> = Arc::from("child@1.0.0");
    let new_claim = claim_children_owner(
        &graph.ctx,
        &child_arc,
        5,
        &Arc::default(),
        HashSet::from_iter(["pin".to_string()]),
    );
    assert!(new_claim.owns_children);
    assert!(subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &high, &scope_with(&[])));

    // Re-recording root@1.0.0's edges to point only to alt@1.0.0 must invalidate cache again.
    let root_arc: Arc<str> = Arc::from("root@1.0.0");
    let root_claim =
        claim_children_owner(&graph.ctx, &root_arc, 2, &Arc::default(), HashSet::default());
    let alt_edge = vec![ChildEdge {
        alias: "alt".to_string(),
        pkg_id: Arc::from("alt@1.0.0"),
        optional: false,
    }];
    let context = RecordedChildrenContext {
        peer_shadowed: Arc::default(),
        prior_key: None,
        reused: false,
        update_active: false,
        children_scope: ParentPkgAliases::root(HashSet::default()),
    };
    record_children(&graph.ctx, &root_arc, &root_claim.owner, alt_edge, context);
    assert!(!subtree_changes_owner_split(&graph.ctx, "root@1.0.0", &high, &scope_with(&[])));
}

#[test]
fn long_owner_prefix_cycle_check_matches_reference_behavior() {
    let graph = TestGraph::new(false);
    let pin = "pin".to_string();
    register_shadowable_dep_names(&graph.ctx, [&pin]);

    for name in ["root@1.0.0", "skip@1.0.0"] {
        graph.add_package(name, plain_manifest(name), false);
    }
    graph.add_package("target@1.0.0", shadowable_manifest("target", &[("pin", false)]), false);

    let seed = make_owner(20, 20, &[], "seed");
    graph.record_node("root@1.0.0", &seed, &[], &[("skip", "skip@1.0.0")]);
    graph.record_node("skip@1.0.0", &seed, &[], &[("target", "target@1.0.0")]);
    graph.record_node("target@1.0.0", &seed, &[], &[]);

    let long_prefix = ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "skip@1.0.0"];
    let owner_with_long_prefix = make_owner(0, 0, &long_prefix, "imp");
    assert!(
        !subtree_changes_owner_split(
            &graph.ctx,
            "root@1.0.0",
            &owner_with_long_prefix,
            &scope_with(&["pin"]),
        ),
        "skip@1.0.0 in long owner prefix cuts the path before reaching target@1.0.0",
    );
}

fn run_randomized_equivalence_case(case_idx: usize, rng: &mut u64) {
    let mut next_rand = || -> usize {
        *rng ^= *rng << 13;
        *rng ^= *rng >> 7;
        *rng ^= *rng << 17;
        usize::try_from((*rng >> 16) & u64::from(u32::MAX)).unwrap()
    };
    let graph = TestGraph::new(case_idx % 2 == 1);
    let peer_pool = ["pa", "pb", "pc", "pd"];
    for peer in peer_pool {
        register_shadowable_dep_names(&graph.ctx, [&peer.to_string()]);
    }
    let node_count = 8usize;
    let ids: Vec<String> = (0..node_count)
        .map(|idx| format!("n{idx}@1.0.0"))
        .collect();
    populate_random_packages(&graph, &ids, &peer_pool, &mut next_rand);
    record_random_edges(&graph, &ids, &peer_pool, &mut next_rand);
    for query_idx in 0..10 {
        let root_id = &ids[query_idx % node_count];
        let prefix_len = next_rand() % 4;
        let prefix: Vec<&str> = (0..prefix_len)
            .map(|_| ids[next_rand() % node_count].as_str())
            .collect();
        let owner =
            make_owner(i32::try_from(next_rand() % 4).unwrap(), next_rand() % 5, &prefix, "imp");
        let scope_names: Vec<&str> = peer_pool
            .iter()
            .copied()
            .filter(|_| next_rand().is_multiple_of(2))
            .collect();
        let scope = scope_with(&scope_names);
        let actual = subtree_changes_owner_split(&graph.ctx, root_id, &owner, &scope);
        let expected = reference_subtree_changes_owner_split(&graph.ctx, root_id, &owner, &scope);
        assert_eq!(actual, expected, "case {case_idx} query {query_idx} root {root_id}");
    }
}

fn populate_random_packages(
    graph: &TestGraph,
    ids: &[String],
    peer_pool: &[&str],
    next_rand: &mut impl FnMut() -> usize,
) {
    let node_count = ids.len();
    for (idx, id) in ids.iter().enumerate() {
        let mut dep_peers = Vec::new();
        for &peer in peer_pool {
            if next_rand().is_multiple_of(4) {
                dep_peers.push((peer, next_rand().is_multiple_of(2)));
            }
        }
        let manifest = if dep_peers.is_empty() {
            plain_manifest(id)
        } else {
            shadowable_manifest(id, &dep_peers)
        };
        graph.add_package(id, manifest, idx == node_count - 1);
    }
}

fn record_random_edges(
    graph: &TestGraph,
    ids: &[String],
    peer_pool: &[&str],
    next_rand: &mut impl FnMut() -> usize,
) {
    let node_count = ids.len();
    for (idx, id) in ids.iter().enumerate() {
        let edge_count = if idx + 1 == node_count { 0 } else { 1 + (next_rand() % 3) };
        let edges: Vec<(String, String)> = (0..edge_count)
            .map(|edge_slot| {
                let target_idx = next_rand() % node_count;
                let alias = if next_rand().is_multiple_of(3) {
                    peer_pool[next_rand() % peer_pool.len()].to_string()
                } else {
                    format!("e-{idx}-{edge_slot}")
                };
                (alias, ids[target_idx].clone())
            })
            .collect();
        let edge_refs: Vec<(&str, &str)> = edges
            .iter()
            .map(|(alias, target)| (alias.as_str(), target.as_str()))
            .collect();
        let depth = i32::try_from(next_rand() % 6).unwrap();
        let owner = make_owner(depth, next_rand() % 5, &[], "seed");
        let standing: Vec<&str> = peer_pool
            .iter()
            .copied()
            .filter(|_| next_rand().is_multiple_of(3))
            .collect();
        graph.record_node(id, &owner, &standing, &edge_refs);
    }
}

#[test]
fn matches_reference_bfs_across_randomized_graphs() {
    let mut rng = 0x9e37_79b9_7f4a_7c15u64;
    for case_idx in 0..40 {
        run_randomized_equivalence_case(case_idx, &mut rng);
    }
}

struct RefCand {
    pkg_id: Arc<str>,
    depth: i32,
    parent_path: AncestorPkgIds,
    scope: Arc<ParentPkgAliases>,
    children_scope: Arc<ParentPkgAliases>,
}

fn push_ref_candidates(
    parent_id: &Arc<str>,
    parent_depth: i32,
    parent_path: &AncestorPkgIds,
    parent_scope: &Arc<ParentPkgAliases>,
    edges: &[ChildEdge],
    out: &mut Vec<RefCand>,
) {
    if edges.is_empty() {
        return;
    }
    let next_path: AncestorPkgIds = Arc::new(
        parent_path
            .iter()
            .cloned()
            .chain(std::iter::once(Arc::clone(parent_id)))
            .collect(),
    );
    let children_scope = parent_scope.extend(
        edges
            .iter()
            .map(|edge| edge.alias.clone())
            .collect(),
    );
    for edge in edges {
        if next_path
            .iter()
            .any(|ancestor| ancestor == &edge.pkg_id)
        {
            continue;
        }
        out.push(RefCand {
            pkg_id: Arc::clone(&edge.pkg_id),
            depth: parent_depth + 1,
            parent_path: Arc::clone(&next_path),
            scope: Arc::clone(parent_scope),
            children_scope: Arc::clone(&children_scope),
        });
    }
}

fn reference_level_winners(level: &[RefCand]) -> Vec<usize> {
    let mut best_by_id: HashMap<Arc<str>, usize> = HashMap::default();
    for (idx, cand) in level.iter().enumerate() {
        let best = *best_by_id
            .entry(Arc::clone(&cand.pkg_id))
            .or_insert(idx);
        if (&level[best].depth, &level[best].parent_path) > (&cand.depth, &cand.parent_path) {
            best_by_id.insert(Arc::clone(&cand.pkg_id), idx);
        }
    }
    let mut winners: Vec<usize> = best_by_id.into_values().collect();
    winners.sort_unstable();
    winners
}

fn reference_check_candidate(
    ctx: &TreeCtx,
    owner: &ChildrenOwner,
    cand: &RefCand,
    next_level: &mut Vec<RefCand>,
) -> bool {
    let cand_owner = ChildrenOwner {
        update_active: owner.update_active,
        depth: cand.depth,
        importer_order: owner.importer_order,
        parent_path: Arc::clone(&cand.parent_path),
        importer_id: owner.importer_id.clone(),
    };
    let wins_or_ties = lock_recoverable(&ctx.workspace.children.owner_by_id)
        .get(&cand.pkg_id)
        .is_none_or(|existing| {
            cand_owner.wins_over(&existing.owner) || cand_owner == existing.owner
        });
    if !wins_or_ties {
        return false;
    }
    let rec = lock_recoverable(&ctx.workspace.children.by_id).get(&cand.pkg_id).cloned();
    let manifest = lock_recoverable(&ctx.workspace.tree.packages)
        .get(&cand.pkg_id)
        .and_then(|pkg| pkg.result().package.manifest.clone());
    let standing = lock_recoverable(&ctx.workspace.children.owner_by_id)
        .get(&cand.pkg_id)
        .map(|entry| Arc::clone(&entry.peer_shadowed))
        .or_else(|| rec.as_ref().map(|entry| Arc::clone(&entry.context.peer_shadowed)));
    if let Some(standing) = standing {
        let expected = peer_shadowed_dependencies(
            manifest.as_deref(),
            &cand.scope,
            ctx.workspace.policy.auto_install_peers,
        );
        if expected != *standing {
            return true;
        }
    }
    if let Some(child_rec) = rec {
        push_ref_candidates(
            &cand.pkg_id,
            cand.depth,
            &cand.parent_path,
            &cand.children_scope,
            &child_rec.edges,
            next_level,
        );
    }
    false
}

fn reference_subtree_changes_owner_split(
    ctx: &TreeCtx,
    pkg_id: &str,
    owner: &ChildrenOwner,
    children_scope: &Arc<ParentPkgAliases>,
) -> bool {
    if lock_recoverable(&ctx.workspace.children.shadowable_dep_names).is_empty() {
        return false;
    }
    let Some(root_rec) = lock_recoverable(&ctx.workspace.children.by_id).get(pkg_id).cloned()
    else {
        return false;
    };
    let mut level = Vec::new();
    push_ref_candidates(
        &Arc::from(pkg_id),
        owner.depth,
        &owner.parent_path,
        children_scope,
        &root_rec.edges,
        &mut level,
    );
    while !level.is_empty() {
        let mut next_level = Vec::new();
        for idx in reference_level_winners(&level) {
            if reference_check_candidate(ctx, owner, &level[idx], &mut next_level) {
                return true;
            }
        }
        level = next_level;
    }
    false
}
