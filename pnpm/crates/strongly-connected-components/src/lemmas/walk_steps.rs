//! The lemmas that each step of the walk keeps its invariant.

use super::{
    reaches_itself,
    reaching_closed,
    stacked_discoveries_differ,
};
use crate::{
    TarjanWalk,
    logic::{
        TopEdge,
        none,
        reach_closed,
        reaches,
        well_formed,
    },
};
use creusot_std::{
    logic::{
        Int,
        Seq,
    },
    macros::{
        check,
        ensures,
        logic,
        proof_assert,
        requires,
        variant,
    },
    snapshot::Snapshot,
};

/// Every stacked node discovered no earlier than `root`, and before
/// `bound`, reaches `root`: it reaches the node its low link names, which
/// was discovered earlier and no earlier than `root`.
#[logic]
#[requires(reach_closed(adjacency, removed) && walk.low_links_reached(adjacency, removed))]
#[requires(walk.finished_low())]
#[requires(0 <= root && root < walk.node_count() && walk.on_stack@[root])]
#[requires(forall<left, right> 0 <= left && left < walk.node_count()
    && 0 <= right && right < walk.node_count()
    && walk.on_stack@[left] && walk.on_stack@[right]
    && walk.discovery@[left] == walk.discovery@[right] ==> left == right)]
#[requires(forall<node> 0 <= node && node < walk.node_count() && walk.on_stack@[node]
    && walk.discovery@[root]@ < walk.discovery@[node]@ ==>
        walk.discovery@[root]@ <= walk.low_link@[node]@ && !walk.framed(node))]
#[requires(0 <= root && root < adjacency.len() && !removed[root])]
#[ensures(forall<node> 0 <= node && node < walk.node_count() && walk.on_stack@[node]
    && walk.discovery@[root]@ <= walk.discovery@[node]@ && walk.discovery@[node]@ < bound ==>
        reaches(adjacency, removed, node, root))]
#[variant(bound)]
pub(crate) fn back_to_root(
    walk: TarjanWalk,
    adjacency: Seq<Vec<usize>>,
    removed: Seq<bool>,
    root: Int,
    bound: Int,
) {
    pearlite! {
        if bound > 0 {
            back_to_root(walk, adjacency, removed, root, bound - 1)
        } else {
            ()
        }
    }
}

/// Finishing `root` keeps the nodes of every closed component reaching each
/// other: a closed component's nodes reach `root`, which reaches them.
#[logic]
#[requires(well_formed(adjacency, removed))]
#[requires(before.core() && before.respects(removed) && before.node_count() == adjacency.len())]
#[requires(before.reaching(adjacency, removed) && before.finished_low() && before.low_links_nested())]
#[requires(before.components_strong(adjacency, removed))]
#[requires(before.frames@.len() > 0 && before.frames@[before.frames@.len() - 1].0@ == root)]
#[requires(before.finishes(after, root))]
#[ensures(after.components_strong(adjacency, removed))]
pub(crate) fn finishing_keeps_components_strong(
    before: TarjanWalk,
    after: TarjanWalk,
    adjacency: Seq<Vec<usize>>,
    removed: Seq<bool>,
    root: Int,
) {
    pearlite! {
        if before.low_link@[root] == before.discovery@[root] {
            reaching_closed(adjacency, removed);
            reaching_parts(before, adjacency, removed);
            stacked_discoveries_differ(before);
            back_to_root(before, adjacency, removed, root, before.next_discovery@)
        } else {
            ()
        }
    }
}

/// Following the top frame's edge to `to` keeps every frame reaching what was
/// discovered after it, and every stacked node reaching the node its low
/// link names.
#[check(ghost)]
#[requires(well_formed(adjacency@, removed@))]
#[requires(before.core() && before.respects(removed@) && before.node_count() == adjacency@.len())]
#[requires(before.frames_reach(adjacency@, removed@) && before.low_links_reached(adjacency@, removed@))]
#[requires(before.frames@.len() > 0 && before.frames@[before.frames@.len() - 1].0 == node)]
#[requires(edge@ < adjacency@[node@]@.len() && adjacency@[node@]@[edge@] == to)]
#[requires(before.follows(*after, removed@, node@, to))]
#[ensures(after.frames_reach(adjacency@, removed@) && after.low_links_reached(adjacency@, removed@))]
pub(crate) fn following_keeps_reaching(
    before: Snapshot<TarjanWalk>,
    after: Snapshot<TarjanWalk>,
    adjacency: &[Vec<usize>],
    removed: &[bool],
    node: usize,
    to: usize,
    edge: usize,
) {
    proof_assert! { reaching_closed(adjacency@, removed@); reach_closed(adjacency@, removed@) };
    proof_assert! { removed@[to@] || reaches(adjacency@, removed@, node@, to@) };
    proof_assert! {
        removed@[to@] || forall<depth> 0 <= depth && depth < before.frames@.len() ==>
            reaches(adjacency@, removed@, before.frames@[depth].0@, to@)
    };
    proof_assert! { after.frames_reach(adjacency@, removed@) };
    proof_assert! { after.low_links_reached(adjacency@, removed@) };
}

/// Finishing the top frame keeps every frame reaching what was discovered
/// after it, and every stacked node reaching the node its low link names.
#[check(ghost)]
#[requires(well_formed(adjacency@, removed@))]
#[requires(before.core() && before.respects(removed@) && before.node_count() == adjacency@.len())]
#[requires(before.frames_reach(adjacency@, removed@) && before.low_links_reached(adjacency@, removed@))]
#[requires(before.frames@.len() > 0 && before.frames@[before.frames@.len() - 1].0 == node)]
#[requires(before.finishes(*after, node@))]
#[ensures(after.frames_reach(adjacency@, removed@) && after.low_links_reached(adjacency@, removed@))]
pub(crate) fn finishing_keeps_reaching(
    before: Snapshot<TarjanWalk>,
    after: Snapshot<TarjanWalk>,
    adjacency: &[Vec<usize>],
    removed: &[bool],
    node: usize,
) {
    proof_assert! { reaching_closed(adjacency@, removed@); reach_closed(adjacency@, removed@) };
    proof_assert! { after.frames_reach(adjacency@, removed@) };
    proof_assert! { after.low_links_reached(adjacency@, removed@) };
}

/// A walk that has only discovered `root` reaches what it should.
#[logic]
#[requires(0 <= root && root < adjacency.len() && !removed[root])]
#[requires(walk.frames@.len() == 1 && walk.frames@[0].0@ == root)]
#[requires(forall<node> 0 <= node && node < walk.node_count() && walk.on_stack@[node] ==> node == root)]
#[requires(walk.low_link@[root] == walk.discovery@[root] && root < walk.node_count())]
#[ensures(walk.reaching(adjacency, removed))]
pub(crate) fn rooted_reaching(
    walk: TarjanWalk,
    adjacency: Seq<Vec<usize>>,
    removed: Seq<bool>,
    root: Int,
) {
    pearlite! { reaches_itself(adjacency, removed, root) }
}

/// What [`TarjanWalk::reaching`] says, for a proof that needs its parts.
#[logic]
#[ensures(walk.reaching(adjacency, removed)
    == (walk.frames_reach(adjacency, removed) && walk.low_links_reached(adjacency, removed)))]
pub(crate) fn reaching_parts(walk: TarjanWalk, adjacency: Seq<Vec<usize>>, removed: Seq<bool>) {}

/// Moving the top frame to its next edge changes nothing about reaching.
#[check(ghost)]
#[requires(before.reaching(adjacency@, removed@))]
#[requires(after.frames@.len() == before.frames@.len()
    && forall<depth> 0 <= depth && depth < before.frames@.len() ==>
        after.frames@[depth].0 == before.frames@[depth].0)]
#[requires(after.discovery@ == before.discovery@ && after.low_link@ == before.low_link@)]
#[requires(after.on_stack@ == before.on_stack@)]
#[ensures(after.reaching(adjacency@, removed@))]
pub(crate) fn advance_keeps_reaching(
    before: Snapshot<TarjanWalk>,
    after: Snapshot<TarjanWalk>,
    adjacency: &[Vec<usize>],
    removed: &[bool],
) {
    proof_assert! { reaching_parts(*before, adjacency@, removed@); reaching_parts(*after, adjacency@, removed@); true };
}

/// Following the top frame's edge keeps the walk's invariants about the
/// edges it has looked at and about reaching. A ghost function, so that its
/// caller proves each precondition as a goal of its own.
#[check(ghost)]
#[requires(well_formed(adjacency@, removed@))]
#[requires(before.core() && before.respects(removed@) && before.node_count() == adjacency@.len())]
#[requires(before.frames_settled(adjacency@, removed@, TopEdge::Pending) && before.finished_settled(adjacency@, removed@))]
#[requires(before.reaching(adjacency@, removed@))]
#[requires(before.frames@.len() > 0 && before.frames@[before.frames@.len() - 1].0 == node)]
#[requires(before.frames@[before.frames@.len() - 1].1@ == edge@ + 1)]
#[requires(edge@ < adjacency@[node@]@.len() && adjacency@[node@]@[edge@] == to)]
#[requires(before.follows(*after, removed@, node@, to))]
#[requires(before.frames_within(adjacency@, 1) && before.components_ordered(adjacency@, removed@))]
#[ensures(after.frames_settled(adjacency@, removed@, TopEdge::Settled) && after.finished_settled(adjacency@, removed@))]
#[ensures(after.reaching(adjacency@, removed@))]
#[ensures(after.frames_within(adjacency@, 0) && after.components_ordered(adjacency@, removed@))]
pub(crate) fn follow_keeps_walking(
    before: Snapshot<TarjanWalk>,
    after: Snapshot<TarjanWalk>,
    adjacency: &[Vec<usize>],
    removed: &[bool],
    node: usize,
    to: usize,
    edge: usize,
) {
    proof_assert! {
        reaching_parts(*before, adjacency@, removed@);
        before.frames_reach(adjacency@, removed@) && before.low_links_reached(adjacency@, removed@)
    };
    following_keeps_reaching(before, after, adjacency, removed, node, to, edge);
    proof_assert! { reaching_parts(*after, adjacency@, removed@); after.reaching(adjacency@, removed@) };
    proof_assert! {
        forall<from, target> 0 <= from && from < before.node_count()
            && 0 <= target && target < before.node_count()
            && before.discovery@[from]@ != none() && before.settled(removed@, from, target) ==>
                after.settled(removed@, from, target)
    };
    proof_assert! {
        after.settled(removed@, node@, to@)
            || (after.frames@.len() == before.frames@.len() + 1
                && after.frames@[before.frames@.len()].0 == to)
    };
    proof_assert! { after.frames_settled(adjacency@, removed@, TopEdge::Settled) };
    proof_assert! { after.finished_settled(adjacency@, removed@) };
    proof_assert! { after.frames_within(adjacency@, 0) };
    proof_assert! { after.components_ordered(adjacency@, removed@) };
}

/// Closing the top frame keeps every edge the walk has looked at settled,
/// and the closed components in order.
#[check(ghost)]
#[requires(well_formed(adjacency@, removed@))]
#[requires(before.core() && before.respects(removed@) && before.node_count() == adjacency@.len())]
#[requires(before.frames_settled(adjacency@, removed@, TopEdge::Pending) && before.finished_settled(adjacency@, removed@))]
#[requires(before.components_ordered(adjacency@, removed@) && before.low_links_nested())]
#[requires(before.frames@.len() > 0 && before.frames@[before.frames@.len() - 1].0 == node)]
#[requires(before.frames@[before.frames@.len() - 1].1@ > adjacency@[node@]@.len())]
#[requires(before.finishes(*after, node@) && after.core())]
#[ensures(after.frames_settled(adjacency@, removed@, TopEdge::Settled) && after.finished_settled(adjacency@, removed@))]
#[ensures(after.components_ordered(adjacency@, removed@))]
pub(crate) fn finish_keeps_settled(
    before: Snapshot<TarjanWalk>,
    after: Snapshot<TarjanWalk>,
    adjacency: &[Vec<usize>],
    removed: &[bool],
    node: usize,
) {
    proof_assert! {
        forall<edge> 0 <= edge && edge < adjacency@[node@]@.len() ==>
            before.settled(removed@, node@, adjacency@[node@]@[edge]@)
    };
    proof_assert! {
        forall<from, target> 0 <= from && from < before.node_count()
            && 0 <= target && target < before.node_count()
            && before.settled(removed@, from, target) ==> after.settled(removed@, from, target)
    };
    proof_assert! {
        before.frames@.len() > 1 ==>
            after.settled(removed@, before.frames@[before.frames@.len() - 2].0@, node@)
    };
    proof_assert! { after.finished_settled(adjacency@, removed@) };
    proof_assert! {
        before.low_link@[node@] == before.discovery@[node@] ==>
            forall<member> 0 <= member && member < before.node_count() && before.on_stack@[member]
                && before.discovery@[node@]@ <= before.discovery@[member]@ ==>
                    before.discovery@[node@]@ <= before.low_link@[member]@
                    && (member == node@ || !before.framed(member))
    };
}

/// Closing the top frame keeps the walk's invariants about the edges it has
/// looked at, about reaching, and about the closed components. A ghost
/// function, so that its caller proves each precondition as a goal of its
/// own.
#[check(ghost)]
#[requires(well_formed(adjacency@, removed@))]
#[requires(before.core() && before.respects(removed@) && before.node_count() == adjacency@.len())]
#[requires(before.frames_settled(adjacency@, removed@, TopEdge::Pending) && before.finished_settled(adjacency@, removed@))]
#[requires(before.reaching(adjacency@, removed@) && before.finished_low() && before.low_links_nested())]
#[requires(before.components_strong(adjacency@, removed@) && before.components_ordered(adjacency@, removed@))]
#[requires(before.frames@.len() > 0 && before.frames@[before.frames@.len() - 1].0 == node)]
#[requires(before.frames@[before.frames@.len() - 1].1@ > adjacency@[node@]@.len())]
#[requires(before.finishes(*after, node@) && after.core())]
#[requires(before.frames_within(adjacency@, 1))]
#[ensures(after.frames_settled(adjacency@, removed@, TopEdge::Settled) && after.finished_settled(adjacency@, removed@))]
#[ensures(after.reaching(adjacency@, removed@) && after.components_strong(adjacency@, removed@))]
#[ensures(after.components_ordered(adjacency@, removed@) && after.frames_within(adjacency@, 0))]
pub(crate) fn finish_keeps_walking(
    before: Snapshot<TarjanWalk>,
    after: Snapshot<TarjanWalk>,
    adjacency: &[Vec<usize>],
    removed: &[bool],
    node: usize,
) {
    finish_keeps_settled(before, after, adjacency, removed, node);
    proof_assert! {
        reaching_parts(*before, adjacency@, removed@);
        before.frames_reach(adjacency@, removed@) && before.low_links_reached(adjacency@, removed@)
    };
    finishing_keeps_reaching(before, after, adjacency, removed, node);
    proof_assert! { reaching_parts(*after, adjacency@, removed@); after.reaching(adjacency@, removed@) };
    proof_assert! {
        finishing_keeps_components_strong(*before, *after, adjacency@, removed@, node@);
        after.components_strong(adjacency@, removed@)
    };
}
