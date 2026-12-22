//! Reuse of the prior lockfile's resolutions: which edges may reuse at
//! all ([`ReuseSource`]), whether a whole subtree is reproducible from
//! the snapshot graph, and the snapshot-driven walk a reused node's
//! children take ([`fn@seed_reused_node`], [`fn@finish_reused_node`]).
//!
//! What a `pnpm update` reaches, and so excludes from reuse, is
//! [`super::update_scope`].

pub(crate) use direct_versions::{
    direct_dep_specifier_unchanged,
    preseed_changed_direct_versions,
    record_changed_direct_deps,
    resolve_direct_dependency_detached,
};

pub(super) use direct_versions::{
    higher_direct_dep_version,
    node_depends_on_changed_direct_dep,
    record_direct_dep_versions,
};

pub(super) use snapshot_children::PendingReusedNode;
pub(super) use subtree::{
    LockfileReuseCache,
    TargetDistances,
};

mod direct_versions;
mod snapshot_children;
mod subtree;
use snapshot_children::{
    reused_children,
    reused_identity,
};
use subtree::{
    subtree_fully_reusable,
    synthesized_result,
};

use async_recursion::async_recursion;
use pnpm_lockfile::{
    PkgName,
    PkgNameVerPeer,
    ProjectSnapshot,
    ResolvedDependencyMap,
    SnapshotDepRef,
    SnapshotEntry,
};
use pnpm_resolving_resolver_base::{
    Resolver,
    WantedDependency,
    is_valid_semver_range,
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::Arc,
};

use crate::{
    lockfile_reuse::{
        LinkedImporters,
        importer_closure,
        locked_catalog_key,
        locked_key_is_current,
        locked_peer_binding_key,
        prior_child_key,
        reusable_importer_dep,
    },
    node_id::NodeId,
    parent_pkg_aliases::ParentPkgAliases,
    peer_provider::dependencies_named_as_peers,
    resolved_tree::{
        AncestorPkgIds,
        DirectDep,
        PeerSet,
        ResolvedPackage,
        ResolvedPackageInput,
        TreeChildren,
    },
    unwrap_package_name::unwrap_package_name,
};

use super::{
    DependencySpec,
    ResolveDependencyTreeError,
    UpdateReuseScope,
    lock_recoverable,
    manifest::{
        build_pkg_id_with_patch_hash,
        report_created_package,
    },
    tree_ctx::TreeCtx,
    walk::{
        ChildEdge,
        NodeSeed,
        ParentOrigin,
        closes_cycle,
        level_aliases,
        node_alias,
        node_id_for,
        resolve_node_seed,
        walk_from_seeds,
    },
    workspace_ctx::{
        ChildrenOwnerClaim,
        ChildrenRecording,
        DirectDepVersion,
        DirectDepVersions,
        PackageRegistration,
        RecordedChildrenContext,
        claim_children_owner,
        insert_tree_node,
        is_current_children_owner,
        make_non_owner_nodes_lazy,
        record_children,
    },
};

/// How the current [`fn@resolve_node_seed`] call may reuse the prior
/// lockfile's resolution instead of re-resolving from the registry.
///
/// Threaded down the recursion to drive the `resolvedDependencies` /
/// `parentPkg.updated` reuse mechanism: an updated parent discards its
/// child-refs so the subtree re-resolves, while a non-updated parent
/// keeps them alive.
#[derive(Clone)]
pub(super) enum ReuseSource {
    /// A direct dependency of importer `importer_id`. Reuse matches the
    /// manifest specifier against the importer's recorded resolution via
    /// semver-satisfies ([`reusable_importer_dep`]).
    Importer { importer_id: String },
    /// A transitive dependency whose resolved snapshot key the parent's
    /// snapshot already pins. `Some` reuses that key directly (no semver
    /// check, the parent version pins it); `None` means an updated
    /// ancestor discarded its child-refs, forcing this subtree to
    /// re-resolve. The parent may itself be reused (snapshot walk) or
    /// freshly resolved onto its previously recorded version; both
    /// keep the prior child refs alive, mirroring pnpm's
    /// `parentPkg.updated ? undefined : resolvedDependencies`.
    Transitive { key: Option<PkgNameVerPeer> },
    /// A peer hoisted to the importer. It has no prior key, so it never
    /// inherits a removed direct dependency's resolution or the peers its
    /// locked snapshot bound. The resolver receives the snapshot the prior
    /// lockfile's dependents bind it to as `currentPkg`, see
    /// [`Self::current_pkg_key`].
    HoistedPeer,
    /// Reuse disabled for this node (no prior lockfile).
    Off,
}

impl ReuseSource {
    /// The prior lockfile snapshot key recorded for this edge, if any,
    /// the basis of both subtree reuse and the `currentPkg` payload.
    /// The `Importer` arm applies the semver-satisfies gate
    /// ([`reusable_importer_dep`]): a lockfile reference is only reused
    /// when the recorded version still satisfies the wanted spec.
    pub(super) fn prior_key(
        &self,
        ctx: &TreeCtx,
        wanted: &WantedDependency,
    ) -> Option<PkgNameVerPeer> {
        let lockfile = ctx.workspace.reuse.lockfile.as_ref()?;
        let registries = &ctx.workspace.cache.registry_context;
        match self {
            ReuseSource::Importer { importer_id } => {
                let alias = wanted.alias.as_deref()?;
                if ctx.workspace.is_stale_peer_pin(importer_id, alias) {
                    return None;
                }
                let bare_specifier = wanted.bare_specifier.as_deref()?;
                let recorded =
                    reusable_importer_dep(lockfile, importer_id, alias, bare_specifier, registries);
                // Every importer that references a catalog entry shares the
                // version its `catalogs:` snapshot records.
                let catalog_key = ctx.importer.catalog_references
                    .get(alias)
                    .and_then(|catalog| {
                        locked_catalog_key(lockfile, (catalog, alias), bare_specifier, registries)
                    });
                match catalog_key {
                    Some(catalog_key)
                        if recorded
                            .as_ref()
                            .is_none_or(|key| key.without_peer() != catalog_key) =>
                    {
                        Some(catalog_key)
                    }
                    _ => recorded,
                }
            }
            ReuseSource::Transitive { key } => key.clone(),
            ReuseSource::HoistedPeer | ReuseSource::Off => None,
        }
    }

    /// The prior lockfile entry the resolver receives as `currentPkg`:
    /// [`Self::prior_key`], or for a hoisted peer the key
    /// [`locked_peer_binding_key`] reads.
    pub(super) fn current_pkg_key(
        &self,
        ctx: &TreeCtx,
        wanted: &WantedDependency,
        prior_key: Option<&PkgNameVerPeer>,
    ) -> Option<PkgNameVerPeer> {
        if !matches!(self, ReuseSource::HoistedPeer) {
            return prior_key.cloned();
        }
        let lockfile = ctx.workspace.reuse.lockfile.as_ref()?;
        let request =
            (ctx.importer.id.clone(), wanted.alias.clone()?, wanted.bare_specifier.clone()?);
        let cache = &ctx.workspace.cache.lockfile_reuse.peer_binding_keys;
        if let Some(key) = lock_recoverable(cache).get(&request) {
            return key.clone();
        }
        let reached = ctx.prior_importer_closure()?;
        let key = locked_peer_binding_key(
            lockfile,
            &reached,
            (&request.1, &request.2),
            &ctx.workspace.cache.registry_context,
        );
        lock_recoverable(cache).insert(request, key.clone());
        key
    }

    /// Whether this edge may reuse the prior lockfile's subtree.
    pub(super) fn allows_reuse(&self) -> bool {
        matches!(self, ReuseSource::Importer { .. } | ReuseSource::Transitive { .. })
    }
}

/// One reusable node: its prior-lockfile snapshot key plus the
/// `ResolveResult` synthesized from the lockfile metadata.
pub(super) struct ReusedNode {
    key: PkgNameVerPeer,
    pub(super) result: pnpm_resolving_resolver_base::ResolveResult,
}

/// Decide whether the current edge can reuse the prior lockfile's
/// resolution. `prior_key` is the edge's recorded snapshot key (see
/// [`ReuseSource::prior_key`]). Returns the synthesized node when the
/// edge's whole transitive subtree is reusable; `None` (fresh resolve)
/// otherwise.
///
/// Conservative on every axis: no prior lockfile, no recorded key, a
/// `link:` / non-registry shape anywhere in the subtree, or a missing
/// snapshot entry all yield `None`. See [`fn@subtree_fully_reusable`]
/// for the recursive subtree check.
pub(super) fn try_reuse_node(
    ctx: &TreeCtx,
    wanted: &WantedDependency,
    prior_key: Option<&PkgNameVerPeer>,
    depth: i32,
) -> Option<ReusedNode> {
    let (key, shared) = reusable_result(ctx, wanted, prior_key, depth)?;
    let mut result = pnpm_resolving_resolver_base::ResolveResult::clone(&shared);
    result.alias.clone_from(&wanted.alias);
    Some(ReusedNode { key: key.clone(), result })
}

/// Whether [`fn@try_reuse_node`] reuses this edge, without copying the
/// synthesized result.
pub(super) fn reuses_node(
    ctx: &TreeCtx,
    wanted: &WantedDependency,
    prior_key: Option<&PkgNameVerPeer>,
    depth: i32,
) -> bool {
    reusable_result(ctx, wanted, prior_key, depth).is_some()
}

fn reusable_result<'key>(
    ctx: &TreeCtx,
    wanted: &WantedDependency,
    prior_key: Option<&'key PkgNameVerPeer>,
    depth: i32,
) -> Option<(&'key PkgNameVerPeer, Arc<pnpm_resolving_resolver_base::ResolveResult>)> {
    let lockfile = ctx.workspace.reuse.lockfile.as_ref()?;
    let scope = ctx.update_scope();
    if matches!(scope.reuse, UpdateReuseScope::None) && scope.max_depth.reaches(depth) {
        return None;
    }
    let alias = wanted.alias.as_deref()?;
    let key = prior_key?;
    // The pin stands, but a subtree recorded under a key the configuration
    // no longer writes is resolved again, which records the current key.
    if !locked_key_is_current(
        &alias.parse().ok()?,
        key,
        wanted.bare_specifier.as_deref()?,
        &ctx.workspace.cache.registry_context,
    ) {
        return None;
    }
    if !subtree_fully_reusable(ctx, lockfile, key, depth) {
        return None;
    }
    Some((key, synthesized_result(ctx, lockfile, key)?))
}

/// Whether `manifest`, which the prior lockfile records for `key`, may stand
/// in for one the resolver cannot read.
///
/// - The lockfile has to describe the manifests this install resolves
///   against. Without subtree reuse it is a source of version pins only.
/// - `key` has to be the key the configuration writes for the edge now.
/// - The children the snapshot pins have to stay as they are. Below a
///   changed direct dependency or above a `pnpm update` target they are
///   picked again from the ranges of the package's own manifest.
/// - A dependency the manifest also names as a peer has to be one the walk
///   drops in every scope. The snapshot does not tell a bound peer from a
///   dependency of the package's own, so one the walk may keep is ambiguous.
/// - [`hooks_keep_locked_children`] has to hold.
pub(super) fn locked_manifest_stands_in(
    ctx: &TreeCtx,
    wanted: &WantedDependency,
    key: &PkgNameVerPeer,
    manifest: &Arc<serde_json::Value>,
) -> bool {
    let registries = &ctx.workspace.cache.registry_context;
    let reuse = &ctx.workspace.reuse;
    let Some(lockfile) = reuse.lockfile.as_deref().filter(|_| reuse.subtrees) else {
        return false;
    };
    let Some(snapshot) = lockfile.snapshots
        .as_ref()
        .and_then(|snapshots| snapshots.get(key))
    else {
        return false;
    };
    let key_is_current = wanted.alias
        .as_deref()
        .map(str::parse::<PkgName>)
        .and_then(Result::ok)
        .zip(wanted.bare_specifier.as_deref())
        .is_some_and(|(alias, specifier)| {
            locked_key_is_current(&alias, key, specifier, registries)
        });
    let auto_install_peers = ctx.workspace.policy.auto_install_peers;
    key_is_current
        && registries.moved_registry(key).is_none()
        && !node_depends_on_changed_direct_dep(ctx, Some(key))
        && ctx
            .target_distances()
            .to_target(key)
            .is_none()
        && dependencies_named_as_peers(Some(manifest))
            .all(|(_, is_optional_peer)| auto_install_peers && !is_optional_peer)
        && hooks_keep_locked_children(ctx, (lockfile, snapshot), manifest)
}

/// Whether the hooks that rewrite manifests leave every child of the locked
/// `manifest` in place and on the key `snapshot` pins, and its peers as the
/// lockfile records them. They ran on the package's own manifest when the
/// lockfile was written. On the locked one, an override can match a pinned
/// version, or a range it produced, where it did not match the original.
///
/// A `readPackage` hook is not run. It needs the package's own manifest, so
/// no resolver answers with the locked one when it is configured.
fn hooks_keep_locked_children(
    ctx: &TreeCtx,
    (lockfile, snapshot): (&pnpm_lockfile::Lockfile, &SnapshotEntry),
    manifest: &Arc<serde_json::Value>,
) -> bool {
    let hooks = &ctx.workspace.hooks.manifests;
    let hooked = [&hooks.manifest_hook, &hooks.overrides_hook]
        .into_iter()
        .flatten()
        .fold(Arc::clone(manifest), |manifest, hook| hook(manifest));
    let registries = &ctx.workspace.cache.registry_context;
    let stays_pinned = |(alias, specifier): (&String, &serde_json::Value)| {
        specifier
            .as_str()
            .and_then(|specifier| {
                prior_child_key(Some(lockfile), snapshot, alias, specifier, registries)
            })
            .is_some()
    };
    let listed: HashSet<&str> =
        manifest_children(&hooked).map(|(alias, _)| alias.as_str()).collect();
    let same = |field: &str| hooked.get(field) == manifest.get(field);
    manifest_children(&hooked).all(stays_pinned)
        && manifest_children(manifest).all(|(alias, _)| listed.contains(alias.as_str()))
        && same("peerDependencies")
        && same("peerDependenciesMeta")
}

/// The entries of `manifest`'s `dependencies` and `optionalDependencies`.
fn manifest_children(
    manifest: &serde_json::Value,
) -> impl Iterator<Item = (&String, &serde_json::Value)> {
    ["dependencies", "optionalDependencies"]
        .into_iter()
        .filter_map(|field| manifest.get(field)?.as_object())
        .flatten()
}

/// Whether the wanted lockfile already holds a package entry that
/// satisfies the wanted dependency. An optional dependency that fails
/// to resolve is normally skipped, but when a locked resolution exists
/// the failure is environmental (e.g. a registry mirror that hasn't
/// synced the release yet) rather than a genuinely uninstallable
/// package. Silently skipping in that case would erase the locked
/// entries, making the lockfile differ across machines from identical
/// inputs and leaving frozen installs on other hosts with nothing to
/// link (<https://github.com/pnpm/pnpm/issues/12853>).
///
/// Only semver ranges, plain or behind a named-registry prefix
/// (`work:^1.0.0`), are checked; other specifiers (git, catalogs, tags,
/// URLs) keep the skip-on-failure behavior.
///
/// The check is deliberately by package name, registry, and range (see
/// [`crate::lockfile_reuse::locked_child_admits`]) rather than by the
/// current edge's locked snapshot ref: a satisfying entry locked
/// via any edge means the registry served this package in-range
/// before, so failing loudly instead of skipping is the right outcome
/// even when the failing edge itself was never locked. This matches
/// the TypeScript resolver's `wantedLockfileContainsSatisfyingEntry`.
pub(super) fn wanted_lockfile_contains_satisfying_entry(
    ctx: &TreeCtx,
    wanted: &WantedDependency,
) -> bool {
    let Some(packages) = ctx.workspace.reuse.lockfile
        .as_deref()
        .and_then(|lockfile| lockfile.packages.as_ref())
    else {
        return false;
    };
    let Some(alias) = wanted.alias
        .as_deref()
        .filter(|alias| !alias.is_empty())
    else {
        return false;
    };
    let (pkg_name, range) =
        unwrap_package_name(alias, wanted.bare_specifier.as_deref().unwrap_or_default());
    let Ok(pkg_name) = PkgName::parse(pkg_name) else {
        return false;
    };
    crate::lockfile_reuse::any_locked_key_admits(
        &pkg_name,
        packages.keys(),
        range,
        &ctx.workspace.cache.registry_context,
    )
}

/// Resolve the *real* package name an `(alias, bare_specifier)` edge
/// targets, the name update targeting matches against, not the local
/// install alias, which an `npm:` alias or a `jsr:` specifier can
/// differ from. The picker and the lockfile snapshots key on this name.
/// `walk::overlay_lookup_names` builds its candidate set from it.
///
/// `None` when no name can be recovered; the caller reads that as "not
/// a targeted update", since update targets are keyed by package name.
pub fn real_package_name_of<'edge>(
    alias: Option<&'edge str>,
    bare_specifier: Option<&'edge str>,
) -> Option<Cow<'edge, str>> {
    let bare = bare_specifier?;
    if let Some(rest) = bare.strip_prefix("npm:") {
        let alias_keeps_name = alias.is_some_and(|alias| {
            !alias.is_empty() && !rest.is_empty() && is_valid_semver_range(rest)
        });
        if !alias_keeps_name {
            let last_at = rest
                .bytes()
                .enumerate()
                .rev()
                .find_map(|(i, b)| (b == b'@').then_some(i));
            let name = match last_at {
                Some(idx) if idx >= 1 => &rest[..idx],
                _ => rest,
            };
            return (!name.is_empty()).then_some(Cow::Borrowed(name));
        }
    }
    if bare.starts_with("jsr:") {
        let spec =
            pnpm_resolving_jsr_specifier_parser::parse_jsr_specifier(bare, alias).ok().flatten()?;
        return Some(Cow::Owned(spec.npm_pkg_name));
    }
    alias.map(Cow::Borrowed)
}

/// Register a node whose resolution was reused from the prior lockfile,
/// leaving its snapshot children to [`fn@finish_reused_node`] once the
/// current level's [`ParentPkgAliases`] scope has been settled.
pub(super) async fn seed_reused_node(
    ctx: &TreeCtx,
    wanted: WantedDependency,
    edge: &ChildEdge<'_>,
    current_is_optional: bool,
    reused: ReusedNode,
) -> Result<NodeSeed, ResolveDependencyTreeError> {
    // The synthesized result must stay out of `resolved_by_wanted`: its
    // manifest deliberately omits `dependencies` (a reused node's
    // children come from the snapshot graph), so if the fresh-resolve
    // path ever read it back (e.g. an identical edge denied reuse by
    // the changed-direct-dep gate or by `subtree_fully_reusable`'s
    // provisional-`false` cycle guard) `extract_children` /
    // `pkg_is_leaf` would misread the package as dependency-less and
    // record it as a leaf, emptying its lockfile snapshot.
    let result = Arc::new(reused.result);
    let id = build_pkg_id_with_patch_hash(ctx, &wanted, &result).await?;
    if closes_cycle(edge.ancestor_ids, &id) {
        return Ok(NodeSeed::Done(None));
    }
    let alias = node_alias(&wanted, &result, &id);
    let identity = reused_identity(ctx, &id, &reused.key);
    let registration =
        register_reused_package(ctx, id, &result, current_is_optional, identity.is_leaf);
    let id = match registration {
        PackageRegistration::Created(id) => {
            report_created_package(ctx, &result, &id, edge.depth);
            id
        }
        PackageRegistration::Existing(id) => id,
    };
    let non_local_parent = matches!(ParentOrigin::of(&result), ParentOrigin::NonLocal(_));
    let ancestry = snapshot_children::ReusedNodeAncestry::new(
        edge,
        &id,
        current_is_optional,
        non_local_parent,
    );
    Ok(NodeSeed::Reused(Box::new(PendingReusedNode {
        dep: DirectDep { alias, node_id: identity.node_id, id },
        key: reused.key,
        child_refs: identity.child_refs,
        ancestry,
    })))
}

/// Walk the reused node's children from the snapshot graph under the
/// settled `children_pkg_aliases` scope, insert the node, and demote the
/// other occurrences to lazy when this one owns the children.
#[async_recursion]
pub(super) async fn finish_reused_node<Chain>(
    ctx: &TreeCtx,
    resolver: &Chain,
    reused: PendingReusedNode,
    children_pkg_aliases: &Arc<ParentPkgAliases>,
) -> Result<(), ResolveDependencyTreeError>
where
    Chain: Resolver + ?Sized,
{
    let children_owner = claim_children_owner(
        ctx,
        &reused.dep.id,
        reused.ancestry.depth,
        &reused.ancestry.parent_ancestors,
        HashSet::default(),
    );
    let (children, _recording) =
        reused_children(ctx, resolver, &children_owner, &reused, children_pkg_aliases).await?;
    let depth = reused.ancestry.depth;
    let node_id = reused.dep.node_id;
    let id = reused.dep.id;
    insert_tree_node(ctx, node_id.clone(), &id, children, depth);
    super::locked_resolution::record(
        ctx,
        &node_id,
        super::locked_resolution::from_prior(ctx, &reused.key),
    );
    if is_current_children_owner(ctx, &id, &children_owner.owner) {
        make_non_owner_nodes_lazy(ctx, &id, &node_id);
    }
    Ok(())
}

/// Insert a reused package into the workspace's package table, answering
/// with the table's `Arc` of the id as a created or an existing entry.
fn register_reused_package(
    ctx: &TreeCtx,
    id: String,
    result: &Arc<pnpm_resolving_resolver_base::ResolveResult>,
    current_is_optional: bool,
    is_leaf: bool,
) -> PackageRegistration {
    let mut packages = lock_recoverable(&ctx.workspace.tree.packages);
    if let Some(existing) = packages.get_mut(id.as_str()) {
        existing.optional = existing.optional && current_is_optional;
        return PackageRegistration::Existing(Arc::clone(&existing.id));
    }
    ctx.workspace.record_package_write(&id);
    let shared_id: Arc<str> = Arc::from(id);
    packages.insert(
        Arc::<str>::clone(&shared_id),
        ResolvedPackage::new(ResolvedPackageInput {
            id: Arc::<str>::clone(&shared_id),
            result: Arc::clone(result),
            peer_set: PeerSet::default(),
            optional: current_is_optional,
            is_leaf,
        }),
    );
    ctx.workspace.children.split_cache.bump_insertion();
    PackageRegistration::Created(shared_id)
}

#[cfg(test)]
mod tests;

impl TreeCtx {
    /// The snapshot keys this importer reaches in the prior lockfile, see
    /// [`importer_closure`]. Computed once per importer.
    pub(crate) fn prior_importer_closure(
        &self,
    ) -> Option<Arc<std::collections::HashSet<PkgNameVerPeer>>> {
        let lockfile = self.workspace.reuse.lockfile.as_ref()?;
        let reuse_cache = &self.workspace.cache.lockfile_reuse;
        let linked_importers = reuse_cache.linked_importers.get_or_init(|| {
            LinkedImporters::of(lockfile, &self.importer.lockfile_dir)
        });
        let mut closures = lock_recoverable(&reuse_cache.importer_closures);
        let reached = closures
            .entry(self.importer.id.clone())
            .or_insert_with(|| {
                Arc::new(importer_closure(lockfile, linked_importers, self.importer.id.clone()))
            });
        Some(Arc::clone(reached))
    }
}
