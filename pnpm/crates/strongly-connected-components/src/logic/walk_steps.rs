//! What each step of the walk changes: how a [`TarjanWalk`] after a step
//! relates to the one before it.

use super::{
    lists_popped,
    lowered,
    none,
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

#[cfg(creusot)]
impl TarjanWalk {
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

    /// [`Self::pop_component`] part way: `members` moved off `before`'s stack
    /// into `component`, and `root` still stacked.
    #[logic(open(crate), inline)]
    pub(crate) fn popping(
        self,
        before: Self,
        root: Int,
        component: Int,
        members: Seq<usize>,
    ) -> bool {
        pearlite! {
            self.popped_members(before, members)
            && self.stack_cut(before, root)
            && self.components_assigned(before, component)
            && self.untouched_by_popping(before)
        }
    }

    /// `members` are the distinct nodes [`Self::pop_component`] has moved off
    /// `before`'s stack so far.
    #[logic(open(crate), inline)]
    pub(crate) fn popped_members(self, before: Self, members: Seq<usize>) -> bool {
        pearlite! {
            members.len() + self.stack@.len() == before.stack@.len()
            && (forall<position> 0 <= position && position < members.len() ==>
                members[position]@ < before.node_count()
                && before.on_stack@[members[position]@]
                && !self.on_stack@[members[position]@])
            && lists_popped(before.on_stack@, self.on_stack@, members)
            && (forall<first, second> 0 <= first && first < second && second < members.len() ==>
                members[first] != members[second])
        }
    }

    /// The stack is a prefix of `before`'s that still holds `root`, and a
    /// node is on it exactly when it was on `before`'s and was discovered
    /// before the first node cut off.
    #[logic(open(crate), inline)]
    pub(crate) fn stack_cut(self, before: Self, root: Int) -> bool {
        pearlite! {
            self.stack@ == before.stack@.subsequence(0, self.stack@.len())
            && stacked(self.stack@, root)
            && (forall<node> 0 <= node && node < before.node_count() && self.on_stack@[node] ==>
                stacked(self.stack@, node))
            && self.on_stack@.len() == before.on_stack@.len()
            && (forall<node> 0 <= node && node < before.node_count() ==>
                self.on_stack@[node] == (before.on_stack@[node]
                    && (self.stack@.len() == before.stack@.len()
                        || self.discovery@[node] < self.discovery@[before.stack@[self.stack@.len()]@])))
        }
    }

    /// Every node moved off the stack is in `component`, and every other
    /// node keeps the component it had in `before`.
    #[logic(open(crate), inline)]
    pub(crate) fn components_assigned(self, before: Self, component: Int) -> bool {
        pearlite! {
            self.component_of@.len() == before.component_of@.len()
            && (forall<node> 0 <= node && node < before.node_count() ==>
                self.component_of@[node]@ == if before.on_stack@[node] && !self.on_stack@[node] {
                    component
                } else {
                    before.component_of@[node]@
                })
        }
    }

    /// Popping touches only the stack, its flags and the components of the
    /// nodes it pops.
    #[logic(open(crate), inline)]
    pub(crate) fn untouched_by_popping(self, before: Self) -> bool {
        pearlite! {
            self.discovery@ == before.discovery@
            && self.low_link@ == before.low_link@
            && self.frames@ == before.frames@
            && self.next_discovery == before.next_discovery
            && self.components@ == before.components@
        }
    }
}
