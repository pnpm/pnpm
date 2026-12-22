use futures_util::future;
use pipe_trait::Pipe;

use super::{
    super::{
        ResolveDependencyTreeError,
        UpdateReuseScope,
        tree_ctx::TreeCtx,
        walk::{
            ChildEdge,
            NodeSeed,
            ParentOrigin,
            level_aliases,
            node_id_for,
            resolve_node_seed,
            walk_from_seeds,
        },
        workspace_ctx::{
            ChildrenOwnerClaim,
            ChildrenRecording,
            RecordedChildrenContext,
            is_current_children_owner,
            record_children,
        },
    },
    ReuseSource,
};
use crate::{
    node_id::NodeId,
    parent_pkg_aliases::ParentPkgAliases,
    resolved_tree::{
        AncestorPkgIds,
        DirectDep,
        TreeChildren,
    },
};
use pnpm_lockfile::{
    PkgName,
    PkgNameVerPeer,
    SnapshotDepRef,
    SnapshotEntry,
};
use pnpm_resolving_resolver_base::{
    Resolver,
    WantedDependency,
};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::Arc,
};

/// A reused node whose package has been registered on the workspace tree
/// and whose snapshot children are waiting on the level's settled
/// [`ParentPkgAliases`] scope.
pub(in super::super) struct PendingReusedNode {
    pub(in super::super) dep: DirectDep,
    pub(super) key: PkgNameVerPeer,
    pub(super) child_refs: Vec<(String, PkgNameVerPeer, bool)>,
    pub(super) ancestry: ReusedNodeAncestry,
}

pub(super) struct ReusedNodeAncestry {
    pub(super) parent_ancestors: AncestorPkgIds,
    pub(super) next_ancestors: AncestorPkgIds,
    pub(super) depth: i32,
    pub(super) current_is_optional: bool,
    pub(super) non_local_parent: bool,
}

impl ReusedNodeAncestry {
    pub(super) fn new(
        edge: &ChildEdge<'_>,
        id: &Arc<str>,
        current_is_optional: bool,
        non_local_parent: bool,
    ) -> Self {
        Self {
            parent_ancestors: Arc::clone(edge.ancestor_ids),
            next_ancestors: Arc::new(
                edge.ancestor_ids
                    .iter()
                    .cloned()
                    .chain(std::iter::once(Arc::clone(id)))
                    .collect(),
            ),
            depth: edge.depth,
            current_is_optional,
            non_local_parent,
        }
    }
}

/// Walk a reused node's children and record them, unless another occurrence
/// owns them; then this node's children stay lazy.
pub(super) async fn reused_children<Chain>(
    ctx: &TreeCtx,
    resolver: &Chain,
    claim: &ChildrenOwnerClaim,
    context: &PendingReusedNode,
    children_pkg_aliases: &Arc<ParentPkgAliases>,
) -> Result<(TreeChildren, ChildrenRecording), ResolveDependencyTreeError>
where
    Chain: Resolver + ?Sized,
{
    if !claim.owns_children {
        return Ok((TreeChildren::Lazy, ChildrenRecording::Declined));
    }
    let recorded_context = RecordedChildrenContext {
        peer_shadowed: Arc::clone(&claim.peer_shadowed),
        prior_key: Some(context.key.clone()),
        reused: true,
        update_active: !matches!(ctx.update_reuse_scope(), UpdateReuseScope::All),
        children_scope: Arc::clone(children_pkg_aliases),
    };
    let child_results =
        resolve_snapshot_children(ctx, resolver, context, children_pkg_aliases).await?;
    if !is_current_children_owner(ctx, &context.dep.id, &claim.owner) {
        return Ok((TreeChildren::Lazy, ChildrenRecording::Declined));
    }
    Ok(record_reused_children(ctx, claim, context, recorded_context, child_results))
}

pub(super) async fn resolve_snapshot_children<Chain>(
    ctx: &TreeCtx,
    resolver: &Chain,
    context: &PendingReusedNode,
    children_pkg_aliases: &Arc<ParentPkgAliases>,
) -> Result<Vec<Option<DirectDep>>, ResolveDependencyTreeError>
where
    Chain: Resolver + ?Sized,
{
    let base_overlay = ctx.options.base.version.preferred_versions_overlay.clone();
    let seeds = seed_snapshot_children(ctx, resolver, context, children_pkg_aliases).await?;
    let grandchildren_pkg_aliases = children_pkg_aliases.extend(level_aliases(&seeds));
    seeds
        .into_iter()
        .map(|seed| {
            let base_overlay = base_overlay.clone();
            let grandchildren_pkg_aliases = Arc::clone(&grandchildren_pkg_aliases);
            async move {
                let direct = walk_from_seeds(
                    ctx,
                    resolver,
                    vec![seed],
                    base_overlay,
                    grandchildren_pkg_aliases,
                )
                .await?;
                Ok(direct.into_iter().next())
            }
        })
        .pipe(future::try_join_all)
        .await
}

async fn seed_snapshot_children<Chain>(
    ctx: &TreeCtx,
    resolver: &Chain,
    context: &PendingReusedNode,
    children_pkg_aliases: &Arc<ParentPkgAliases>,
) -> Result<Vec<NodeSeed>, ResolveDependencyTreeError>
where
    Chain: Resolver + ?Sized,
{
    let base_overlay = &ctx.options.base.version.preferred_versions_overlay;
    context.child_refs
        .iter()
        .map(|(child_alias, child_key, _)| {
            let child_wanted = WantedDependency {
                alias: Some(child_alias.clone()),
                // The snapshot pins the exact version; carry it as
                // the bare specifier so the per-wanted dedup cache
                // key is stable.
                bare_specifier: Some(pinned_specifier(child_alias, child_key)),
                ..WantedDependency::default()
            };
            let next_ancestors = Arc::clone(&context.ancestry.next_ancestors);
            let reused_parent_id = Arc::clone(&context.dep.id);
            let non_local_parent = context.ancestry.non_local_parent;
            let child_key = child_key.clone();
            let pick_overlay = base_overlay.clone();
            async move {
                resolve_node_seed(
                    ctx,
                    resolver,
                    child_wanted,
                    ChildEdge {
                        ancestor_ids: &next_ancestors,
                        depth: context.ancestry.depth + 1,
                        parent_optional: context.ancestry.current_is_optional,
                        reuse: ReuseSource::Transitive { key: Some(child_key) },
                        pick_overlay,
                        parent_dir: None,
                        parent_pkg_aliases: children_pkg_aliases,
                        parent_origin: if non_local_parent {
                            ParentOrigin::NonLocal(&reused_parent_id)
                        } else {
                            ParentOrigin::RootOrLocal
                        },
                    },
                )
                .await
            }
        })
        .pipe(future::try_join_all)
        .await
}

/// The specifier that resolves `alias` to exactly the locked `key`. An
/// aliased child (an `npm:` alias, often written by an override) names its
/// real package, so a child that falls through to a fresh resolve fetches
/// that package rather than a same-numbered version of `alias`.
pub(super) fn pinned_specifier(alias: &str, key: &PkgNameVerPeer) -> String {
    let version = key.suffix.without_peer();
    if key.name.to_string() == alias {
        return version.to_string();
    }
    if let Some((registry_name, version)) = key.suffix.registry_qualified() {
        return format!("{registry_name}:{}@{version}", key.name);
    }
    match key.suffix.version_semver() {
        Some(version) => format!("npm:{}@{version}", key.name),
        None => version.to_string(),
    }
}

pub(super) fn record_reused_children(
    ctx: &TreeCtx,
    claim: &ChildrenOwnerClaim,
    context: &PendingReusedNode,
    recorded_context: RecordedChildrenContext,
    child_results: Vec<Option<DirectDep>>,
) -> (TreeChildren, ChildrenRecording) {
    let mut realized: BTreeMap<String, NodeId> = BTreeMap::new();
    let mut by_id: Vec<crate::resolved_tree::ChildEdge> = Vec::new();
    let optional_by_alias: rustc_hash::FxHashMap<&str, bool> = context
        .child_refs
        .iter()
        .map(|(alias, _, optional)| (alias.as_str(), *optional))
        .collect();
    for dep in child_results.into_iter().flatten() {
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
    let recording = record_children(ctx, &context.dep.id, &claim.owner, by_id, recorded_context);
    (recording.children(realized), recording)
}

pub(super) struct ReusedIdentity {
    pub(super) child_refs: Vec<(String, PkgNameVerPeer, bool)>,
    pub(super) is_leaf: bool,
    pub(super) node_id: NodeId,
}

pub(super) fn reused_identity(ctx: &TreeCtx, id: &str, key: &PkgNameVerPeer) -> ReusedIdentity {
    let snapshot = ctx.workspace.reuse.lockfile
        .as_ref()
        .and_then(|lf| lf.snapshots.as_ref()?.get(key));
    let child_refs = snapshot_child_refs(snapshot);
    let is_leaf = child_refs.is_empty();
    let node_id = node_id_for(is_leaf, id);
    ReusedIdentity { child_refs, is_leaf, node_id }
}

/// The non-link children of a snapshot admitted for peer-free reuse, sorted by alias.
pub(super) fn snapshot_child_refs(
    snapshot: Option<&SnapshotEntry>,
) -> Vec<(String, PkgNameVerPeer, bool)> {
    let Some(snapshot) = snapshot else { return Vec::new() };
    let mut out: Vec<(String, PkgNameVerPeer, bool)> = Vec::new();
    for (dep_map, optional) in
        [(snapshot.dependencies.as_ref(), false), (snapshot.optional_dependencies.as_ref(), true)]
    {
        if let Some(dep_map) = dep_map {
            push_snapshot_child_refs(dep_map, optional, &mut out);
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub(super) fn push_snapshot_child_refs(
    dep_map: &std::collections::HashMap<PkgName, SnapshotDepRef>,
    optional: bool,
    out: &mut Vec<(String, PkgNameVerPeer, bool)>,
) {
    for (alias, dep_ref) in dep_map {
        let alias_str = match &alias.scope {
            Some(scope) => Cow::Owned(format!("@{scope}/{}", alias.bare)),
            None => Cow::Borrowed(alias.bare.as_str()),
        };
        if let Some(key) = dep_ref.resolve(alias) {
            out.push((alias_str.into_owned(), key, optional));
        }
    }
}
