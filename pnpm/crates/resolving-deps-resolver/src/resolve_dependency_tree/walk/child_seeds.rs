use super::{
    super::{
        DependencySpec,
        ResolveDependencyTreeError,
        catalogs::catalog_anchor,
        lock_recoverable,
        manifest::extract_children,
        read_recoverable,
        reuse::{
            ReuseSource,
            higher_direct_dep_version,
            real_package_name_of,
        },
        tree_ctx::{
            TreeCtx,
            declaring_manifest_dir,
        },
        write_recoverable,
    },
    ChildEdge,
    FrontierNode,
    NodeSeed,
    ParentOrigin,
    PendingNode,
    SeededNode,
    finish_reused_seeds,
    level_aliases,
    level_versions,
    locked_versions::keeps_locked_version,
    resolve_node_seed,
    warm_children_resolutions,
};
use crate::lockfile_reuse::prior_child_key;
use async_recursion::async_recursion;
use futures_util::future;
use pipe_trait::Pipe;
use pnpm_catalogs_types::Catalogs;
use pnpm_lockfile::{
    PkgNameVerPeer,
    SnapshotEntry,
};
use pnpm_resolving_resolver_base::{
    PreferredVersionsOverlay,
    Resolver,
    WantedDependency,
};
use rustc_hash::FxHashSet as HashSet;
use std::{
    borrow::Cow,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// Seed every child edge of one occurrence (its manifest's
/// dependencies less the names its own `peerDependencies` shadow, with
/// a workspace project's catalog specifiers resolved) and derive the
/// scope its grandchildren will resolve in.
///
/// The whole level seeds before any of it settles, so this resolves
/// packages and takes no ownership: [`fn@super::level_walk::assign_level_owners`] does
/// that once every occurrence of the level is in.
#[async_recursion]
pub(super) async fn seed_node_children<Chain>(
    ctx: &TreeCtx,
    resolver: &Chain,
    node: FrontierNode,
) -> Result<SeededNode, ResolveDependencyTreeError>
where
    Chain: Resolver + ?Sized,
{
    let child_specs = child_specs_of(ctx, &node.pending, &node.claim.peer_shadowed)?;
    let scope = ChildSeedScope::of(ctx, &node.pending);
    let mut seeds = child_specs
        .iter()
        .map(|spec| seed_child(ctx, resolver, &node, &scope, spec))
        .pipe(future::try_join_all)
        .await?;
    let grandchild_overlay =
        PreferredVersionsOverlay::layer(node.children_overlay.clone(), level_versions(ctx, &seeds));
    let grandchild_pkg_aliases = node.children_pkg_aliases.extend(level_aliases(&seeds));
    finish_reused_seeds(ctx, resolver, &mut seeds, &grandchild_pkg_aliases).await?;
    Ok(SeededNode { node, child_specs, seeds, grandchild_overlay, grandchild_pkg_aliases })
}

/// The occurrence's child specs: its manifest's dependencies less the
/// names its own `peerDependencies` shadow, with a workspace project's
/// catalog specifiers resolved.
///
/// The manifest's specs are cached per package id. The cache value is
/// held by `Arc` so revisits clone the refcount instead of the inner
/// `Vec<DependencySpec>`, and it is cached unfiltered because which of the
/// specs the package's own `peerDependencies` shadow is a property of
/// the owner occurrence, not of the manifest.
pub(super) fn child_specs_of(
    ctx: &TreeCtx,
    pending: &PendingNode,
    peer_shadowed: &HashSet<String>,
) -> Result<Arc<Vec<DependencySpec>>, ResolveDependencyTreeError> {
    let cached =
        read_recoverable(&ctx.workspace.children.specs_by_id).get(&pending.identity.id).cloned();
    let child_specs = if let Some(specs) = cached {
        specs
    } else {
        let specs = Arc::new(extract_children(&pending.result)?);
        write_recoverable(&ctx.workspace.children.specs_by_id)
            .entry(Arc::clone(&pending.identity.id))
            .or_insert_with(|| Arc::clone(&specs));
        specs
    };
    if peer_shadowed.is_empty()
        && catalogs_for_children(ctx, pending.resolves_children_through_catalogs).is_none()
    {
        return Ok(child_specs);
    }
    walk_child_specs(
        ctx,
        &pending.result,
        &child_specs,
        peer_shadowed,
        pending.resolves_children_through_catalogs,
    )
    .map(Arc::new)
}

/// [`walked_child_specs`](super::super::catalogs::walked_child_specs) of
/// `specs`, the children of `result`.
pub(super) fn walk_child_specs(
    ctx: &TreeCtx,
    result: &pnpm_resolving_resolver_base::ResolveResult,
    specs: &[DependencySpec],
    peer_shadowed: &HashSet<String>,
    through_catalogs: bool,
) -> Result<Vec<DependencySpec>, ResolveDependencyTreeError> {
    let catalogs = catalogs_for_children(ctx, through_catalogs);
    let declaring_dir =
        catalogs.and_then(|_| declaring_manifest_dir(&ctx.importer.lockfile_dir, result));
    let catalogs = catalogs.map(|catalogs| {
        (catalogs, catalog_anchor(ctx.catalogs_dir.as_deref(), declaring_dir.as_deref()))
    });
    let walked = super::super::catalogs::walked_child_specs(
        specs,
        |name| peer_shadowed.contains(name),
        catalogs,
    )?;
    // The specs as written were checked when they were read. A catalog can
    // turn one into a tool after that.
    if catalogs.is_some() {
        let children = walked
            .iter()
            .map(|spec| (spec.alias.as_str(), spec.bare_specifier.as_str()));
        super::super::manifest::reject_registry_tools(result, children)?;
    }
    Ok(walked)
}

/// What every child edge of one occurrence resolves against.
pub(super) struct ChildSeedScope<'s> {
    /// The parent's recorded snapshot, kept when it landed on its prior
    /// entry. An *updated* parent (one that landed on a different
    /// version than the lockfile recorded, or a new dep) discards its
    /// `resolvedDependencies` child refs, forcing its subtree to
    /// re-resolve. A parent that freshly resolved but landed back on its
    /// previously recorded version keeps the prior child refs alive
    /// (pnpm's non-`parentPkg.updated` arm), and each child edge
    /// re-enters the reuse gate with its recorded key, so a
    /// still-satisfied subtree is reused rather than re-resolved.
    /// Re-resolving those children would re-pick open ranges (`*`) at
    /// their newest versions and churn the lockfile.
    pub(super) prior_children_snapshot: Option<&'s SnapshotEntry>,
    /// This importer's direct-dep versions, snapshotted once for the
    /// whole child fanout instead of locking per edge.
    pub(super) direct_versions: Option<Arc<super::super::workspace_ctx::DirectDepVersions>>,
    pub(super) declaring_dir: Option<Arc<Path>>,
    pub(super) parent_origin: ParentOrigin<'s>,
}

impl<'s> ChildSeedScope<'s> {
    pub(super) fn of(ctx: &'s TreeCtx, pending: &'s PendingNode) -> Self {
        let landed_prior = pending.lockfile.prior_key
            .as_ref()
            .filter(|key| {
                landed_on_prior_entry(
                    key,
                    &pending.identity.id,
                    &ctx.workspace.cache.registry_context,
                )
            });
        Self::for_result(ctx, &pending.result, landed_prior)
    }

    /// The scope of the children of `result`, a node that landed on the
    /// lockfile entry `landed_prior` when it has one.
    pub(super) fn for_result(
        ctx: &'s TreeCtx,
        result: &'s pnpm_resolving_resolver_base::ResolveResult,
        landed_prior: Option<&PkgNameVerPeer>,
    ) -> Self {
        Self {
            prior_children_snapshot: landed_prior.and_then(|key| {
                ctx.workspace.reuse.lockfile
                    .as_ref()?
                    .snapshots
                    .as_ref()?
                    .get(key)
            }),
            direct_versions: lock_recoverable(&ctx.workspace.versions.direct_dep_versions)
                .get(&ctx.importer.id)
                .map(Arc::clone),
            declaring_dir: declaring_manifest_dir(&ctx.importer.lockfile_dir, result),
            parent_origin: ParentOrigin::of(result),
        }
    }
}

pub(super) async fn seed_child<Chain>(
    ctx: &TreeCtx,
    resolver: &Chain,
    node: &FrontierNode,
    scope: &ChildSeedScope<'_>,
    spec: &DependencySpec,
) -> Result<NodeSeed, ResolveDependencyTreeError>
where
    Chain: Resolver + ?Sized,
{
    let depth = node.pending.ancestry.depth + 1;
    let (wanted, prior) = child_wanted(ctx, scope, spec, depth);
    let seed = resolve_node_seed(
        ctx,
        resolver,
        wanted,
        ChildEdge {
            ancestor_ids: &node.pending.ancestry.next_ancestors,
            depth,
            parent_optional: node.pending.ancestry.current_is_optional,
            reuse: ReuseSource::Transitive { key: prior },
            pick_overlay: node.children_overlay.clone(),
            parent_dir: scope.declaring_dir.as_deref(),
            parent_pkg_aliases: &node.children_pkg_aliases,
            parent_origin: scope.parent_origin,
        },
    )
    .await?;
    warm_children_resolutions(ctx, resolver, &seed).await;
    Ok(seed)
}

/// The edge's wanted dependency and its prior key. Stale-pin refresh:
/// an edge that would keep its pin is forced onto a higher in-range
/// direct-dep version instead, so the pinned version is never resolved or
/// fetched. An edge that re-picks anyway is left to the preferred
/// versions, which already weigh the direct deps.
pub(super) fn child_wanted(
    ctx: &TreeCtx,
    scope: &ChildSeedScope<'_>,
    spec: &DependencySpec,
    depth: i32,
) -> (WantedDependency, Option<PkgNameVerPeer>) {
    let DependencySpec {
        alias,
        bare_specifier,
        optional,
        injected,
    } = spec;
    let mut wanted = WantedDependency {
        alias: Some(alias.clone()),
        bare_specifier: Some(bare_specifier.clone()),
        optional: Some(*optional),
        injected: injected.then_some(true),
        ..WantedDependency::default()
    };
    let mut prior = scope.prior_children_snapshot.and_then(|snapshot| {
        prior_child_key(
            ctx.workspace.reuse.lockfile.as_deref(),
            snapshot,
            alias,
            bare_specifier,
            &ctx.workspace.cache.registry_context,
        )
    });
    if let Some(key) = prior.as_ref()
        && let Some(higher) = super::super::workspace_ctx::DirectDepVersion::of(
            &key.name.to_string(),
            &key.suffix,
            &ctx.workspace.cache.registry_context,
        )
        .zip(pnpm_resolving_resolver_base::parse_strict_semver_range(bare_specifier))
        .and_then(|(pinned, parsed)| {
            higher_direct_dep_version(scope.direct_versions.as_deref(), alias, &pinned, &parsed)
        })
        && keeps_locked_version(ctx, &wanted, key, depth)
    {
        wanted.bare_specifier = Some(higher.to_string());
        prior = None;
    }
    (wanted, prior)
}

/// Whether the `parent → child` edge closes a dependency cycle's
/// *second* lap. The first re-entry of a cycle is kept (so the
/// cycle-closing dependency edge appears in the tree and the lockfile
/// snapshot); only the repeat of the full `parent … child` sequence is
/// dropped.
pub(crate) fn parent_ids_contain_sequence(
    pkg_ids: &[Arc<str>],
    pkg_id1: &str,
    pkg_id2: &str,
) -> bool {
    let Some(pkg1_index) = pkg_ids
        .iter()
        .position(|id| &**id == pkg_id1)
    else {
        return false;
    };
    if pkg1_index == pkg_ids.len() - 1 {
        return false;
    }
    let Some(pkg2_index) = pkg_ids
        .iter()
        .rposition(|id| &**id == pkg_id2)
    else {
        return false;
    };
    pkg1_index < pkg2_index && pkg2_index != pkg_ids.len() - 1
}

/// Whether a freshly resolved node landed back on its previously
/// recorded lockfile entry, the non-`updated` arm, which keeps the
/// prior child refs alive. An entry the registry configuration re-keys
/// still names the same package from the same registry.
pub(super) fn landed_on_prior_entry(
    prior_key: &PkgNameVerPeer,
    resolved_pkg_id: &str,
    registries: &pnpm_lockfile::RegistryContext,
) -> bool {
    let resolved = pnpm_deps_path::remove_suffix(resolved_pkg_id);
    prior_key.without_peer().to_string() == resolved
        || registries
            .rekeyed(prior_key)
            .is_some_and(|current| current.without_peer().to_string() == resolved)
}

/// The package names the npm picker may consult the preferred-versions
/// overlay under for one wanted edge: the alias itself, plus the real
/// package name from [`real_package_name_of`] when it differs (the
/// inner target of an `npm:` alias or the folded `@jsr/...` name of a
/// `jsr:` specifier), mirroring the name derivation in the npm
/// resolver's `parse_bare_specifier`, which keys its overlay merge by
/// the resolved `spec.name` rather than the outer alias.
///
/// Borrowed and slot-shaped rather than a `Vec<String>`: every edge of
/// every walked package asks for these, and the overwhelming majority
/// resolve to one borrowed alias.
pub(super) fn overlay_lookup_names<'edge>(
    alias: Option<&'edge str>,
    bare_specifier: Option<&'edge str>,
) -> [Option<Cow<'edge, str>>; 2] {
    let alias = alias.filter(|alias| !alias.is_empty());
    let real_name = real_package_name_of(alias, bare_specifier)
        .filter(|real_name| alias.is_none_or(|alias| alias != real_name));
    [alias.map(Cow::Borrowed), real_name]
}

/// Whether this package's child specifiers pass through the importer's
/// catalogs: an injected workspace project does, whether it was declared by a
/// `workspace:` specifier or by a path to a workspace project. Any other
/// `file:` directory is not part of the workspace, so a `catalog:` spec in it
/// stays unsupported. That makes them a property of the resolving importer
/// rather than of the package id, the one input
/// [`fn@crate::resolve_dependency_tree::workspace_ctx::recorded_children_match`] cannot compare, since the recorded
/// context does not carry the catalogs the recording importer used.
pub(super) fn resolves_children_through_catalogs(
    ctx: &TreeCtx,
    result: &pnpm_resolving_resolver_base::ResolveResult,
) -> bool {
    let Some(dir) = declaring_manifest_dir(&ctx.importer.lockfile_dir, result) else {
        return false;
    };
    result.resolved_via == "workspace" || workspace_project_dirs(ctx).contains(dir.as_ref())
}

fn workspace_project_dirs(ctx: &TreeCtx) -> &HashSet<PathBuf> {
    ctx.importer.workspace_project_dirs.get_or_init(|| {
        ctx.options.base.project.workspace_packages
            .iter()
            .flat_map(|packages| packages.values())
            .flat_map(|versions| versions.values())
            .flat_map(pnpm_resolving_resolver_base::WorkspacePackage::projects)
            .flat_map(|package| {
                let linked = pnpm_resolving_npm_resolver::resolve_workspace_package_dir(
                    &package.root_dir,
                    &package.manifest,
                );
                [package.root_dir.as_path(), linked.as_path()].map(pnpm_fs::lexical_normalize)
            })
            .collect()
    })
}

pub(super) fn catalogs_for_children(
    ctx: &TreeCtx,
    resolves_children_through_catalogs: bool,
) -> Option<&Catalogs> {
    (resolves_children_through_catalogs && !ctx.catalogs.is_empty()).then_some(&ctx.catalogs)
}

/// Catalogs for the taken peers of a resolved package.
///
/// An ordinary `file:` dependency is not a workspace project, so its child
/// specifiers do not inherit the importer's catalogs (see
/// [`resolves_children_through_catalogs`]). Its taken peers are different:
/// the consuming importer binds them, so a `catalog:` peer range resolves
/// through the same catalogs a workspace package uses.
pub(super) fn catalogs_for_peers<'a>(
    ctx: &'a TreeCtx,
    result: &pnpm_resolving_resolver_base::ResolveResult,
) -> Option<&'a Catalogs> {
    (!ctx.catalogs.is_empty()
        && declaring_manifest_dir(&ctx.importer.lockfile_dir, result).is_some())
    .then_some(&ctx.catalogs)
}
