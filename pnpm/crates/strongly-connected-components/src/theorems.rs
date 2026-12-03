//! Properties stated for every graph, each as a verified caller. Creusot
//! proving one is a test passing on all inputs at once.

use crate::{
    StronglyConnectedComponents,
    lemmas::descends_along,
    logic::{
        edges_descend,
        none,
        reaches,
        walks,
        well_formed,
    },
};
use creusot_std::{
    logic::{
        Int,
        Seq,
    },
    macros::{
        ensures,
        proof_assert,
        requires,
    },
    snapshot::Snapshot,
};

/// Every node of a [`StronglyConnectedComponents`] is labelled removed or
/// with a component below the count. The type invariant carries this, so a
/// caller that holds the value needs no precondition to rely on it.
#[requires(node@ < components.ids().len())]
#[ensures(components.ids()[node@]@ == none() || components.ids()[node@]@ < components.count())]
pub fn every_label_is_removed_or_a_component(
    components: &StronglyConnectedComponents,
    node: usize,
) {
}

/// A node a component lists is labelled with that component. The lockfile's
/// and the resolver's callers read both `components` and `component_ids`
/// and rely on the two agreeing.
#[requires(component@ < components.count())]
#[requires(position@ < components.member_lists()[component@]@.len())]
#[ensures(components.ids()[components.member_lists()[component@]@[position@]@]@ == component@)]
pub fn a_listed_node_is_labelled_with_its_component(
    components: &StronglyConnectedComponents,
    component: usize,
    position: usize,
) {
}

/// A node labelled with a component is in that component's list.
#[requires(node@ < components.ids().len() && components.ids()[node@]@ != none())]
#[ensures(exists<position> 0 <= position
    && position < components.member_lists()[components.ids()[node@]@]@.len()
    && components.member_lists()[components.ids()[node@]@]@[position]@ == node@)]
pub fn a_labelled_node_is_in_its_component_list(
    components: &StronglyConnectedComponents,
    node: usize,
) {
}

/// An edge never points at a later component, so visiting the components in
/// index order visits each after every component it has an edge to. The
/// graph hasher hashes the components in that order, and the duplicate peer
/// collapse reads each component's dependencies before the component.
#[requires(well_formed(adjacency@, removed@))]
#[requires(node@ < adjacency@.len() && !removed@[node@])]
#[requires(edge@ < adjacency@[node@]@.len() && !removed@[adjacency@[node@]@[edge@]@])]
#[ensures(result.ids()[adjacency@[node@]@[edge@]@]@ <= result.ids()[node@]@)]
pub fn an_edge_points_at_no_later_component(
    adjacency: &[Vec<usize>],
    removed: &[bool],
    node: usize,
    edge: usize,
) -> StronglyConnectedComponents {
    StronglyConnectedComponents::compute(adjacency, removed)
}

/// Two nodes that reach each other share a component.
#[requires(well_formed(adjacency@, removed@))]
#[requires(walks(adjacency@, removed@, *there) && walks(adjacency@, removed@, *back))]
#[requires(back[0] == there[there.len() - 1] && back[back.len() - 1] == there[0])]
#[ensures(result.ids()[there[0]] == result.ids()[back[0]])]
pub fn nodes_that_reach_each_other_share_a_component(
    adjacency: &[Vec<usize>],
    removed: &[bool],
    there: Snapshot<Seq<Int>>,
    back: Snapshot<Seq<Int>>,
) -> StronglyConnectedComponents {
    let components = StronglyConnectedComponents::compute(adjacency, removed);
    proof_assert! {
        descends_along(adjacency@, removed@, components.ids(), *there);
        descends_along(adjacency@, removed@, components.ids(), *back);
        edges_descend(adjacency@, removed@, components.ids())
    };
    components
}

/// Two nodes in one component reach each other, so a component never holds
/// two nodes that do not. The graph hasher hashes a component with several
/// members as a cycle, and the duplicate peer collapse treats one as cyclic.
#[requires(well_formed(adjacency@, removed@))]
#[requires(left@ < adjacency@.len() && right@ < adjacency@.len() && !removed@[left@])]
#[ensures(result.ids()[left@] == result.ids()[right@] ==>
    reaches(adjacency@, removed@, left@, right@) && reaches(adjacency@, removed@, right@, left@))]
pub fn nodes_in_one_component_reach_each_other(
    adjacency: &[Vec<usize>],
    removed: &[bool],
    left: usize,
    right: usize,
) -> StronglyConnectedComponents {
    StronglyConnectedComponents::compute(adjacency, removed)
}

/// With nothing removed, every node has a component below the count. The
/// audit graph indexes per-component tables by `component_ids` on that
/// promise.
#[requires(well_formed(adjacency@, removed@))]
#[requires(forall<node> 0 <= node && node < removed@.len() ==> !removed@[node])]
#[ensures(forall<node> 0 <= node && node < adjacency@.len() ==>
    result.ids()[node]@ < result.count())]
#[ensures(result.count() <= adjacency@.len())]
pub fn nothing_removed_labels_every_node(
    adjacency: &[Vec<usize>],
    removed: &[bool],
) -> StronglyConnectedComponents {
    StronglyConnectedComponents::compute(adjacency, removed)
}

/// A node left in after more removals can still be asked whether it may
/// lie on a cycle. The task-graph sequencer asks while it removes the
/// members of each cycle it breaks.
#[requires(well_formed(adjacency@, removed_then@))]
#[requires(removed_now@.len() == removed_then@.len())]
#[requires(forall<node> 0 <= node && node < removed_then@.len() && removed_then@[node] ==>
    removed_now@[node])]
#[requires(node@ < adjacency@.len() && !removed_now@[node@])]
pub fn later_removals_keep_the_cycle_filter_callable(
    adjacency: &[Vec<usize>],
    removed_then: &[bool],
    removed_now: &[bool],
    node: usize,
) -> bool {
    StronglyConnectedComponents::compute(adjacency, removed_then).may_lie_on_cycle(node, adjacency)
}

/// A node with an edge to itself may lie on a cycle.
#[requires(well_formed(adjacency@, removed@))]
#[requires(node@ < adjacency@.len() && !removed@[node@])]
#[requires(adjacency@[node@]@.contains(node))]
#[ensures(result)]
pub fn self_loop_may_lie_on_cycle(adjacency: &[Vec<usize>], removed: &[bool], node: usize) -> bool {
    StronglyConnectedComponents::compute(adjacency, removed).may_lie_on_cycle(node, adjacency)
}

/// A removed node shares a component only with other removed nodes.
#[requires(well_formed(adjacency@, removed@))]
#[requires(left@ < adjacency@.len() && right@ < adjacency@.len())]
#[requires(removed@[left@] && !removed@[right@])]
#[ensures(!result)]
pub fn removed_node_shares_nothing_with_an_included_one(
    adjacency: &[Vec<usize>],
    removed: &[bool],
    left: usize,
    right: usize,
) -> bool {
    let components = StronglyConnectedComponents::compute(adjacency, removed);
    proof_assert!(components.ids()[left@]@ == none());
    components.shares_component(left, right)
}
