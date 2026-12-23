#[cfg(test)]
mod tests;

use super::{
    super::{
        DependencySpec,
        ResolveDependencyTreeError,
        SkippedOptionalDependencyParent,
        lock_recoverable,
        manifest::extract_peer_dependencies,
        tree_ctx::TreeCtx,
        workspace_ctx::{
            ChildrenOwnerClaim,
            ChildrenRecording,
            RecordedChildrenContext,
            claim_children_owner,
            claim_recorded_subtree_owners,
            insert_tree_node,
            is_current_children_owner,
            make_non_owner_nodes_lazy,
            record_children,
            recorded_children_match,
            recorded_prior_key,
            register_peer_dep_names,
        },
    },
    FrontierNode,
    NodeKind,
    NodeSeed,
    PendingNode,
    SeededNode,
    child_seeds::catalogs_for_peers,
};
use crate::{
    node_id::NodeId,
    parent_pkg_aliases::ParentPkgAliases,
    resolved_tree::{
        DirectDep,
        TreeChildren,
    },
};
use pnpm_resolving_resolver_base::PreferredVersionsOverlay;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::BTreeMap,
    sync::Arc,
};

/// Settle children ownership across every occurrence one level seeded.
///
/// The ownership rank is `(update policy, depth, importer order,
/// parent path)` and a level shares the first three, so the
/// best-placed occurrence of a package is the one whose parent path
/// sorts first. Only that one claims: the losers cannot win against a
/// standing owner either, since they do not even outrank their own
/// level's winner.
pub(super) fn assign_level_owners<'seed>(
    ctx: &TreeCtx,
    seeds: impl Iterator<Item = &'seed mut NodeSeed>,
) -> Result<(), ResolveDependencyTreeError> {
    // Linked nodes resolve their dependencies as their own importer,
    // so they never own children here.
    let mut level: Vec<&mut Box<PendingNode>> = seeds
        .filter_map(|seed| match seed {
            NodeSeed::Pending(pending) => match pending.kind {
                NodeKind::Link => None,
                NodeKind::Leaf | NodeKind::Branch => Some(pending),
            },
            NodeSeed::Done(_) | NodeSeed::Reused(_) => None,
        })
        .collect();
    let winners: Vec<usize> = {
        let mut best: HashMap<&str, usize> = HashMap::default();
        for (index, pending) in level.iter().enumerate() {
            let best_so_far = *best.entry(&pending.identity.id).or_insert(index);
            let standing = &level[best_so_far];
            // Depth joins the comparison even though one level shares
            // it, so this cannot drift from [`ChildrenOwner::wins_over`]
            // if a frontier ever carries more than one depth.
            if (standing.ancestry.depth, &standing.ancestry.parent_ancestors)
                > (pending.ancestry.depth, &pending.ancestry.parent_ancestors)
            {
                best.insert(&pending.identity.id, index);
            }
        }
        let mut winners: Vec<usize> = best.into_values().collect();
        winners.sort_unstable();
        winners
    };
    for index in winners {
        let pending = &mut *level[index];
        let peer_shadowed = std::mem::take(&mut pending.peer_shadowed);
        let claim = claim_children_owner(
            ctx,
            &pending.identity.id,
            pending.ancestry.depth,
            &pending.ancestry.parent_ancestors,
            peer_shadowed,
        );
        install_owner_peer_dependencies(ctx, pending, &claim)?;
        pending.claim = Some(claim);
    }
    Ok(())
}

/// Classify the package's peers using its children owner's scope.
pub(super) fn install_owner_peer_dependencies(
    ctx: &TreeCtx,
    pending: &PendingNode,
    claim: &ChildrenOwnerClaim,
) -> Result<(), ResolveDependencyTreeError> {
    match (pending.kind, claim.owns_children) {
        (NodeKind::Link, _) | (NodeKind::Leaf | NodeKind::Branch, false) => return Ok(()),
        (NodeKind::Leaf | NodeKind::Branch, true) => {}
    }
    let peer_set = extract_peer_dependencies(
        &pending.result,
        &claim.peer_shadowed,
        catalogs_for_peers(ctx, &pending.result),
        ctx.catalogs_dir.as_deref(),
        &ctx.importer.lockfile_dir,
    )?;
    let mut packages = lock_recoverable(&ctx.workspace.tree.packages);
    let Some(existing) = packages.get_mut(&pending.identity.id) else { return Ok(()) };
    if existing.peer_set == peer_set {
        return Ok(());
    }
    existing.peer_set = peer_set.clone();
    drop(packages);
    register_peer_dep_names(ctx, peer_set.taken());
    ctx.workspace.record_package_write(&pending.identity.id);
    Ok(())
}

/// Give every occurrence of a settled level its tree node, and collect
/// the ones that still have to walk children of their own.
///
/// An occurrence walks only when it owns its package's children and
/// nothing has recorded them under its context; every other one reads
/// them from the owner's recording.
pub(super) fn settle_seeds(
    ctx: &TreeCtx,
    seeds: Vec<NodeSeed>,
    children_overlay: Option<&Arc<PreferredVersionsOverlay>>,
    children_pkg_aliases: &Arc<ParentPkgAliases>,
) -> Vec<FrontierNode> {
    seeds
        .into_iter()
        .filter_map(|seed| settle_one_seed(ctx, seed, children_overlay, children_pkg_aliases))
        .collect()
}

fn settle_one_seed(
    ctx: &TreeCtx,
    seed: NodeSeed,
    children_overlay: Option<&Arc<PreferredVersionsOverlay>>,
    children_pkg_aliases: &Arc<ParentPkgAliases>,
) -> Option<FrontierNode> {
    let NodeSeed::Pending(mut pending) = seed else { return None };
    let claim = pending.claim.take();
    // Linked nodes don't walk their manifest's deps; see
    // [`NodeKind::Link`]. They get an empty `Realized` map: a linked
    // node has no children of its own here.
    match pending.kind {
        NodeKind::Link => {
            insert_walked_node(ctx, &pending, TreeChildren::Realized(Arc::new(BTreeMap::new())));
            return None;
        }
        NodeKind::Leaf | NodeKind::Branch => {}
    }
    let Some(claim) = claim.filter(|claim| claim.owns_children) else {
        insert_walked_node(ctx, &pending, TreeChildren::Lazy);
        return None;
    };
    let context = children_context(ctx, &pending, &claim, children_pkg_aliases);
    if !pending.resolves_children_through_catalogs
        && recorded_children_match(ctx, &pending.identity.id, &claim.owner, &context)
    {
        claim_recorded_subtree_owners(
            ctx,
            &pending.identity.id,
            &pending.identity.node_id,
            &claim.owner,
        );
        super::super::locked_resolution::record(
            ctx,
            &pending.identity.node_id,
            pending.lockfile.locked_resolution.clone(),
        );
        return None;
    }
    if pending.lockfile.prior_key.is_none() && !ctx.update_scope().unpins_every_edge() {
        pending.lockfile.prior_key = recorded_prior_key(ctx, &pending.identity.id);
    }
    Some(FrontierNode {
        pending,
        claim,
        children_overlay: children_overlay.cloned(),
        children_pkg_aliases: Arc::clone(children_pkg_aliases),
    })
}

/// Record what each occurrence of a seeded level resolved for its
/// children, and settle that level's own seeds into the next frontier.
pub(super) fn settle_level(
    ctx: &TreeCtx,
    mut seeded: Vec<SeededNode>,
) -> Result<Vec<FrontierNode>, ResolveDependencyTreeError> {
    assign_level_owners(ctx, seeded.iter_mut().flat_map(|node| node.seeds.iter_mut()))?;
    let mut frontier = Vec::new();
    for node in seeded {
        let SeededNode {
            node:
                FrontierNode {
                    pending,
                    claim,
                    children_pkg_aliases,
                    ..
                },
            child_specs,
            seeds,
            grandchild_overlay,
            grandchild_pkg_aliases,
        } = node;
        let (children, _recording) = record_walked_children(
            ctx,
            &pending,
            &claim,
            &children_pkg_aliases,
            &child_specs,
            &seeds,
        );
        insert_walked_node(ctx, &pending, children);
        if is_current_children_owner(ctx, &pending.identity.id, &claim.owner) {
            make_non_owner_nodes_lazy(ctx, &pending.identity.id, &pending.identity.node_id);
        }
        frontier.extend(settle_seeds(
            ctx,
            seeds,
            grandchild_overlay.as_ref(),
            &grandchild_pkg_aliases,
        ));
    }
    super::super::finalized::announce_finalized_packages(ctx);
    Ok(frontier)
}

/// Publish the child edges one occurrence resolved, and report the
/// children to hang on its own tree node.
///
/// `children_by_id` records the resolved child pkg ids (not `NodeIds`)
/// plus the `optional` flag so lazy realisation can thread
/// `current_is_optional` correctly; the occurrence's own node keeps the
/// realized `(alias → NodeId)` map.
pub(super) fn record_walked_children(
    ctx: &TreeCtx,
    pending: &PendingNode,
    claim: &ChildrenOwnerClaim,
    children_pkg_aliases: &Arc<ParentPkgAliases>,
    child_specs: &[DependencySpec],
    seeds: &[NodeSeed],
) -> (TreeChildren, ChildrenRecording) {
    if !is_current_children_owner(ctx, &pending.identity.id, &claim.owner) {
        return (TreeChildren::Lazy, ChildrenRecording::Declined);
    }
    let optional_by_alias: HashMap<&str, bool> = child_specs
        .iter()
        .map(|spec| (spec.alias.as_str(), spec.optional))
        .collect();
    let mut realized: BTreeMap<String, NodeId> = BTreeMap::new();
    let mut by_id: Vec<crate::resolved_tree::ChildEdge> = Vec::new();
    for dep in seeds.iter().filter_map(seeded_dep) {
        let optional = optional_by_alias
            .get(dep.alias.as_str())
            .copied()
            .unwrap_or(false);
        by_id.push(crate::resolved_tree::ChildEdge {
            alias: dep.alias.clone(),
            pkg_id: dep.id,
            optional,
        });
        realized.insert(dep.alias, dep.node_id);
    }
    let recording = record_children(
        ctx,
        &pending.identity.id,
        &claim.owner,
        by_id,
        children_context(ctx, pending, claim, children_pkg_aliases),
    );
    (recording.children(realized), recording)
}

/// The edge one seed contributes to its parent's children. `None` for
/// a seed the walk dropped, a cycle re-entry or a skipped optional.
pub(super) fn seeded_dep(seed: &NodeSeed) -> Option<DirectDep> {
    match seed {
        NodeSeed::Done(dep) => dep.clone(),
        NodeSeed::Reused(reused) => Some(reused.dep.clone()),
        NodeSeed::Pending(pending) => Some(DirectDep {
            alias: pending.identity.alias.clone(),
            node_id: pending.identity.node_id.clone(),
            id: Arc::clone(&pending.identity.id),
        }),
    }
}

/// What a walk resolved its children under, which a later occurrence
/// compares its own against before reading them.
pub(super) fn children_context(
    ctx: &TreeCtx,
    pending: &PendingNode,
    claim: &ChildrenOwnerClaim,
    children_pkg_aliases: &Arc<ParentPkgAliases>,
) -> RecordedChildrenContext {
    RecordedChildrenContext {
        children_scope: Arc::clone(children_pkg_aliases),
        peer_shadowed: Arc::clone(&claim.peer_shadowed),
        prior_key: pending.lockfile.prior_key
            .clone()
            .filter(|_| !ctx.update_scope().unpins_every_edge()),
        reused: false,
        update_active: !matches!(ctx.update_reuse_scope(), super::super::UpdateReuseScope::All),
    }
}

/// Record an occurrence in the shared tree.
///
/// Repeat-visit leaves collapse onto one tree node; keep the
/// shallowest depth seen so downstream consumers that read
/// `tree_node.depth` (the peer pass folds it onto the graph node's
/// `depth`) take the minimum across visits. Per-occurrence counter ids
/// are unique by construction, so that only ever fires for leaves.
/// Linked nodes carry `depth = -1` so the peer-resolution pass
/// short-circuits them.
pub(super) fn insert_walked_node(ctx: &TreeCtx, pending: &PendingNode, children: TreeChildren) {
    let depth = match pending.kind {
        NodeKind::Link => -1,
        NodeKind::Leaf | NodeKind::Branch => pending.ancestry.depth,
    };
    insert_tree_node(ctx, pending.identity.node_id.clone(), &pending.identity.id, children, depth);
    super::super::locked_resolution::record(
        ctx,
        &pending.identity.node_id,
        pending.lockfile.locked_resolution.clone(),
    );
}

/// The install aliases one resolved level contributes to its
/// children's [`ParentPkgAliases`] scope. An edge the walk dropped (a
/// cycle re-entry, a skipped optional) contributes nothing, matching
/// pnpm's fold over the level's resolved addresses.
pub(in super::super) fn level_aliases(seeds: &[NodeSeed]) -> HashSet<String> {
    seeds
        .iter()
        .filter_map(|seed| match seed {
            NodeSeed::Pending(pending) => Some(pending.identity.alias.clone()),
            NodeSeed::Reused(reused) => Some(reused.dep.alias.clone()),
            NodeSeed::Done(Some(dep)) => Some(dep.alias.clone()),
            NodeSeed::Done(None) => None,
        })
        .collect()
}

/// The `(name → versions)` additions one resolved level contributes
/// to its children's preferred-versions overlay. Linked nodes carry no
/// `name_ver` and contribute nothing, they're skipped in the fold.
pub(in super::super) fn level_versions(
    ctx: &TreeCtx,
    seeds: &[NodeSeed],
) -> BTreeMap<String, Vec<String>> {
    let packages = lock_recoverable(&ctx.workspace.tree.packages);
    let mut level: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for seed in seeds {
        let name_ver = match seed {
            NodeSeed::Pending(pending) => pending.result.package.name_ver.as_ref(),
            NodeSeed::Reused(reused) => packages
                .get(&reused.dep.id)
                .and_then(|pkg| pkg.result().package.name_ver.as_ref()),
            NodeSeed::Done(Some(dep)) => packages
                .get(&dep.id)
                .and_then(|pkg| pkg.result().package.name_ver.as_ref()),
            NodeSeed::Done(None) => None,
        };
        let Some(name_ver) = name_ver else { continue };
        let versions = level.entry(name_ver.name.to_string()).or_default();
        let version = name_ver.suffix.to_string();
        if !versions.contains(&version) {
            versions.push(version);
        }
    }
    level
}

/// Map an ancestor-id chain to the `parents` payload of a
/// skipped-optional-dependency notification, resolving each
/// `pkgIdWithPatchHash` through the shared packages map (the
/// counterpart of pnpm's `getPkgsInfoFromIds`).
pub(super) fn pkgs_info_from_ids(
    ctx: &TreeCtx,
    ancestor_ids: &[Arc<str>],
) -> Vec<SkippedOptionalDependencyParent> {
    let packages = lock_recoverable(&ctx.workspace.tree.packages);
    ancestor_ids
        .iter()
        .map(|id| {
            let name_ver = packages
                .get(id)
                .and_then(|pkg| pkg.result().package.name_ver.as_ref());
            SkippedOptionalDependencyParent {
                id: id.to_string(),
                name: name_ver.map(|name_ver| name_ver.name.to_string()).unwrap_or_default(),
                version: name_ver.map(|name_ver| name_ver.suffix.to_string()).unwrap_or_default(),
            }
        })
        .collect()
}
