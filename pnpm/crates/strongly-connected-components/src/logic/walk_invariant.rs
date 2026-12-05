//! The walk's invariant: what holds of a [`TarjanWalk`] between two steps.

use super::{
    discovered_prefix,
    listed,
    none,
    reaches,
    stacked,
};
use crate::TarjanWalk;
use creusot_std::{
    logic::{
        Int,
        Seq,
    },
    macros::logic,
};

/// What [`TarjanWalk::frames_settled`] allows of the last edge before the top
/// frame's position.
pub(crate) enum TopEdge {
    /// The walk has taken the edge and not yet settled it.
    Pending,
    /// The edge is settled.
    Settled,
}

/// Each predicate reads the node count off `discovery`.
#[cfg(creusot)]
impl TarjanWalk {
    #[logic(open(crate), inline)]
    pub(crate) fn node_count(self) -> Int {
        pearlite! { self.discovery@.len() }
    }

    /// Every per-node vector has one entry per node.
    #[logic(open(crate), inline)]
    pub(crate) fn sized(self) -> bool {
        pearlite! {
            self.low_link@.len() == self.node_count()
                && self.on_stack@.len() == self.node_count()
                && self.component_of@.len() == self.node_count()
        }
    }

    /// Every stacked node is a discovered node marked on the stack.
    #[logic(open(crate), inline)]
    pub(crate) fn stack_marked(self) -> bool {
        pearlite! {
            forall<position> 0 <= position && position < self.stack@.len() ==>
                self.stack@[position]@ < self.node_count()
                && self.on_stack@[self.stack@[position]@]
                && self.discovery@[self.stack@[position]@]@ != none()
        }
    }

    /// The stack is in discovery order.
    #[logic(open(crate), inline)]
    pub(crate) fn stack_sorted(self) -> bool {
        pearlite! {
            forall<lower, upper> 0 <= lower && lower < upper && upper < self.stack@.len() ==>
                self.discovery@[self.stack@[lower]@]@ < self.discovery@[self.stack@[upper]@]@
        }
    }

    /// Every node marked on the stack is on it.
    #[logic(open(crate), inline)]
    pub(crate) fn marks_stacked(self) -> bool {
        pearlite! {
            forall<node> 0 <= node && node < self.node_count() && self.on_stack@[node] ==>
                stacked(self.stack@, node)
        }
    }

    /// The stack holds exactly the nodes marked on it, in discovery order.
    #[logic(open(crate), inline)]
    pub(crate) fn stack_ordered(self) -> bool {
        pearlite! { self.stack_marked() && self.stack_sorted() && self.marks_stacked() }
    }

    /// The open frames are stacked nodes in discovery order.
    #[logic(open(crate), inline)]
    pub(crate) fn frames_ordered(self) -> bool {
        pearlite! {
            (forall<depth> 0 <= depth && depth < self.frames@.len() ==>
                self.frames@[depth].0@ < self.node_count()
                && self.on_stack@[self.frames@[depth].0@])
            && (forall<lower, upper> 0 <= lower && lower < upper && upper < self.frames@.len() ==>
                self.discovery@[self.frames@[lower].0@]@ < self.discovery@[self.frames@[upper].0@]@)
        }
    }

    /// The bottom frame is the bottom of the stack, and the stack empties
    /// with the frames.
    #[logic(open(crate), inline)]
    pub(crate) fn frames_rooted(self) -> bool {
        pearlite! {
            (self.frames@.len() > 0 ==>
                self.stack@.len() > 0 && self.frames@[0].0 == self.stack@[0])
            && (self.frames@.len() == 0 ==> self.stack@.len() == 0)
        }
    }

    /// `next_discovery` counts the discovered nodes, and every component
    /// took at least one of them off the stack.
    #[logic(open(crate), inline)]
    pub(crate) fn counted(self) -> bool {
        pearlite! {
            self.next_discovery@ == discovered_prefix(self.discovery@, self.node_count())
            && self.next_discovery@ <= self.node_count()
            && (forall<node> 0 <= node && node < self.node_count()
                && self.discovery@[node]@ != none() ==>
                self.discovery@[node]@ < self.next_discovery@)
            && self.components@.len() + self.stack@.len() <= self.next_discovery@
        }
    }

    /// A discovered node is on the stack or in a component; an undiscovered
    /// one is neither.
    #[logic(open(crate), inline)]
    pub(crate) fn labelled(self) -> bool {
        pearlite! {
            forall<node> 0 <= node && node < self.node_count() ==>
                (self.discovery@[node]@ == none() ==>
                    !self.on_stack@[node] && self.component_of@[node]@ == none())
                && (self.discovery@[node]@ != none() ==>
                    self.on_stack@[node] || self.component_of@[node]@ != none())
                && (self.component_of@[node]@ == none()
                    || self.component_of@[node]@ < self.components@.len())
                && (self.on_stack@[node] ==> self.component_of@[node]@ == none())
        }
    }

    /// Each closed component lists the nodes labelled with it.
    #[logic(open(crate), inline)]
    pub(crate) fn components_listed(self) -> bool {
        pearlite! { listed(self.component_of@, self.components@) }
    }

    /// A stacked node's low link lies between the discovery index of the
    /// bottom of the stack and its own.
    #[logic(open(crate), inline)]
    pub(crate) fn low_links_bounded(self) -> bool {
        pearlite! {
            forall<node> 0 <= node && node < self.node_count() && self.on_stack@[node] ==>
                self.low_link@[node]@ <= self.discovery@[node]@
                && self.discovery@[self.stack@[0]@]@ <= self.low_link@[node]@
        }
    }

    /// Everything but the link between the frames and the stack, which
    /// [`Self::finish_node`] breaks while it closes a component.
    #[logic(open(crate), inline)]
    pub(crate) fn core_unrooted(self) -> bool {
        pearlite! {
            self.sized()
                && self.stack_ordered()
                && self.frames_ordered()
                && self.counted()
                && self.labelled()
                && self.components_listed()
                && self.low_links_bounded()
        }
    }

    #[logic(open(crate), inline)]
    pub(crate) fn core(self) -> bool {
        pearlite! { self.core_unrooted() && self.frames_rooted() }
    }

    /// No removed node is discovered.
    #[logic(open(crate), inline)]
    pub(crate) fn respects(self, removed: Seq<bool>) -> bool {
        pearlite! {
            removed.len() == self.node_count()
                && forall<node> 0 <= node && node < removed.len() && removed[node] ==>
                    self.discovery@[node]@ == none()
        }
    }

    /// Each frame's edge position is within its edge list, the top one
    /// possibly `top_slack` past it, which is how [`Self::step`] hands a
    /// finished frame to [`Self::finish_node`].
    #[logic(open(crate), inline)]
    pub(crate) fn frames_within(self, adjacency: Seq<Vec<usize>>, top_slack: Int) -> bool {
        pearlite! {
            forall<depth> 0 <= depth && depth < self.frames@.len() ==>
                self.frames@[depth].0@ < adjacency.len()
                && self.frames@[depth].1@ <= adjacency[self.frames@[depth].0@]@.len()
                    + if depth == self.frames@.len() - 1 { top_slack } else { 0 }
        }
    }

    /// Nothing discovered in `self` is undiscovered in `later`.
    #[logic(open(crate), inline)]
    pub(crate) fn discovered_within(self, later: Self) -> bool {
        pearlite! {
            forall<node> 0 <= node && node < self.node_count()
                && self.discovery@[node]@ != none() ==>
                later.discovery@[node]@ != none()
        }
    }

    /// `node`'s edge to `to` needs nothing more from the walk: `to` is
    /// removed, in a component, or stacked with a discovery index no lower
    /// than `node`'s low link.
    #[logic(open(crate), inline)]
    pub(crate) fn settled(self, removed: Seq<bool>, node: Int, to: Int) -> bool {
        pearlite! {
            removed[to]
                || self.component_of@[to]@ != none()
                || (self.on_stack@[to] && self.low_link@[node]@ <= self.discovery@[to]@)
        }
    }

    /// Every edge of a node in a component points at a component closed no
    /// later.
    #[logic(open(crate), inline)]
    pub(crate) fn components_ordered(self, adjacency: Seq<Vec<usize>>, removed: Seq<bool>) -> bool {
        pearlite! {
            forall<node, edge> 0 <= node && node < self.node_count()
                && self.component_of@[node]@ != none()
                && 0 <= edge && edge < adjacency[node]@.len() ==>
                    removed[adjacency[node]@[edge]@]
                    || (self.component_of@[adjacency[node]@[edge]@]@ != none()
                        && self.component_of@[adjacency[node]@[edge]@]@
                            <= self.component_of@[node]@)
        }
    }

    /// `node` has an open frame.
    #[logic(open(crate), inline)]
    pub(crate) fn framed(self, node: Int) -> bool {
        pearlite! {
            exists<depth> 0 <= depth && depth < self.frames@.len() && self.frames@[depth].0@ == node
        }
    }

    /// Every edge of a stacked node whose frame is closed is settled.
    #[logic(open(crate), inline)]
    pub(crate) fn finished_settled(self, adjacency: Seq<Vec<usize>>, removed: Seq<bool>) -> bool {
        pearlite! {
            forall<node, edge> 0 <= node && node < self.node_count()
                && self.on_stack@[node] && !self.framed(node)
                && 0 <= edge && edge < adjacency[node]@.len() ==>
                    self.settled(removed, node, adjacency[node]@[edge]@)
        }
    }

    /// Each open frame's edges before its position are settled, except that
    /// the last one may lead to the frame above, or, on the top frame, be as
    /// `top_edge` allows.
    #[logic(open(crate), inline)]
    pub(crate) fn frames_settled(
        self,
        adjacency: Seq<Vec<usize>>,
        removed: Seq<bool>,
        top_edge: TopEdge,
    ) -> bool {
        pearlite! {
            forall<depth, edge> 0 <= depth && depth < self.frames@.len()
                && 0 <= edge && edge < self.frames@[depth].1@
                && edge < adjacency[self.frames@[depth].0@]@.len() ==>
                    self.settled(removed, self.frames@[depth].0@, adjacency[self.frames@[depth].0@]@[edge]@)
                    || (edge == self.frames@[depth].1@ - 1
                        && ((depth + 1 < self.frames@.len()
                            && self.frames@[depth + 1].0@ == adjacency[self.frames@[depth].0@]@[edge]@)
                            || (depth + 1 == self.frames@.len() && match top_edge {
                                TopEdge::Pending => true,
                                TopEdge::Settled => false,
                            })))
        }
    }

    /// A stacked node discovered after an open frame and before the frame
    /// above it has a low link no lower than that frame's.
    #[logic(open(crate), inline)]
    pub(crate) fn low_links_nested(self) -> bool {
        pearlite! {
            forall<depth, node> 0 <= depth && depth < self.frames@.len()
                && 0 <= node && node < self.node_count() && self.on_stack@[node]
                && self.discovery@[self.frames@[depth].0@]@ < self.discovery@[node]@
                && (depth + 1 == self.frames@.len()
                    || self.discovery@[node]@ < self.discovery@[self.frames@[depth + 1].0@]@) ==>
                        self.low_link@[self.frames@[depth].0@]@ <= self.low_link@[node]@
        }
    }

    /// Every open frame reaches every stacked node discovered no earlier.
    #[logic(open(crate), inline)]
    pub(crate) fn frames_reach(self, adjacency: Seq<Vec<usize>>, removed: Seq<bool>) -> bool {
        pearlite! {
            forall<depth, node> 0 <= depth && depth < self.frames@.len()
                && 0 <= node && node < self.node_count() && self.on_stack@[node]
                && self.discovery@[self.frames@[depth].0@]@ <= self.discovery@[node]@ ==>
                    reaches(adjacency, removed, self.frames@[depth].0@, node)
        }
    }

    /// Every stacked node reaches the stacked node its low link names.
    #[logic(open(crate), inline)]
    pub(crate) fn low_links_reached(self, adjacency: Seq<Vec<usize>>, removed: Seq<bool>) -> bool {
        pearlite! {
            forall<node> 0 <= node && node < self.node_count() && self.on_stack@[node] ==>
                exists<target> 0 <= target && target < self.node_count() && self.on_stack@[target]
                    && self.discovery@[target] == self.low_link@[node]
                    && reaches(adjacency, removed, node, target)
        }
    }

    /// A stacked node whose frame has closed has a low link below its
    /// discovery index, or the walk would have closed its component.
    #[logic(open(crate), inline)]
    pub(crate) fn finished_low(self) -> bool {
        pearlite! {
            forall<node> 0 <= node && node < self.node_count()
                && self.on_stack@[node] && !self.framed(node) ==>
                    self.low_link@[node]@ < self.discovery@[node]@
        }
    }

    /// The nodes of each closed component reach each other.
    #[logic(open(crate))]
    pub(crate) fn components_strong(self, adjacency: Seq<Vec<usize>>, removed: Seq<bool>) -> bool {
        pearlite! {
            forall<left, right> 0 <= left && left < self.node_count()
                && 0 <= right && right < self.node_count()
                && self.component_of@[left]@ != none()
                && self.component_of@[left] == self.component_of@[right] ==>
                    reaches(adjacency, removed, left, right)
        }
    }

    /// The walk's invariant between two steps.
    #[logic(open(crate), inline)]
    pub(crate) fn walking(self, adjacency: Seq<Vec<usize>>, removed: Seq<bool>) -> bool {
        pearlite! {
            self.core() && self.node_count() == adjacency.len() && self.respects(removed)
                && self.frames_within(adjacency, 0)
                && self.components_ordered(adjacency, removed)
                && self.finished_settled(adjacency, removed)
                && self.frames_settled(adjacency, removed, TopEdge::Settled)
                && self.low_links_nested()
                && self.finished_low()
                && self.reaching(adjacency, removed)
                && self.components_strong(adjacency, removed)
        }
    }

    /// What the walk keeps about reaching, besides its components.
    #[logic(open(crate))]
    pub(crate) fn reaching(self, adjacency: Seq<Vec<usize>>, removed: Seq<bool>) -> bool {
        pearlite! {
            self.frames_reach(adjacency, removed) && self.low_links_reached(adjacency, removed)
        }
    }
}
