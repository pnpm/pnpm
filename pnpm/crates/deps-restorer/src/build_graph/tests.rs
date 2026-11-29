use super::build_graph;
use crate::SkippedSnapshots;
use pnpm_lockfile::{
    PackageKey,
    PkgName,
    PkgVerPeer,
    ProjectSnapshot,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
    SnapshotDepRef,
    SnapshotEntry,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_patching::ExtendedPatchInfo;
use pnpm_workspace_task_scheduler::{
    GraphSequencerResult,
    graph_sequencer,
};
use pretty_assertions::assert_eq;
use std::collections::HashMap;

fn name(text: &str) -> PkgName {
    PkgName::parse(text).expect("parse pkg name")
}

fn ver(text: &str) -> PkgVerPeer {
    text.parse().expect("parse PkgVerPeer")
}

fn key(name_text: &str, version: &str) -> PackageKey {
    PackageKey::new(name(name_text), ver(version))
}

/// Build a `requires_build` map for tests from a list of (key, `requires_build`)
/// pairs. Mirrors the per-snapshot map the runtime computes from each
/// extracted package's `pkg_requires_build`.
fn requires<const LEN: usize>(entries: [(PackageKey, bool); LEN]) -> HashMap<PackageKey, bool> {
    entries.into_iter().collect()
}

fn snap(deps: &[(&str, &str)]) -> SnapshotEntry {
    let map: HashMap<PkgName, SnapshotDepRef> = deps
        .iter()
        .map(|(n, v)| (name(n), SnapshotDepRef::Plain(ver(v))))
        .collect();
    SnapshotEntry {
        recorded_peer_bindings: None,
        id: None,
        dependencies: (!map.is_empty()).then_some(map),
        optional_dependencies: None,
        transitive_peer_dependencies: None,
        patched: None,
        optional: false,
    }
}

fn importer(deps: &[(&str, &str)]) -> ProjectSnapshot {
    let map: ResolvedDependencyMap = deps
        .iter()
        .map(|(n, v)| {
            (
                name(n),
                ResolvedDependencySpec { specifier: (*v).to_string(), version: ver(v).into() },
            )
        })
        .collect();
    ProjectSnapshot {
        specifiers: None,
        dependencies: (!map.is_empty()).then_some(map),
        optional_dependencies: None,
        dev_dependencies: None,
        dependencies_meta: None,
        publish_directory: None,
        link_directory: None,
    }
}

fn root_importers(deps: &[(&str, &str)]) -> HashMap<String, ProjectSnapshot> {
    HashMap::from([(".".to_string(), importer(deps))])
}

fn sequence(
    graph: &indexmap::IndexMap<PackageKey, Vec<PackageKey>>,
) -> GraphSequencerResult<PackageKey> {
    let edges: HashMap<PackageKey, Vec<PackageKey>> = graph
        .iter()
        .map(|(key, dependencies)| (key.clone(), dependencies.clone()))
        .collect();
    graph_sequencer(
        &edges,
        &graph
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
    )
}

fn order(graph: &indexmap::IndexMap<PackageKey, Vec<PackageKey>>) -> Vec<PackageKey> {
    sequence(graph).order
}

/// The cycles the scheduler would find in `graph`. It drops an edge of each.
fn cycles(graph: &indexmap::IndexMap<PackageKey, Vec<PackageKey>>) -> Vec<Vec<PackageKey>> {
    sequence(graph).cycles
}

#[test]
fn empty_inputs() {
    let graph = build_graph(
        &HashMap::new(),
        None,
        &HashMap::new(),
        &HashMap::new(),
        None,
        &SkippedSnapshots::default(),
    );
    dbg!(&graph);
    assert!(graph.is_empty(), "empty inputs ⇒ empty graph: {graph:?}");
}

#[test]
fn no_requires_build_yields_empty() {
    let snapshots = HashMap::from([
        (key("a", "1.0.0"), snap(&[("b", "1.0.0")])),
        (key("b", "1.0.0"), snap(&[])),
    ]);
    let requires_build = requires([(key("a", "1.0.0"), false), (key("b", "1.0.0"), false)]);
    let importers = root_importers(&[("a", "1.0.0")]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    dbg!(&graph);
    assert!(graph.is_empty(), "no requires_build ⇒ empty graph: {graph:?}");
}

#[test]
fn leaf_with_requires_build_runs_first() {
    let snapshots = HashMap::from([
        (key("a", "1.0.0"), snap(&[("b", "1.0.0")])),
        (key("b", "1.0.0"), snap(&[])),
    ]);
    let requires_build = requires([(key("a", "1.0.0"), false), (key("b", "1.0.0"), true)]);
    let importers = root_importers(&[("a", "1.0.0")]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    assert_eq!(order(&graph), vec![key("b", "1.0.0"), key("a", "1.0.0")]);
}

#[test]
fn deep_chain_orders_leaf_first() {
    let snapshots = HashMap::from([
        (key("a", "1.0.0"), snap(&[("b", "1.0.0")])),
        (key("b", "1.0.0"), snap(&[("c", "1.0.0")])),
        (key("c", "1.0.0"), snap(&[])),
    ]);
    let requires_build = requires([
        (key("a", "1.0.0"), false),
        (key("b", "1.0.0"), false),
        (key("c", "1.0.0"), true),
    ]);
    let importers = root_importers(&[("a", "1.0.0")]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    assert_eq!(order(&graph), vec![key("c", "1.0.0"), key("b", "1.0.0"), key("a", "1.0.0")]);
}

#[test]
fn unrelated_subgraph_excluded() {
    let snapshots = HashMap::from([
        (key("a", "1.0.0"), snap(&[("b", "1.0.0")])),
        (key("b", "1.0.0"), snap(&[])),
        (key("x", "1.0.0"), snap(&[("y", "1.0.0")])),
        (key("y", "1.0.0"), snap(&[])),
    ]);
    let requires_build = requires([
        (key("a", "1.0.0"), false),
        (key("b", "1.0.0"), true),
        (key("x", "1.0.0"), false),
        (key("y", "1.0.0"), true),
    ]);
    let importers = root_importers(&[("a", "1.0.0")]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    dbg!(&graph);
    assert!(
        graph.contains_key(&key("a", "1.0.0")),
        "ancestor of build leaf must appear: {graph:?}",
    );
    assert!(graph.contains_key(&key("b", "1.0.0")), "build leaf must appear: {graph:?}");
    assert!(
        !graph.contains_key(&key("x", "1.0.0")),
        "unreachable ancestor must be excluded: {graph:?}",
    );
    assert!(
        !graph.contains_key(&key("y", "1.0.0")),
        "unreachable build leaf must be excluded: {graph:?}",
    );
}

#[test]
fn parallel_build_leaves_precede_their_root() {
    let snapshots = HashMap::from([
        (key("root", "1.0.0"), snap(&[("a", "1.0.0"), ("b", "1.0.0")])),
        (key("a", "1.0.0"), snap(&[])),
        (key("b", "1.0.0"), snap(&[])),
    ]);
    let requires_build = requires([
        (key("root", "1.0.0"), false),
        (key("a", "1.0.0"), true),
        (key("b", "1.0.0"), true),
    ]);
    let importers = root_importers(&[("root", "1.0.0")]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    let order = order(&graph);
    let mut leaves = order[..2].to_vec();
    leaves.sort_by_key(std::string::ToString::to_string);
    assert_eq!(leaves, vec![key("a", "1.0.0"), key("b", "1.0.0")]);
    assert_eq!(order[2], key("root", "1.0.0"));
}

/// `b` builds nothing, and the walk from `a` reaches `c` first. `b`
/// stays in the graph after `c`, which runs nothing for it.
#[test]
fn non_builder_importer_with_shared_builder_child_is_kept() {
    let snapshots = HashMap::from([
        (key("a", "1.0.0"), snap(&[("c", "1.0.0")])),
        (key("b", "1.0.0"), snap(&[("c", "1.0.0")])),
        (key("c", "1.0.0"), snap(&[])),
    ]);
    let requires_build = requires([
        (key("a", "1.0.0"), true),
        (key("b", "1.0.0"), false),
        (key("c", "1.0.0"), true),
    ]);
    let importers = root_importers(&[("a", "1.0.0"), ("b", "1.0.0")]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    dbg!(&graph);
    assert_eq!(order(&graph), vec![key("c", "1.0.0"), key("a", "1.0.0"), key("b", "1.0.0")]);
}

/// `x` builds and depends on `c`, which builds, through `b`, which does
/// not. The walk from `a` reaches `c` before the walk from `x` reaches it
/// through `b`. The graph keeps `b`, so `x` builds after `c` rather than
/// alongside it.
#[test]
fn a_builder_waits_for_a_builder_it_reaches_through_a_shared_non_builder() {
    let snapshots = HashMap::from([
        (key("a", "1.0.0"), snap(&[("c", "1.0.0")])),
        (key("x", "1.0.0"), snap(&[("b", "1.0.0")])),
        (key("b", "1.0.0"), snap(&[("c", "1.0.0")])),
        (key("c", "1.0.0"), snap(&[])),
    ]);
    let requires_build = requires([
        (key("a", "1.0.0"), false),
        (key("x", "1.0.0"), true),
        (key("b", "1.0.0"), false),
        (key("c", "1.0.0"), true),
    ]);
    let importers = root_importers(&[("a", "1.0.0"), ("x", "1.0.0")]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    dbg!(&graph);
    assert_eq!(graph.get(&key("x", "1.0.0")), Some(&vec![key("b", "1.0.0")]));
    assert_eq!(graph.get(&key("b", "1.0.0")), Some(&vec![key("c", "1.0.0")]));
    let order = order(&graph);
    let position = |name: &str| {
        order
            .iter()
            .position(|key| key.name.to_string() == name)
            .expect("every node is ordered")
    };
    assert!(position("c") < position("b") && position("b") < position("x"), "{order:?}");
}

/// `x` builds and reaches `c`, which builds, through `b` and `a`, which
/// depend on each other and build nothing. The walk from `a` enters `b`
/// before `c`, and `b`'s only way to `c` is the edge back to `a`. The
/// scheduler drops one edge of a cycle it is given, so the graph hands it
/// none: `b` waits for `c` itself, and `x` builds after `c`.
#[test]
fn a_builder_waits_for_a_builder_it_reaches_through_a_dependency_cycle() {
    let snapshots = HashMap::from([
        (key("a", "1.0.0"), snap(&[("b", "1.0.0"), ("c", "1.0.0")])),
        (key("b", "1.0.0"), snap(&[("a", "1.0.0")])),
        (key("c", "1.0.0"), snap(&[])),
        (key("x", "1.0.0"), snap(&[("b", "1.0.0")])),
    ]);
    let requires_build = requires([(key("c", "1.0.0"), true), (key("x", "1.0.0"), true)]);
    let importers = root_importers(&[("a", "1.0.0"), ("x", "1.0.0")]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    dbg!(&graph);
    assert_eq!(cycles(&graph), Vec::<Vec<PackageKey>>::new());
    assert_eq!(graph.get(&key("x", "1.0.0")), Some(&vec![key("a", "1.0.0")]));
    assert_eq!(graph.get(&key("a", "1.0.0")), Some(&vec![key("b", "1.0.0")]));
    assert_eq!(graph.get(&key("b", "1.0.0")), Some(&vec![key("c", "1.0.0")]));
}

#[test]
fn a_dependent_of_a_dependency_cycle_waits_for_every_builder_in_it() {
    let snapshots = HashMap::from([
        (key("a", "1.0.0"), snap(&[("b", "1.0.0"), ("c", "1.0.0")])),
        (key("b", "1.0.0"), snap(&[("a", "1.0.0")])),
        (key("c", "1.0.0"), snap(&[])),
        (key("x", "1.0.0"), snap(&[("b", "1.0.0")])),
    ]);
    let requires_build = requires([
        (key("a", "1.0.0"), true),
        (key("b", "1.0.0"), true),
        (key("c", "1.0.0"), true),
        (key("x", "1.0.0"), true),
    ]);
    let importers = root_importers(&[("a", "1.0.0"), ("x", "1.0.0")]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    dbg!(&graph);
    assert_eq!(cycles(&graph), Vec::<Vec<PackageKey>>::new());
    assert_eq!(
        order(&graph),
        vec![key("c", "1.0.0"), key("b", "1.0.0"), key("a", "1.0.0"), key("x", "1.0.0")],
    );
    assert_eq!(graph.get(&key("x", "1.0.0")), Some(&vec![key("a", "1.0.0")]));
}

/// A chain tens of thousands of snapshots deep is walked on a test
/// thread's stack: the walk keeps its own frames rather than recursing per
/// snapshot.
#[test]
fn a_deep_chain_does_not_overflow_the_stack() {
    const LENGTH: usize = 50_000;
    let names: Vec<String> = (0..LENGTH)
        .map(|index| format!("p{index}"))
        .collect();
    let snapshots: HashMap<PackageKey, SnapshotEntry> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let children: Vec<(&str, &str)> = names
                .get(index + 1)
                .map(|child| (child.as_str(), "1.0.0"))
                .into_iter()
                .collect();
            (key(name, "1.0.0"), snap(&children))
        })
        .collect();
    let requires_build = requires([(key(&names[LENGTH - 1], "1.0.0"), true)]);
    let importers = root_importers(&[("p0", "1.0.0")]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    assert_eq!(graph.len(), LENGTH);
    assert_eq!(graph.first().map(|(key, _)| key), Some(&key(&names[LENGTH - 1], "1.0.0")));
}

/// A snapshot marked in the skip set must NOT enter the build queue
/// even if it carries a configured patch. Skipped nodes are excluded
/// from the build graph entirely, so the patch lookup never finds
/// them. Without this gate, `build_one_snapshot`'s `pkg_dir.exists()`
/// defensive return would still suppress the actual build attempt,
/// but the snapshot would have been queued and the graph walked
/// through it. The gate makes the exclusion correct-by-construction.
#[test]
fn skipped_patched_snapshot_does_not_enter_build_queue() {
    use std::{
        collections::HashSet,
        path::PathBuf,
    };

    let a_key = key("a", "1.0.0");
    let snapshots = HashMap::from([(a_key.clone(), snap(&[]))]);
    let requires_build = requires([(a_key.clone(), false)]);
    let importers = root_importers(&[("a", "1.0.0")]);

    // `a@1.0.0` has a patch configured AND would normally trigger
    // a build via `has_patch` alone (requires_build = false).
    let patches = HashMap::from([(
        a_key.clone(),
        ExtendedPatchInfo {
            hash: "fake-hash".to_string(),
            patch_file_path: Some(PathBuf::from("/dev/null")),
            key: "a@1.0.0".to_string(),
        },
    )]);

    let skipped = SkippedSnapshots::from_set(HashSet::from([a_key]));

    let graph =
        build_graph(&requires_build, Some(&patches), &snapshots, &importers, None, &skipped);

    assert!(
        graph.is_empty(),
        "skipped+patched snapshot must not be queued for build, got {graph:?}",
    );
}

/// A snapshot reachable *only* via a skipped optional parent must not
/// enter the build queue, even if it requires a build. Skipped
/// depPaths are removed from the build graph entirely, so descendants
/// reachable only via that edge are effectively orphans in the build
/// phase.
#[test]
fn skipped_parent_does_not_drag_descendants_into_build_queue() {
    use std::collections::HashSet;

    let root_key = key("root", "1.0.0");
    let s_key = key("s", "1.0.0");
    let c_key = key("c", "1.0.0");
    let snapshots = HashMap::from([
        (root_key.clone(), snap(&[("s", "1.0.0")])),
        (s_key.clone(), snap(&[("c", "1.0.0")])),
        (c_key.clone(), snap(&[])),
    ]);
    let requires_build = requires([(root_key, false), (s_key.clone(), false), (c_key, true)]);
    let importers = root_importers(&[("root", "1.0.0")]);

    let skipped = SkippedSnapshots::from_set(HashSet::from([s_key]));

    let graph = build_graph(&requires_build, None, &snapshots, &importers, None, &skipped);

    assert!(
        graph.is_empty(),
        "C (buildable) reachable only via skipped S must not be queued, got {graph:?}",
    );
}

/// A snapshot reachable via BOTH a skipped parent and a non-skipped
/// parent must still enter the build queue if it requires building,
/// pnpm doesn't propagate "skipped" status to descendants reached by
/// any other (non-skipped) path. This pins that the
/// skip-before-recurse gate doesn't accidentally poison `walked` for
/// the alternate branch.
#[test]
fn descendant_with_non_skipped_parent_still_builds() {
    use std::collections::HashSet;

    let root_key = key("root", "1.0.0");
    let s_key = key("s", "1.0.0");
    let b_key = key("b", "1.0.0");
    let c_key = key("c", "1.0.0");
    let snapshots = HashMap::from([
        (root_key.clone(), snap(&[("s", "1.0.0"), ("b", "1.0.0")])),
        (s_key.clone(), snap(&[("c", "1.0.0")])),
        (b_key.clone(), snap(&[("c", "1.0.0")])),
        (c_key.clone(), snap(&[])),
    ]);
    let requires_build = requires([
        (root_key.clone(), false),
        (s_key.clone(), false),
        (b_key.clone(), false),
        (c_key.clone(), true),
    ]);
    let importers = root_importers(&[("root", "1.0.0")]);

    let skipped = SkippedSnapshots::from_set(HashSet::from([s_key]));

    let graph = build_graph(&requires_build, None, &snapshots, &importers, None, &skipped);

    assert!(graph.contains_key(&c_key), "C reached via non-skipped B must build, got {graph:?}");
    assert!(graph.contains_key(&b_key), "B (ancestor of buildable C) must appear, got {graph:?}");
    assert!(
        graph.contains_key(&root_key),
        "root (ancestor of buildable subtree) must appear, got {graph:?}",
    );
}

#[test]
fn dev_dependency_subtree_is_excluded_when_only_prod_is_included() {
    let prod_key = key("prod-pkg", "1.0.0");
    let dev_key = key("dev-pkg", "1.0.0");
    let dev_child_key = key("dev-child", "1.0.0");
    let snapshots = HashMap::from([
        (prod_key.clone(), snap(&[])),
        (dev_key.clone(), snap(&[("dev-child", "1.0.0")])),
        (dev_child_key.clone(), snap(&[])),
    ]);
    let requires_build = requires([
        (prod_key.clone(), true),
        (dev_key.clone(), false),
        (dev_child_key.clone(), true),
    ]);

    let mut project_snapshot = importer(&[("prod-pkg", "1.0.0")]);
    let dev_map: ResolvedDependencyMap = HashMap::from([(
        name("dev-pkg"),
        ResolvedDependencySpec { specifier: "1.0.0".to_string(), version: ver("1.0.0").into() },
    )]);
    project_snapshot.dev_dependencies = Some(dev_map);
    let importers = HashMap::from([(".".to_string(), project_snapshot)]);

    let graph = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        Some(&[DependencyGroup::Prod]),
        &SkippedSnapshots::default(),
    );
    dbg!(&graph);
    assert!(graph.contains_key(&prod_key), "the prod dependency must build, got {graph:?}");
    assert!(!graph.contains_key(&dev_key), "a dev dependency must not build, got {graph:?}");
    assert!(
        !graph.contains_key(&dev_child_key),
        "a package reached only through a dev dependency must not build, got {graph:?}",
    );

    let unfiltered = build_graph(
        &requires_build,
        None,
        &snapshots,
        &importers,
        None,
        &SkippedSnapshots::default(),
    );
    dbg!(&unfiltered);
    assert!(
        unfiltered.contains_key(&dev_child_key),
        "an unfiltered graph still walks dev dependencies, got {unfiltered:?}",
    );
}
