//! One pass of moving dependencies to a hoisting root: upstream's
//! `hoistGraph`.

use super::{
    WorkNode,
    graph::{
        decouple,
        is_workspace,
    },
    hoist_info::{
        Hoistable,
        RootContext,
        node_hoist_info,
        sorted_regular_dependencies,
    },
};
use crate::RcByPtr;
use indexmap::IndexSet;
use rustc_hash::{
    FxHashMap,
    FxHashSet,
};
use std::rc::Rc;

/// Upstream's `{ anotherRoundNeeded, isGraphChanged }`, without the first.
/// Upstream sets it only where it also sets `isGraphChanged`, and runs
/// another round on either, so the names each hoist shadows, which feed
/// nothing else, are not tracked.
#[derive(Default, Clone, Copy)]
pub(super) struct PassOutcome {
    pub(super) is_graph_changed: bool,
}

impl PassOutcome {
    pub(super) fn absorb(&mut self, other: PassOutcome) {
        self.is_graph_changed |= other.is_graph_changed;
    }
}

/// Let `border` give up each auto-installed peer that the hoisting root, the
/// directory it sits in, holds the same snapshot of. The rest of what a border holds
/// may not leave it. Upstream has no counterpart: it keeps a peer edge out
/// of the layout, while `autoInstallPeers` makes the peer a regular
/// dependency. Returns whether the border gave up any.
///
/// The name stays in the border's `hoisted_dependencies`, where
/// [`WorkNode::given_up_peers`] finds it.
fn give_up_provided_peers(ctx: &RootContext<'_>, border: &Rc<WorkNode>) -> bool {
    if border.input.auto_installed_peers.is_empty() {
        return false;
    }
    let root = ctx.root;
    let border = decouple(root, border, ctx.arena);
    let mut gave_up = false;
    for name in &border.input.auto_installed_peers {
        let Some(provided) = root.dependency(name) else { continue };
        let Some(own) = border.dependency(name) else { continue };
        if !serves_snapshot_of(&provided, &own) {
            continue;
        }
        border.dependencies.borrow_mut().shift_remove(name);
        absorb(&provided, &own);
        border.hoisted_dependencies
            .borrow_mut()
            .insert(Rc::clone(name), own);
        gave_up = true;
    }
    gave_up
}

fn serves_snapshot_of(provided: &WorkNode, own: &WorkNode) -> bool {
    let own_references = own.references.borrow();
    provided.input.ident == own.input.ident
        && own_references
            .first()
            .is_some_and(|reference| provided.references.borrow().contains(reference))
}

/// The copy of `child` in the directory that holds the hoisting root, when
/// the root gave it up (see [`give_up_provided_peers`]).
fn given_up_to_parent(pass: &Pass<'_>, child: &WorkNode) -> Option<Rc<WorkNode>> {
    let name = &child.input.name;
    let is_given_up = pass.ctx.root
        .given_up_peers()
        .iter()
        .any(|(given_up, _)| given_up == name);
    if !is_given_up {
        return None;
    }
    pass.root_parent
        .as_ref()?
        .dependency(name)
        .filter(|provided| provided.input.ident == child.input.ident)
}

/// Make `existing` serve the snapshot keys of `child`, a copy of the same
/// package it replaces.
fn absorb(existing: &Rc<WorkNode>, child: &Rc<WorkNode>) {
    // A node that replaces itself serves its keys already, and borrowing
    // its set twice would panic.
    if Rc::ptr_eq(existing, child) {
        return;
    }
    let references = child.references.borrow();
    existing.references
        .borrow_mut()
        .extend(references.iter().map(Rc::clone));
}

/// State shared by every `hoistNodeDependencies` call of one pass.
struct Pass<'pass> {
    ctx: &'pass RootContext<'pass>,
    /// The node that holds the hoisting root.
    root_parent: Option<Rc<WorkNode>>,
    /// Parents on the current recursion path, upstream's `seenNodes`.
    on_path: FxHashSet<*const WorkNode>,
    /// The hoisting root, then the nodes from it down to the parent
    /// whose children are being decided.
    node_path: Vec<Rc<WorkNode>>,
    /// The aliased locators from the top of the tree down to that parent.
    aliased_path: Vec<Rc<str>>,
    /// Nodes hoisted to the root in this wave, walked in the next one.
    next_wave: IndexSet<RcByPtr<WorkNode>>,
    /// Whether the hoisting root is the top of the tree. Only the top
    /// takes what a project nested in another project depends on: the
    /// enclosing project's `node_modules` is not on the path of the nested
    /// project's scripts.
    is_top_root: bool,
    outcome: PassOutcome,
}

impl Pass<'_> {
    /// Whether nothing below `node` may move to the hoisting root.
    fn is_closed(&self, node: &WorkNode) -> bool {
        node.is_hoist_border.get() || (!self.is_top_root && is_workspace(node))
    }
}

/// Upstream's `hoistGraph`. `root_path` runs from the top of the tree to
/// the hoisting root, which is its last entry.
pub(super) fn hoist_graph(ctx: &RootContext<'_>, root_path: &[Rc<WorkNode>]) -> PassOutcome {
    let mut pass = Pass {
        ctx,
        root_parent: root_path
            .iter()
            .rev()
            .nth(1)
            .map(Rc::clone),
        on_path: FxHashSet::default(),
        node_path: vec![Rc::clone(ctx.root)],
        aliased_path: root_path
            .iter()
            .map(|node| Rc::clone(&node.input.aliased_locator))
            .collect(),
        next_wave: sorted_regular_dependencies(ctx.root)
            .into_iter()
            .map(RcByPtr)
            .collect(),
        is_top_root: root_path.len() == 1,
        outcome: PassOutcome::default(),
    };
    while !pass.next_wave.is_empty() {
        let wave = std::mem::take(&mut pass.next_wave);
        for dep in wave {
            if dep.input.ident == ctx.root.input.ident {
                continue;
            }
            if pass.is_closed(&dep) {
                pass.outcome.is_graph_changed |= give_up_provided_peers(ctx, &dep.0);
                continue;
            }
            let decoupled = decouple(ctx.root, &dep.0, ctx.arena);
            hoist_node_dependencies(&mut pass, &decoupled);
        }
    }
    pass.outcome
}

/// Upstream's `hoistNodeDependencies`: move what can move from `parent`
/// to the root, then descend into the children that stayed.
fn hoist_node_dependencies(pass: &mut Pass<'_>, parent: &Rc<WorkNode>) {
    if pass.on_path.contains(&Rc::as_ptr(parent)) {
        return;
    }
    pass.node_path.push(Rc::clone(parent));
    pass.aliased_path.push(Rc::clone(&parent.input.aliased_locator));
    let children = sorted_regular_dependencies(parent);
    let unhoistable = decide(pass, parent, &children);
    move_hoistable(pass, parent, &children, &unhoistable);
    for child in staying_children(parent, children, &unhoistable) {
        let stays = unhoistable.contains(&RcByPtr(Rc::clone(&child)));
        if !stays
            || pass.is_closed(&child)
            || pass.aliased_path.contains(&child.input.aliased_locator)
        {
            continue;
        }
        pass.on_path.insert(Rc::as_ptr(parent));
        let decoupled = decouple(parent, &child, pass.ctx.arena);
        hoist_node_dependencies(pass, &decoupled);
        pass.on_path.remove(&Rc::as_ptr(parent));
    }
    pass.aliased_path.pop();
    pass.node_path.pop();
}

/// The children to descend into, in the order upstream gets by sorting
/// what stayed again. Only a child that takes a peer can change that order
/// from the one `children` has, so the sort is repeated only then.
fn staying_children(
    parent: &WorkNode,
    children: Vec<Rc<WorkNode>>,
    unhoistable: &IndexSet<RcByPtr<WorkNode>>,
) -> Vec<Rc<WorkNode>> {
    if unhoistable.is_empty() {
        return Vec::new();
    }
    let has_peers = children
        .iter()
        .any(|child| !child.input.peer_names.is_empty());
    if has_peers { sorted_regular_dependencies(parent) } else { children }
}

/// The hoist decision for each of `children`, the regular children of
/// `parent`. Returns the children that stay, after spreading a refusal to
/// every sibling that waited on the refused node as a peer provider.
fn decide(
    pass: &Pass<'_>,
    parent: &WorkNode,
    children: &[Rc<WorkNode>],
) -> IndexSet<RcByPtr<WorkNode>> {
    let mut refused: Vec<RcByPtr<WorkNode>> = Vec::new();
    let mut dependants: FxHashMap<Rc<str>, Vec<Rc<str>>> = FxHashMap::default();
    for child in children {
        match node_hoist_info(pass.ctx, &pass.node_path, child) {
            Hoistable::Yes => {}
            Hoistable::No => refused.push(RcByPtr(Rc::clone(child))),
            Hoistable::Depends(providers) => await_providers(&mut dependants, child, &providers),
        }
    }
    let mut unhoistable: IndexSet<RcByPtr<WorkNode>> = IndexSet::new();
    for node in refused {
        refuse(parent, &node, &dependants, &mut unhoistable);
    }
    unhoistable
}

/// Record `child` as waiting on each of `providers`, by name.
fn await_providers(
    dependants: &mut FxHashMap<Rc<str>, Vec<Rc<str>>>,
    child: &WorkNode,
    providers: &[Rc<WorkNode>],
) {
    for provider in providers {
        dependants
            .entry(Rc::clone(&provider.input.name))
            .or_default()
            .push(Rc::clone(&child.input.name));
    }
}

/// Upstream's `addUnhoistableNode`: a refused node takes down every
/// sibling that waited for it.
fn refuse(
    parent: &WorkNode,
    node: &RcByPtr<WorkNode>,
    dependants: &FxHashMap<Rc<str>, Vec<Rc<str>>>,
    unhoistable: &mut IndexSet<RcByPtr<WorkNode>>,
) {
    let mut pending = vec![node.clone()];
    while let Some(node) = pending.pop() {
        if !unhoistable.insert(node.clone()) {
            continue;
        }
        for dependant in dependants
            .get(&node.input.name)
            .into_iter()
            .flatten()
        {
            if let Some(waiting) = parent.dependency(dependant) {
                pending.push(RcByPtr(waiting));
            }
        }
    }
}

/// Move each of `children` that may leave `parent` to the root, or merge
/// it into the copy the root already holds.
fn move_hoistable(
    pass: &mut Pass<'_>,
    parent: &Rc<WorkNode>,
    children: &[Rc<WorkNode>],
    unhoistable: &IndexSet<RcByPtr<WorkNode>>,
) {
    for child in children {
        if unhoistable.contains(&RcByPtr(Rc::clone(child))) {
            continue;
        }
        let name = &child.input.name;
        pass.outcome.is_graph_changed = true;
        parent.dependencies.borrow_mut().shift_remove(name);
        parent.hoisted_dependencies
            .borrow_mut()
            .insert(Rc::clone(name), Rc::clone(child));
        place_at_root(pass, child);
    }
}

fn place_at_root(pass: &mut Pass<'_>, child: &Rc<WorkNode>) {
    let root = pass.ctx.root;
    let name = &child.input.name;
    if let Some(existing) = root.dependency(name) {
        absorb(&existing, child);
    } else if let Some(provided) = given_up_to_parent(pass, child) {
        absorb(&provided, child);
    } else if root.input.ident != child.input.ident {
        root.dependencies
            .borrow_mut()
            .insert(Rc::clone(name), Rc::clone(child));
        pass.next_wave.insert(RcByPtr(Rc::clone(child)));
    } else {
        // The root is this package under this name, so it serves the
        // child's snapshot keys itself.
        absorb(root, child);
    }
}
