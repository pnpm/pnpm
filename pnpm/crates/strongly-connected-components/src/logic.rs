//! The logic the contracts in the crate root are stated in: the type
//! invariant, the walk's invariant, and what each step of the walk changes.

use crate::StronglyConnectedComponents;
use creusot_std::{
    invariant::Invariant,
    logic::{
        Int,
        Seq,
    },
    macros::{
        logic,
        variant,
    },
};

mod walk_invariant;
mod walk_steps;

/// The value a node's discovery index or component holds while it has none.
#[logic(open)]
pub fn none() -> Int {
    pearlite! { usize::MAX@ }
}

/// What [`StronglyConnectedComponents::compute`](crate::StronglyConnectedComponents::compute)
/// requires: one `removed` flag per node, and every edge naming a node.
///
/// No edge list holds `usize::MAX` edges, since the largest allocation is
/// `isize::MAX` bytes. Creusot's model of `Vec` bounds a length by
/// `usize::MAX` alone, so the bound is spelled out.
#[logic(open)]
pub fn well_formed(adjacency: Seq<Vec<usize>>, removed: Seq<bool>) -> bool {
    pearlite! {
        removed.len() == adjacency.len()
            && forall<node> 0 <= node && node < adjacency.len() ==>
                adjacency[node]@.len() < usize::MAX@
                && forall<edge> 0 <= edge && edge < adjacency[node]@.len() ==>
                    adjacency[node]@[edge]@ < adjacency.len()
    }
}

/// How many of the first `len` entries of `discovery` are discovered.
#[logic(open)]
#[variant(len)]
pub fn discovered_prefix(discovery: Seq<usize>, len: Int) -> Int {
    pearlite! {
        if len <= 0 {
            0
        } else {
            discovered_prefix(discovery, len - 1)
                + if discovery[len - 1]@ == none() { 0 } else { 1 }
        }
    }
}

/// `node` is somewhere on `stack`.
#[logic(open)]
pub fn stacked(stack: Seq<usize>, node: Int) -> bool {
    pearlite! {
        exists<position> 0 <= position && position < stack.len() && stack[position]@ == node
    }
}

/// Every edge between included nodes points at a node whose component has
/// an index no higher than its source's.
#[logic(open)]
pub fn edges_descend(adjacency: Seq<Vec<usize>>, removed: Seq<bool>, ids: Seq<usize>) -> bool {
    pearlite! {
        forall<node, edge> 0 <= node && node < adjacency.len() && !removed[node]
            && 0 <= edge && edge < adjacency[node]@.len() && !removed[adjacency[node]@[edge]@] ==>
                ids[adjacency[node]@[edge]@]@ <= ids[node]@
    }
}

/// `path` is a walk along the edges of `adjacency` through included nodes,
/// from its first node to its last.
#[logic(open, inline)]
pub fn walks(adjacency: Seq<Vec<usize>>, removed: Seq<bool>, path: Seq<Int>) -> bool {
    pearlite! {
        path.len() > 0
            && (forall<step> 0 <= step && step < path.len() ==>
                0 <= path[step] && path[step] < adjacency.len() && !removed[path[step]])
            && forall<step> 0 <= step && step + 1 < path.len() ==>
                exists<edge> 0 <= edge && edge < adjacency[path[step]]@.len()
                    && adjacency[path[step]]@[edge]@ == path[step + 1]
    }
}

/// Every node marked in `was` and not in `marked` is in `members`.
#[logic(open, inline)]
pub fn lists_popped(was: Seq<bool>, marked: Seq<bool>, members: Seq<usize>) -> bool {
    pearlite! {
        forall<node> 0 <= node && node < marked.len() && was[node] && !marked[node] ==>
            exists<position> 0 <= position && position < members.len() && members[position]@ == node
    }
}

/// `from` reaches `to` along a walk through included nodes.
#[logic(open)]
pub fn reaches(adjacency: Seq<Vec<usize>>, removed: Seq<bool>, from: Int, to: Int) -> bool {
    pearlite! {
        exists<path: Seq<Int>> walks(adjacency, removed, path)
            && path[0] == from && path[path.len() - 1] == to
    }
}

/// Reaching is reflexive on included nodes, follows every edge between
/// them, and is transitive.
#[logic(open, inline)]
pub fn reach_closed(adjacency: Seq<Vec<usize>>, removed: Seq<bool>) -> bool {
    pearlite! {
        (forall<node> 0 <= node && node < adjacency.len() && !removed[node] ==>
            reaches(adjacency, removed, node, node))
        && (forall<node, edge> 0 <= node && node < adjacency.len() && !removed[node]
            && 0 <= edge && edge < adjacency[node]@.len() && !removed[adjacency[node]@[edge]@] ==>
                reaches(adjacency, removed, node, adjacency[node]@[edge]@))
        && (forall<from, by, to> reaches(adjacency, removed, from, by)
            && reaches(adjacency, removed, by, to) ==> reaches(adjacency, removed, from, to))
    }
}

/// `later` is `low` with the entry at `node` brought down to `bound` when it
/// was above it.
#[logic(open)]
pub fn lowered(low: Seq<usize>, later: Seq<usize>, node: Int, bound: Int) -> bool {
    pearlite! {
        later.len() == low.len()
            && later[node]@ == if low[node]@ <= bound { low[node]@ } else { bound }
            && forall<other> 0 <= other && other < low.len() && other != node ==>
                later[other] == low[other]
    }
}

/// Each list in `lists` holds exactly the nodes `labels` gives its index,
/// each once.
#[logic(open, inline)]
pub fn listed(labels: Seq<usize>, lists: Seq<Vec<usize>>) -> bool {
    pearlite! {
        (forall<component, position> 0 <= component && component < lists.len()
            && 0 <= position && position < lists[component]@.len() ==>
                lists[component]@[position]@ < labels.len()
                && labels[lists[component]@[position]@]@ == component)
        && (forall<node> 0 <= node && node < labels.len() && labels[node]@ != none() ==>
            labels[node]@ < lists.len()
            && exists<position> 0 <= position && position < lists[labels[node]@]@.len()
                && lists[labels[node]@]@[position]@ == node)
        && (forall<component, first, second> 0 <= component && component < lists.len()
            && 0 <= first && first < second && second < lists[component]@.len() ==>
                lists[component]@[first] != lists[component]@[second])
    }
}

/// Stated over [`StronglyConnectedComponents::ids`],
/// [`StronglyConnectedComponents::count`] and
/// [`StronglyConnectedComponents::member_lists`] rather than the private
/// fields, so a verified crate downstream can read it.
#[cfg(creusot)]
impl Invariant for StronglyConnectedComponents {
    #[logic(open, inline)]
    fn invariant(self) -> bool {
        pearlite! {
            (forall<node> 0 <= node && node < self.ids().len() ==>
                self.ids()[node]@ == none() || self.ids()[node]@ < self.count())
            && self.member_lists().len() == self.count()
            && listed(self.ids(), self.member_lists())
        }
    }
}

#[cfg(creusot)]
impl StronglyConnectedComponents {
    /// [`Self::component_ids`] in the logic.
    #[logic(open(crate))]
    pub fn ids(self) -> Seq<usize> {
        pearlite! { self.component_of@ }
    }

    /// [`Self::component_count`] in the logic.
    #[logic(open(crate))]
    pub fn count(self) -> Int {
        pearlite! { self.components@.len() }
    }

    /// The number of nodes in `component`.
    #[logic(open(crate))]
    pub fn size(self, component: Int) -> Int {
        pearlite! { self.components@[component]@.len() }
    }

    /// [`Self::components`] in the logic.
    #[logic(open(crate))]
    pub fn member_lists(self) -> Seq<Vec<usize>> {
        pearlite! { self.components@ }
    }
}
