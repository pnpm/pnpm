//! The lemmas the proofs of the walk's invariant call.

use super::logic::{
    discovered_prefix,
    edges_descend,
    lists_popped,
    none,
    reach_closed,
    reaches,
    stacked,
    walks,
    well_formed,
};
use crate::TarjanWalk;
use creusot_std::{
    logic::{
        Int,
        Seq,
        such_that,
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

#[logic]
#[requires(0 <= len && len <= discovery.len())]
#[ensures(0 <= discovered_prefix(discovery, len) && discovered_prefix(discovery, len) <= len)]
#[variant(len)]
pub fn discovered_prefix_bounds(discovery: Seq<usize>, len: Int) {
    pearlite! {
        if len > 0 {
            discovered_prefix_bounds(discovery, len - 1)
        }
    }
}

#[logic]
#[requires(0 <= len && len <= discovery.len())]
#[requires(forall<node> 0 <= node && node < len ==> discovery[node]@ == none())]
#[ensures(discovered_prefix(discovery, len) == 0)]
#[variant(len)]
pub fn discovered_prefix_of_undiscovered(discovery: Seq<usize>, len: Int) {
    pearlite! {
        if len > 0 {
            discovered_prefix_of_undiscovered(discovery, len - 1)
        }
    }
}

#[logic]
#[requires(0 <= len && len <= node && node < discovery.len())]
#[ensures(discovered_prefix(discovery.set(node, index), len) == discovered_prefix(discovery, len))]
#[variant(len)]
pub fn discovered_prefix_before(discovery: Seq<usize>, node: Int, index: usize, len: Int) {
    pearlite! {
        if len > 0 {
            discovered_prefix_before(discovery, node, index, len - 1)
        }
    }
}

/// Discovering one node adds one to every prefix that holds it.
#[logic]
#[requires(0 <= node && node < len && len <= discovery.len())]
#[requires(discovery[node]@ == none() && index@ != none())]
#[ensures(discovered_prefix(discovery.set(node, index), len) == discovered_prefix(discovery, len) + 1)]
#[variant(len)]
pub fn discovered_prefix_discover(discovery: Seq<usize>, node: Int, index: usize, len: Int) {
    pearlite! {
        if len - 1 > node {
            discovered_prefix_discover(discovery, node, index, len - 1)
        } else {
            discovered_prefix_before(discovery, node, index, node)
        }
    }
}

/// A prefix holding an undiscovered node is not wholly discovered.
#[logic]
#[requires(0 <= node && node < len && len <= discovery.len())]
#[requires(discovery[node]@ == none())]
#[ensures(discovered_prefix(discovery, len) < len)]
#[variant(len)]
pub fn discovered_prefix_missing(discovery: Seq<usize>, node: Int, len: Int) {
    pearlite! {
        if len - 1 > node {
            discovered_prefix_missing(discovery, node, len - 1)
        } else {
            discovered_prefix_bounds(discovery, len - 1)
        }
    }
}

/// Unmarking `member` and pushing it onto `members` keeps every unmarked
/// node listed.
#[logic]
#[requires(lists_popped(was, marked, members))]
#[requires(later.len() == marked.len() && 0 <= member@ && member@ < marked.len() && !later[member@])]
#[requires(forall<node> 0 <= node && node < marked.len() && node != member@ ==> later[node] == marked[node])]
#[ensures(lists_popped(was, later, members.snoc(member)))]
pub fn pop_keeps_popped_listed(
    was: Seq<bool>,
    marked: Seq<bool>,
    later: Seq<bool>,
    members: Seq<usize>,
    member: usize,
) {
}

/// Pushing keeps every stacked node and stacks the pushed one.
#[logic]
#[ensures(forall<node> stacked(stack, node) ==> stacked(stack.snoc(item), node))]
#[ensures(stacked(stack.snoc(item), item@))]
pub fn stacked_push(stack: Seq<usize>, item: usize) {}

/// Shortening a prefix of `base` by one keeps every stacked node but the
/// one it drops.
#[logic]
#[requires(0 < len && len <= base.len())]
#[ensures(forall<node> stacked(base.subsequence(0, len), node) && base[len - 1]@ != node ==>
    stacked(base.subsequence(0, len - 1), node))]
pub fn stacked_prefix_pop(base: Seq<usize>, len: Int) {}

/// Component indices that no edge raises are not raised along a walk either.
#[logic]
#[requires(edges_descend(adjacency, removed, ids))]
#[requires(walks(adjacency, removed, path))]
#[ensures(ids[path[path.len() - 1]]@ <= ids[path[0]]@)]
#[variant(path.len())]
pub fn descends_along(
    adjacency: Seq<Vec<usize>>,
    removed: Seq<bool>,
    ids: Seq<usize>,
    path: Seq<Int>,
) {
    pearlite! {
        if path.len() > 1 {
            descends_along(adjacency, removed, ids, path.subsequence(1, path.len()))
        }
    }
}

/// An included node reaches itself.
#[logic]
#[requires(0 <= node && node < adjacency.len() && !removed[node])]
#[ensures(walks(adjacency, removed, Seq::singleton(node)))]
#[ensures(reaches(adjacency, removed, node, node))]
pub fn reaches_itself(adjacency: Seq<Vec<usize>>, removed: Seq<bool>, node: Int) {}

/// Pushing keeps every earlier element where it was and puts the new one
/// last.
#[logic]
#[ensures(forall<position> 0 <= position && position < items.len() ==>
    items.snoc(item)[position] == items[position])]
#[ensures(items.snoc(item)[items.len()] == item && items.snoc(item).len() == items.len() + 1)]
pub fn snoc_positions(items: Seq<Int>, item: Int) {}

/// Following one more edge, to an included node, extends a walk.
#[logic]
#[requires(well_formed(adjacency, removed) && walks(adjacency, removed, path))]
#[requires(0 <= edge && edge < adjacency[path[path.len() - 1]]@.len())]
#[requires(!removed[adjacency[path[path.len() - 1]]@[edge]@])]
#[ensures(walks(adjacency, removed, path.snoc(adjacency[path[path.len() - 1]]@[edge]@)))]
pub fn walk_extends(adjacency: Seq<Vec<usize>>, removed: Seq<bool>, path: Seq<Int>, edge: Int) {
    pearlite! { snoc_positions(path, adjacency[path[path.len() - 1]]@[edge]@) }
}

/// A node reaches whatever an edge leads to from a node it reaches.
#[logic]
#[requires(well_formed(adjacency, removed) && reaches(adjacency, removed, from, by))]
#[requires(0 <= edge && edge < adjacency[by]@.len() && !removed[adjacency[by]@[edge]@])]
#[ensures(reaches(adjacency, removed, from, adjacency[by]@[edge]@))]
pub fn reaches_step(adjacency: Seq<Vec<usize>>, removed: Seq<bool>, from: Int, by: Int, edge: Int) {
    pearlite! {
        let path = such_that(|path: Seq<Int>| walks(adjacency, removed, path)
            && path[0] == from && path[path.len() - 1] == by);
        walk_extends(adjacency, removed, path, edge)
    }
}

/// A walk's first `len` nodes are a walk.
#[logic]
#[requires(walks(adjacency, removed, path) && 0 < len && len <= path.len())]
#[ensures(walks(adjacency, removed, path.subsequence(0, len)))]
pub fn walk_prefix(adjacency: Seq<Vec<usize>>, removed: Seq<bool>, path: Seq<Int>, len: Int) {}

/// A node reaches the end of any walk that starts at a node it reaches.
#[logic]
#[requires(well_formed(adjacency, removed) && walks(adjacency, removed, path))]
#[requires(reaches(adjacency, removed, from, path[0]))]
#[ensures(reaches(adjacency, removed, from, path[path.len() - 1]))]
#[variant(path.len())]
pub fn reaches_along(adjacency: Seq<Vec<usize>>, removed: Seq<bool>, from: Int, path: Seq<Int>) {
    pearlite! {
        if path.len() > 1 {
            let last = path.len() - 1;
            walk_prefix(adjacency, removed, path, last);
            reaches_along(adjacency, removed, from, path.subsequence(0, last));
            let edge = such_that(|edge: Int| 0 <= edge && edge < adjacency[path[last - 1]]@.len()
                && adjacency[path[last - 1]]@[edge]@ == path[last]);
            reaches_step(adjacency, removed, from, path[last - 1], edge)
        }
    }
}

/// Reaching is transitive.
#[logic]
#[requires(well_formed(adjacency, removed))]
#[requires(reaches(adjacency, removed, from, by) && reaches(adjacency, removed, by, to))]
#[ensures(reaches(adjacency, removed, from, to))]
pub fn reaches_through(
    adjacency: Seq<Vec<usize>>,
    removed: Seq<bool>,
    from: Int,
    by: Int,
    to: Int,
) {
    pearlite! {
        let path = such_that(|path: Seq<Int>| walks(adjacency, removed, path)
            && path[0] == by && path[path.len() - 1] == to);
        reaches_along(adjacency, removed, from, path)
    }
}

/// Reaching is reflexive on included nodes, follows every edge between
/// them, and is transitive. Each part is proved by contradiction from the
/// lemma for one instance.
#[logic]
#[requires(well_formed(adjacency, removed))]
#[ensures(reach_closed(adjacency, removed))]
pub fn reaching_closed(adjacency: Seq<Vec<usize>>, removed: Seq<bool>) {
    pearlite! {
        if exists<node> 0 <= node && node < adjacency.len() && !removed[node]
            && !reaches(adjacency, removed, node, node)
        {
            let node = such_that(|node: Int| 0 <= node && node < adjacency.len() && !removed[node]
                && !reaches(adjacency, removed, node, node));
            reaches_itself(adjacency, removed, node)
        } else if exists<node, edge> 0 <= node && node < adjacency.len() && !removed[node]
            && 0 <= edge && edge < adjacency[node]@.len() && !removed[adjacency[node]@[edge]@]
            && !reaches(adjacency, removed, node, adjacency[node]@[edge]@)
        {
            let pair = such_that(|pair: (Int, Int)| 0 <= pair.0 && pair.0 < adjacency.len()
                && !removed[pair.0] && 0 <= pair.1 && pair.1 < adjacency[pair.0]@.len()
                && !removed[adjacency[pair.0]@[pair.1]@]
                && !reaches(adjacency, removed, pair.0, adjacency[pair.0]@[pair.1]@));
            reaches_itself(adjacency, removed, pair.0);
            reaches_step(adjacency, removed, pair.0, pair.0, pair.1)
        } else if exists<from, by, to> reaches(adjacency, removed, from, by)
            && reaches(adjacency, removed, by, to) && !reaches(adjacency, removed, from, to)
        {
            let triple = such_that(|triple: (Int, Int, Int)| reaches(adjacency, removed, triple.0, triple.1)
                && reaches(adjacency, removed, triple.1, triple.2)
                && !reaches(adjacency, removed, triple.0, triple.2));
            reaches_through(adjacency, removed, triple.0, triple.1, triple.2)
        } else {
            ()
        }
    }
}

/// Two stacked nodes with one discovery index are one node.
#[logic]
#[requires(walk.stack_ordered())]
#[ensures(forall<left, right> 0 <= left && left < walk.node_count()
    && 0 <= right && right < walk.node_count()
    && walk.on_stack@[left] && walk.on_stack@[right]
    && walk.discovery@[left] == walk.discovery@[right] ==> left == right)]
pub(crate) fn stacked_discoveries_differ(walk: TarjanWalk) {}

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

/// What `reaching` says, for a proof that needs its parts.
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
#[requires(before.frames_settled(adjacency@, removed@, true) && before.finished_settled(adjacency@, removed@))]
#[requires(before.reaching(adjacency@, removed@))]
#[requires(before.frames@.len() > 0 && before.frames@[before.frames@.len() - 1].0 == node)]
#[requires(before.frames@[before.frames@.len() - 1].1@ == edge@ + 1)]
#[requires(edge@ < adjacency@[node@]@.len() && adjacency@[node@]@[edge@] == to)]
#[requires(before.follows(*after, removed@, node@, to))]
#[requires(before.frames_within(adjacency@, 1) && before.components_ordered(adjacency@, removed@))]
#[ensures(after.frames_settled(adjacency@, removed@, false) && after.finished_settled(adjacency@, removed@))]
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
    proof_assert! { after.frames_settled(adjacency@, removed@, false) };
    proof_assert! { after.finished_settled(adjacency@, removed@) };
    proof_assert! { after.frames_within(adjacency@, 0) };
    proof_assert! { after.components_ordered(adjacency@, removed@) };
}

/// Closing the top frame keeps every edge the walk has looked at settled,
/// and the closed components in order.
#[check(ghost)]
#[requires(well_formed(adjacency@, removed@))]
#[requires(before.core() && before.respects(removed@) && before.node_count() == adjacency@.len())]
#[requires(before.frames_settled(adjacency@, removed@, true) && before.finished_settled(adjacency@, removed@))]
#[requires(before.components_ordered(adjacency@, removed@) && before.low_links_nested())]
#[requires(before.frames@.len() > 0 && before.frames@[before.frames@.len() - 1].0 == node)]
#[requires(before.frames@[before.frames@.len() - 1].1@ > adjacency@[node@]@.len())]
#[requires(before.finishes(*after, node@) && after.core())]
#[ensures(after.frames_settled(adjacency@, removed@, false) && after.finished_settled(adjacency@, removed@))]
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
#[requires(before.frames_settled(adjacency@, removed@, true) && before.finished_settled(adjacency@, removed@))]
#[requires(before.reaching(adjacency@, removed@) && before.finished_low() && before.low_links_nested())]
#[requires(before.components_strong(adjacency@, removed@) && before.components_ordered(adjacency@, removed@))]
#[requires(before.frames@.len() > 0 && before.frames@[before.frames@.len() - 1].0 == node)]
#[requires(before.frames@[before.frames@.len() - 1].1@ > adjacency@[node@]@.len())]
#[requires(before.finishes(*after, node@) && after.core())]
#[requires(before.frames_within(adjacency@, 1))]
#[ensures(after.frames_settled(adjacency@, removed@, false) && after.finished_settled(adjacency@, removed@))]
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
