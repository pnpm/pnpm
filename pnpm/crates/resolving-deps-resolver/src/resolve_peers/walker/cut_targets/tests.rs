use super::{
    CutOnlyTargets,
    CutTargetSearch,
};
use crate::{
    resolve_peers::{
        test_support::{
            add_lazy_direct_dep,
            child_edge,
            package,
            walker_for_tests,
        },
        walker::Walker,
    },
    resolved_tree::ResolvedTree,
};
use pretty_assertions::assert_eq;
use std::{
    collections::BTreeSet,
    sync::Arc,
};

const PACKAGES: usize = 7;

fn id(index: usize) -> String {
    format!("p{index}@1.0.0")
}

/// A graph of [`PACKAGES`] packages and one importer, from the bits of `seed`.
fn generated_tree(mut seed: u64) -> ResolvedTree {
    let mut next = |bound: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % bound
    };
    let mut tree = ResolvedTree::default();
    tree.all_peer_dep_names.insert("peer".to_string());
    for parent in 0..PACKAGES {
        let peers: &[(&str, &str)] = if next(4) == 0 { &[("peer", "*")] } else { &[] };
        tree.packages.insert(
            id(parent).as_str().into(),
            package(&format!("p{parent}"), "1.0.0", peers, false),
        );
        let children: Vec<_> = (0..PACKAGES)
            .filter(|_| next(5) == 0)
            .map(|child| child_edge(&format!("p{child}"), &id(child)))
            .collect();
        tree.children_by_id.insert(id(parent).as_str().into(), Arc::new(children));
    }
    for _ in 0..=next(2) {
        let index = usize::try_from(next(PACKAGES as u64)).expect("a package index fits usize");
        add_lazy_direct_dep(
            &mut tree.dependencies_tree,
            &mut tree.direct,
            &format!("p{index}"),
            &id(index),
        );
    }
    tree
}

fn closure(
    walker: &Walker<'_>,
    seeds: impl IntoIterator<Item = Arc<str>>,
    follow_cut: bool,
) -> BTreeSet<Arc<str>> {
    let scc_ids = walker.canonical_scc();
    let mut reached = BTreeSet::new();
    let mut pending: Vec<_> = seeds.into_iter().collect();
    while let Some(pkg_id) = pending.pop() {
        if !reached.insert(Arc::clone(&pkg_id)) {
            continue;
        }
        pending.extend(
            walker.tree.children_by_id[&pkg_id]
                .iter()
                .filter(|edge| {
                    follow_cut || !Walker::cuts_cycle_edge(&scc_ids, &pkg_id, &edge.pkg_id)
                })
                .map(|edge| Arc::clone(&edge.pkg_id)),
        );
    }
    reached
}

fn bears_peers(walker: &Walker<'_>, pkg_id: &Arc<str>) -> bool {
    closure(walker, [Arc::clone(pkg_id)], true)
        .iter()
        .any(|reached| !walker.tree.packages[reached].peer_set.taken().is_empty())
}

/// The kept edges below the direct dependencies and the targets lead to every
/// package that may declare a peer, and no target is listed without need.
#[test]
fn targets_complete_the_walk_of_every_generated_graph() {
    let mut graphs_with_targets = 0;
    for seed in 0..4000 {
        let mut tree = generated_tree(seed);
        let direct = tree.direct.clone();
        let walker = walker_for_tests(&mut tree);
        let CutOnlyTargets { targets, .. } = walker.cut_only_targets(&direct);
        graphs_with_targets += usize::from(!targets.is_empty());

        let roots = || direct.iter().map(|dep| Arc::clone(&dep.id));
        let mut walked = closure(&walker, roots(), false);
        for target in &targets {
            assert!(!walked.contains(target), "seed {seed}: {target} is walked anyway");
            walked.extend(closure(&walker, [Arc::clone(target)], false));
        }
        let unwalked: Vec<_> = closure(&walker, roots(), true)
            .into_iter()
            .filter(|pkg_id| !walked.contains(pkg_id))
            .filter(|pkg_id| bears_peers(&walker, pkg_id))
            .collect();
        assert_eq!(unwalked, Vec::<Arc<str>>::new(), "seed {seed}");
    }
    assert!(graphs_with_targets > 100, "only {graphs_with_targets} graphs exercise a target");
}

/// `browserslist` and `update-browserslist-db` depend on each other, and
/// packages enter the cycle at `browserslist`, which reaches both.
#[test]
fn a_cycle_entered_at_its_first_member_costs_no_search() {
    let mut tree = ResolvedTree::default();
    tree.all_peer_dep_names.insert("peer".to_string());
    for (name, child) in [("first", "second"), ("second", "first"), ("user", "first")] {
        let pkg_id: Arc<str> = format!("{name}@1.0.0").into();
        tree.packages.insert(Arc::clone(&pkg_id), package(name, "1.0.0", &[("peer", "*")], false));
        tree.children_by_id.insert(
            pkg_id,
            Arc::new(vec![child_edge(child, &format!("{child}@1.0.0"))]),
        );
    }
    let walker = walker_for_tests(&mut tree);
    let CutTargetSearch { partial_entries, scope } = &*walker.cycle_table().cut_search;
    assert!(partial_entries.contains("second@1.0.0"));
    assert!(scope.is_empty());
}
