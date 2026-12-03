//! The logic the contracts in the crate root are stated in: the type
//! invariant and the walk's invariant.

use crate::{
    StronglyConnectedComponents,
    TarjanWalk,
};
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

/// The walk's invariant. Each predicate reads the node count off
/// `discovery`, so only the frame bounds need the graph itself.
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
    /// `finish_node` breaks while it closes a component.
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
    /// possibly `top_slack` past it, which is how `run` hands a finished
    /// frame to `finish_node`.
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
    /// the last one may lead to the frame above, or, on the top frame, be
    /// `pending`.
    #[logic(open(crate), inline)]
    pub(crate) fn frames_settled(
        self,
        adjacency: Seq<Vec<usize>>,
        removed: Seq<bool>,
        pending: bool,
    ) -> bool {
        pearlite! {
            forall<depth, edge> 0 <= depth && depth < self.frames@.len()
                && 0 <= edge && edge < self.frames@[depth].1@
                && edge < adjacency[self.frames@[depth].0@]@.len() ==>
                    self.settled(removed, self.frames@[depth].0@, adjacency[self.frames@[depth].0@]@[edge]@)
                    || (edge == self.frames@[depth].1@ - 1
                        && ((depth + 1 < self.frames@.len()
                            && self.frames@[depth + 1].0@ == adjacency[self.frames@[depth].0@]@[edge]@)
                            || (depth + 1 == self.frames@.len() && pending)))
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
                && self.frames_settled(adjacency, removed, false)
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

    /// `later` is `self` after following `node`'s edge to `to`.
    #[logic(open(crate), inline)]
    pub(crate) fn follows(self, later: Self, removed: Seq<bool>, node: Int, to: usize) -> bool {
        pearlite! {
            later.component_of@ == self.component_of@
                && later.components@ == self.components@
                && (forall<other> 0 <= other && other < self.node_count()
                    && later.on_stack@[other] && !later.framed(other) ==>
                        self.on_stack@[other] && !self.framed(other))
                && (removed[to@] || self.discovery@[to@]@ != none() ==>
                    later.frames@ == self.frames@
                    && later.discovery@ == self.discovery@
                    && later.on_stack@ == self.on_stack@
                    && later.stack@ == self.stack@
                    && if !removed[to@] && self.on_stack@[to@] {
                        lowered(self.low_link@, later.low_link@, node, self.discovery@[to@]@)
                    } else {
                        later.low_link@ == self.low_link@
                    })
                && (!removed[to@] && self.discovery@[to@]@ == none() ==>
                    later.frames@ == self.frames@.snoc((to, 0usize))
                    && later.discovery@ == self.discovery@.set(to@, self.next_discovery)
                    && later.low_link@ == self.low_link@.set(to@, self.next_discovery)
                    && later.on_stack@ == self.on_stack@.set(to@, true)
                    && later.stack@ == self.stack@.snoc(to))
        }
    }

    /// `later` is `self` after closing the top frame, which is `node`'s.
    #[logic(open(crate), inline)]
    pub(crate) fn finishes(self, later: Self, node: Int) -> bool {
        pearlite! {
            later.discovery@ == self.discovery@
                && later.frames@ == self.frames@.subsequence(0, self.frames@.len() - 1)
                && (forall<depth> 0 <= depth && depth < later.frames@.len() ==>
                    later.frames@[depth] == self.frames@[depth])
                && (self.frames@.len() > 1 ==> lowered(
                    self.low_link@,
                    later.low_link@,
                    self.frames@[self.frames@.len() - 2].0@,
                    self.low_link@[node]@,
                ))
                && (self.frames@.len() == 1 ==> later.low_link@ == self.low_link@)
                && (forall<other> 0 <= other && other < self.node_count() ==>
                    (later.on_stack@[other] ==> self.on_stack@[other])
                    && (!later.framed(other) && other != node ==> !self.framed(other)))
                && (self.low_link@[node] == self.discovery@[node] ==> self.closes(later, node))
                && (self.low_link@[node] != self.discovery@[node] ==>
                    later.on_stack@ == self.on_stack@
                    && later.component_of@ == self.component_of@
                    && later.components@ == self.components@
                    && later.stack@ == self.stack@)
        }
    }

    /// `later` is `self` with every stacked node discovered no earlier than
    /// `root` moved into one new component.
    #[logic(open(crate), inline)]
    pub(crate) fn closes(self, later: Self, root: Int) -> bool {
        pearlite! {
            later.components@.len() == self.components@.len() + 1
                && later.on_stack@.len() == self.on_stack@.len()
                && later.component_of@.len() == self.component_of@.len()
                && later.stack@ == self.stack@.subsequence(0, later.stack@.len())
                && forall<node> 0 <= node && node < self.node_count() ==>
                    later.on_stack@[node]
                        == (self.on_stack@[node] && self.discovery@[node]@ < self.discovery@[root]@)
                    && later.component_of@[node]@
                        == if self.on_stack@[node] && self.discovery@[root]@ <= self.discovery@[node]@ {
                            self.components@.len()
                        } else {
                            self.component_of@[node]@
                        }
        }
    }

    /// `pop_component` part way: `members` moved off `before`'s stack into
    /// `component`, and `root` still stacked.
    #[logic(open(crate), inline)]
    pub(crate) fn popping(
        self,
        before: Self,
        root: Int,
        component: Int,
        members: Seq<usize>,
    ) -> bool {
        pearlite! {
            self.stack@ == before.stack@.subsequence(0, self.stack@.len())
            && members.len() + self.stack@.len() == before.stack@.len()
            && (forall<position> 0 <= position && position < members.len() ==>
                members[position]@ < before.node_count()
                && before.on_stack@[members[position]@]
                && !self.on_stack@[members[position]@])
            && lists_popped(before.on_stack@, self.on_stack@, members)
            && (forall<first, second> 0 <= first && first < second && second < members.len() ==>
                members[first] != members[second])
            && stacked(self.stack@, root)
            && (forall<node> 0 <= node && node < before.node_count() && self.on_stack@[node] ==>
                stacked(self.stack@, node))
            && self.on_stack@.len() == before.on_stack@.len()
            && self.component_of@.len() == before.component_of@.len()
            && (forall<node> 0 <= node && node < before.node_count() ==>
                self.on_stack@[node] == (before.on_stack@[node]
                    && (self.stack@.len() == before.stack@.len()
                        || self.discovery@[node] < self.discovery@[before.stack@[self.stack@.len()]@])))
            && (forall<node> 0 <= node && node < before.node_count() ==>
                self.component_of@[node]@ == if before.on_stack@[node] && !self.on_stack@[node] {
                    component
                } else {
                    before.component_of@[node]@
                })
            && self.discovery@ == before.discovery@
            && self.low_link@ == before.low_link@
            && self.frames@ == before.frames@
            && self.next_discovery == before.next_discovery
            && self.components@ == before.components@
        }
    }
}
