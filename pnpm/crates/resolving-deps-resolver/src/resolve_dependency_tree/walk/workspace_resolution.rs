use super::{
    super::{
        ResolveDependencyTreeError,
        lock_recoverable,
        reuse::locked_manifest_stands_in,
        tree_ctx::TreeCtx,
        workspace_ctx::{
            SharedWorkspaceWantedKey,
            WantedKey,
            WorkspaceFinalWantedKey,
        },
    },
    cached_workspace_final,
    completed_resolved_wanted,
    manifest_hooks::{
        apply_manifest_hooks,
        original_manifest_opts,
    },
    render_specifier,
    wanted_key_admission,
};
use crate::resolve_dependency_tree::override_reframe::attribute_to_override;
use pnpm_lockfile::PkgNameVerPeer;
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    PreferredVersionsOverlay,
    ResolveOptions,
    Resolver,
    WantedDependency,
};
use std::{
    path::Path,
    sync::Arc,
};

/// Convert a workspace directory resolution into the representation shared by
/// every importer. A `link:` target is stored relative to the lockfile root;
/// an injected `file:` target already has that representation.
pub(super) fn canonical_workspace_resolution(
    result: &pnpm_resolving_resolver_base::ResolveResult,
    project_dir: &Path,
    lockfile_dir: &Path,
) -> Option<pnpm_resolving_resolver_base::ResolveResult> {
    if result.resolved_via != "workspace" {
        return None;
    }
    let pnpm_lockfile::LockfileResolution::Directory(directory_resolution) = &result.resolution
    else {
        return None;
    };
    if result.id.matches_file_directory(&directory_resolution.directory) {
        return Some(result.clone());
    }
    if result.id.as_str().strip_prefix("link:") != Some(&directory_resolution.directory) {
        return None;
    }

    let target = Path::new(&directory_resolution.directory);
    let absolute_target = if target.is_absolute() {
        pnpm_fs::lexical_normalize(target)
    } else {
        pnpm_fs::lexical_normalize(&project_dir.join(target))
    };
    let canonical_target = pathdiff::diff_paths(&absolute_target, lockfile_dir)
        .unwrap_or(absolute_target)
        .display()
        .to_string()
        .replace('\\', "/");
    let mut canonical = result.clone();
    canonical.id =
        pnpm_resolving_resolver_base::PkgResolutionId::from(format!("link:{canonical_target}"));
    let pnpm_lockfile::LockfileResolution::Directory(canonical_directory) =
        &mut canonical.resolution
    else {
        unreachable!("the cloned workspace resolution remains a directory")
    };
    canonical_directory.directory = canonical_target;
    Some(canonical)
}

/// Render a canonical workspace resolution for one consuming importer before
/// its manifest hooks run.
pub(super) fn render_workspace_resolution(
    canonical: &pnpm_resolving_resolver_base::ResolveResult,
    anchor: &crate::link_target::ImporterAnchor,
    project_dir: &Path,
    lockfile_dir: &Path,
) -> pnpm_resolving_resolver_base::ResolveResult {
    let mut rendered = canonical.clone();
    let pnpm_lockfile::LockfileResolution::Directory(directory_resolution) =
        &mut rendered.resolution
    else {
        unreachable!("the shared workspace cache contains only directory resolutions")
    };
    if canonical.id.as_str().starts_with("file:") {
        return rendered;
    }

    let target = directory_resolution.directory.as_str();
    let consumer_target = anchor
        .target_relative_to_importer(target)
        .unwrap_or_else(|| {
            let target = Path::new(target);
            let absolute_target = if target.is_absolute() {
                pnpm_fs::lexical_normalize(target)
            } else {
                pnpm_fs::lexical_normalize(&lockfile_dir.join(target))
            };
            let project_dir = pnpm_fs::lexical_normalize(project_dir);
            pathdiff::diff_paths(&absolute_target, project_dir)
                .unwrap_or(absolute_target)
                .display()
                .to_string()
                .replace('\\', "/")
        });
    rendered.id =
        pnpm_resolving_resolver_base::PkgResolutionId::from(format!("link:{consumer_target}"));
    directory_resolution.directory = consumer_target;
    rendered
}

/// Remove the consumer directory from a named `workspace:` request while
/// retaining every other input the explicit workspace resolver reads.
pub(super) fn shared_workspace_key(
    ctx: &TreeCtx,
    cache_key: &WantedKey,
    wanted: &WantedDependency,
    opts: &ResolveOptions,
) -> Option<SharedWorkspaceWantedKey> {
    #[cfg(not(debug_assertions))]
    let _ = opts;
    let bare_specifier = wanted.bare_specifier.as_deref()?;
    if !bare_specifier.starts_with("workspace:")
        || pnpm_workspace_spec::is_workspace_path_specifier(bare_specifier)
    {
        return None;
    }
    #[cfg(debug_assertions)]
    {
        let importer_key_covers_edge = ctx.workspace_resolution_options_key.matches_options(opts);
        debug_assert!(
            importer_key_covers_edge,
            "the importer-wide workspace-resolution key must describe every edge's options",
        );
    }
    // The consumer scope is exactly what the shared key's hash and
    // equality drop. Every `workspace:` selector carries one, so its
    // absence means this edge is not the shape assumed here.
    cache_key.fields().6.as_ref()?;
    Some(SharedWorkspaceWantedKey::new(
        cache_key.clone(),
        wanted.prev_specifier.clone(),
        &ctx.workspace_resolution_options_key,
    ))
}

/// Look the wanted edge up in the per-wanted dedup cache or run the resolver
/// chain and the manifest-hook pipeline, caching the `Arc<ResolveResult>`
/// under `cache_key`. Eligible named workspace selectors add two more layers:
/// a canonical resolver result, shared by every importer, and a hook-processed
/// result keyed by the `link:` this importer renders, shared only with the
/// importers that render the same one. A second importer therefore always
/// skips the resolver chain, and skips the hooks as well when its rendered
/// link matches. Concurrent first-callers can both miss and resolve in parallel,
/// the resolver's own per-cache-key fetch locker coalesces the network work,
/// and the second `or_insert` loses the race harmlessly.
pub(super) async fn resolve_wanted_cached<Chain>(
    ctx: &TreeCtx,
    resolver: &Chain,
    wanted: &WantedDependency,
    opts: &ResolveOptions,
    pick_overlay: Option<&Arc<PreferredVersionsOverlay>>,
    cache_key: WantedKey,
) -> Result<Arc<pnpm_resolving_resolver_base::ResolveResult>, ResolveDependencyTreeError>
where
    Chain: Resolver + ?Sized,
{
    if let Some(result) = completed_resolved_wanted(ctx, &cache_key) {
        return Ok(result);
    }
    // Admit one resolver per wanted key; waiters re-check the cache
    // after the holder finishes, so concurrent first callers run the
    // resolver chain and manifest hooks once.
    let _key_guard = wanted_key_admission(ctx, &cache_key).await;
    if let Some(result) = completed_resolved_wanted(ctx, &cache_key) {
        return Ok(result);
    }
    let owned_opts = per_wanted_opts(opts, pick_overlay, &cache_key);
    let opts = owned_opts.as_ref().unwrap_or(opts);
    let shared_workspace_key = shared_workspace_cache_key(ctx, &cache_key, wanted, opts);
    let mut canonical_workspace = cached_workspace_result(ctx, shared_workspace_key.as_ref());
    let mut result = resolve_or_reuse_workspace(
        ctx,
        resolver,
        wanted,
        opts,
        (shared_workspace_key.as_ref(), cache_key.fields().7.as_ref()),
        &mut canonical_workspace,
    )
    .await?;
    let workspace_final_key =
        workspace_result_key(shared_workspace_key, canonical_workspace.as_deref(), &result.id);
    if let Some(cached) = cached_workspace_final(ctx, workspace_final_key.as_ref()) {
        // Both return paths record the project-scoped entry, so the
        // lookup at the top of this function stays authoritative.
        lock_recoverable(&ctx.workspace.cache.resolved_by_wanted)
            .entry(cache_key)
            .or_insert_with(|| Arc::clone(&cached));
        return Ok(cached);
    }
    if result.package.manifest.is_none() {
        result.package.manifest =
            Some(Arc::new(fallback_manifest(wanted, opts.refresh.current_pkg.as_ref())));
    }
    apply_manifest_hooks(ctx, &mut result).await?;
    stamp_fallback_identity(&mut result);

    Ok(cache_resolved_wanted(ctx, cache_key, workspace_final_key, result))
}

/// Render the shared workspace resolution when one is already cached for this
/// edge, otherwise run the resolver chain and record the canonical form the
/// next importer renders from.
pub(super) async fn resolve_or_reuse_workspace<Chain>(
    ctx: &TreeCtx,
    resolver: &Chain,
    wanted: &WantedDependency,
    opts: &ResolveOptions,
    (shared_workspace_key, prior_key): (Option<&SharedWorkspaceWantedKey>, Option<&PkgNameVerPeer>),
    canonical_workspace: &mut Option<Arc<pnpm_resolving_resolver_base::ResolveResult>>,
) -> Result<pnpm_resolving_resolver_base::ResolveResult, ResolveDependencyTreeError>
where
    Chain: Resolver + ?Sized,
{
    if let Some(canonical) = canonical_workspace.as_deref() {
        // A `workspace:` edge never runs under the per-edge project-dir
        // override (that fires for `file:` specifiers only), so the
        // importer-wide anchor is exactly this edge's anchor.
        #[cfg(debug_assertions)]
        {
            let anchor_inputs_describe_this_edge = opts.project.project_dir
                == ctx.options.base.project.project_dir
                && opts.project.lockfile_dir == ctx.options.base.project.lockfile_dir;
            debug_assert!(
                anchor_inputs_describe_this_edge,
                "the importer-wide link anchor must describe every workspace edge",
            );
        }
        return Ok(render_workspace_resolution(
            canonical,
            &ctx.importer.base_link_anchor,
            &opts.project.project_dir,
            &opts.project.lockfile_dir,
        ));
    }
    let opts = original_manifest_opts(ctx, opts).await?;
    let mut outcome = run_resolver_chain(ctx, resolver, wanted, &opts).await;
    if let Some(opts) = stand_in_opts(ctx, wanted, (&opts, prior_key), &outcome) {
        outcome = run_resolver_chain(ctx, resolver, wanted, &opts).await;
    }
    let result = outcome?;
    if let Some(shared_workspace_key) = shared_workspace_key
        && let Some(canonical) = canonical_workspace_resolution(
            &result,
            &opts.project.project_dir,
            &opts.project.lockfile_dir,
        )
    {
        let canonical = Arc::new(canonical);
        *canonical_workspace = Some(Arc::clone(
            lock_recoverable(&ctx.workspace.cache.resolved_workspace_by_wanted)
                .entry(shared_workspace_key.clone())
                .or_insert(canonical),
        ));
    }
    Ok(result)
}

/// The options to ask the resolver chain again with, when `outcome` found no
/// offline metadata for the package locked at `prior_key` and
/// [`fn@locked_manifest_stands_in`] holds.
///
/// The chain is asked again only once its own fallbacks have failed, so a
/// workspace package that satisfies the edge still answers before the
/// locked manifest does.
fn stand_in_opts(
    ctx: &TreeCtx,
    wanted: &WantedDependency,
    (opts, prior_key): (&ResolveOptions, Option<&PkgNameVerPeer>),
    outcome: &Result<pnpm_resolving_resolver_base::ResolveResult, ResolveDependencyTreeError>,
) -> Option<ResolveOptions> {
    let lacks_offline_metadata =
        outcome.as_ref().is_err_and(ResolveDependencyTreeError::lacks_offline_metadata);
    if !lacks_offline_metadata || opts.requires_original_manifest {
        return None;
    }
    let locked_manifest = opts.refresh.current_pkg.as_ref()?.manifest.as_ref()?;
    locked_manifest_stands_in(ctx, wanted, prior_key?, locked_manifest)
        .then(|| ResolveOptions { locked_manifest_stands_in: true, ..opts.clone() })
}

/// Resolve `wanted` through the resolver chain. A missing version is
/// attributed to the override that forced it.
async fn run_resolver_chain<Chain>(
    ctx: &TreeCtx,
    resolver: &Chain,
    wanted: &WantedDependency,
    opts: &ResolveOptions,
) -> Result<pnpm_resolving_resolver_base::ResolveResult, ResolveDependencyTreeError>
where
    Chain: Resolver + ?Sized,
{
    let overrides = ctx.workspace.policy.parsed_overrides.as_deref();
    let result = resolver
        .resolve(wanted, opts)
        .await
        .map_err(|err| {
            attribute_to_override(
                ResolveDependencyTreeError::from_resolve_error(err),
                wanted,
                overrides,
            )
        })?;
    result.ok_or_else(|| ResolveDependencyTreeError::SpecNotSupported {
        specifier: render_specifier(wanted),
    })
}

/// Combine two per-package opts adjustments into one clone, or `None` when
/// neither applies. The `update_requested` flag is scoped per
/// wanted-dependency (true only when the package's real name (parsed from
/// `bare_specifier` for npm-aliases, folded from the jsr specifier for jsr
/// deps) is in the update target list) so the picker's held-back-update
/// warning fires only for the packages the user actually asked to update.
pub(super) fn per_wanted_opts(
    opts: &ResolveOptions,
    pick_overlay: Option<&Arc<PreferredVersionsOverlay>>,
    cache_key: &WantedKey,
) -> Option<ResolveOptions> {
    let needs_overlay = !cache_key.fields().8.is_empty();
    let update_target = cache_key.fields().10;
    let needs_update = update_target != opts.refresh.update_requested;
    if !needs_overlay && !needs_update {
        return None;
    }
    let mut owned = opts.clone();
    if needs_overlay {
        owned.version.preferred_versions_overlay = pick_overlay.map(Arc::clone);
    }
    if needs_update {
        owned.refresh.update_requested = update_target;
    }
    Some(owned)
}

/// Stand in for the manifest a resolver didn't supply (pnpm's
/// `getManifestFromResponse`).
///
/// Every consumer downstream of the resolver chain reads the package's
/// identity off its manifest, most of all
/// [`build_pkg_id_with_patch_hash`](crate::resolve_dependency_tree::manifest::build_pkg_id_with_patch_hash), which has no name to prefix the dep
/// path with when there is none, leaving a bare `file:<path>` / URL that
/// keys no `packages:` row. A package with no `package.json` of its own
/// still has to install, so it borrows an identity; `0.0.0` is the
/// version pnpm writes into `packages:` for such a package.
///
/// The fallback identity version `0.0.0` is stamped by
/// [`stamp_fallback_identity`] *after* manifest hooks have run, so ranged
/// `packageExtensions` selectors (e.g. `@<X`, `@*`, `@^X`) do not match
/// an archive that ships no manifest.
fn manifest_from_current_pkg(
    current: &CurrentPkg,
) -> Option<pnpm_resolving_resolver_base::DependencyManifest> {
    if let Some(manifest) = &current.manifest {
        let mut manifest = (**manifest).clone();
        if manifest.get("version").and_then(serde_json::Value::as_str) == Some("0.0.0")
            && let Some(obj) = manifest.as_object_mut()
        {
            obj.remove("version");
        }
        return Some(manifest);
    }
    let name = current.name
        .as_deref()
        .filter(|name| !name.is_empty())?;
    let version = current.version
        .as_deref()
        .filter(|version| !version.is_empty())
        .filter(|version| *version != "0.0.0")?;
    Some(serde_json::json!({ "name": name, "version": version }))
}

pub(super) fn fallback_manifest(
    wanted: &WantedDependency,
    current_pkg: Option<&CurrentPkg>,
) -> pnpm_resolving_resolver_base::DependencyManifest {
    if let Some(manifest) = current_pkg.and_then(manifest_from_current_pkg) {
        return manifest;
    }
    let name = match wanted.alias
        .as_deref()
        .filter(|alias| !alias.is_empty())
    {
        Some(alias) => alias,
        // A specifier's last path segment is the closest thing to a name
        // an unaliased dep carries: `file:./no-manifest-1.0.0.tgz` and
        // `https://host/no-manifest-1.0.0.tgz` both name the archive.
        None => wanted.bare_specifier
            .as_deref()
            .unwrap_or_default()
            .rsplit('/')
            .next()
            .unwrap_or_default(),
    };
    serde_json::json!({ "name": name })
}

/// Default identity version `0.0.0` for packages without a manifest or
/// version, stamped after manifest hooks have run so ranged
/// `packageExtensions` selectors don't misfire against an unknown version.
fn stamp_fallback_identity(result: &mut pnpm_resolving_resolver_base::ResolveResult) {
    if let Some(manifest) = result.package.manifest.as_mut()
        && manifest.get("version").is_none()
    {
        let mut updated = (**manifest).clone();
        if let Some(obj) = updated.as_object_mut() {
            obj.insert("version".to_string(), serde_json::Value::String("0.0.0".to_string()));
        }
        *manifest = Arc::new(updated);
    }
}

/// Share one resolved result across both wanted caches and the graph envelopes.
pub(super) fn cache_resolved_wanted(
    ctx: &TreeCtx,
    cache_key: WantedKey,
    workspace_final_key: Option<WorkspaceFinalWantedKey>,
    result: pnpm_resolving_resolver_base::ResolveResult,
) -> Arc<pnpm_resolving_resolver_base::ResolveResult> {
    let result = Arc::new(result);
    if let Some(key) = workspace_final_key {
        lock_recoverable(&ctx.workspace.cache.resolved_workspace_final_by_wanted)
            .entry(key)
            .or_insert_with(|| Arc::clone(&result));
    }
    lock_recoverable(&ctx.workspace.cache.resolved_by_wanted)
        .entry(cache_key)
        .or_insert_with(|| Arc::clone(&result));
    result
}

pub(super) fn cached_workspace_result(
    ctx: &TreeCtx,
    key: Option<&SharedWorkspaceWantedKey>,
) -> Option<Arc<pnpm_resolving_resolver_base::ResolveResult>> {
    key.and_then(|key| {
        lock_recoverable(&ctx.workspace.cache.resolved_workspace_by_wanted).get(key).map(Arc::clone)
    })
}

fn shared_workspace_cache_key(
    ctx: &TreeCtx,
    cache_key: &WantedKey,
    wanted: &WantedDependency,
    opts: &ResolveOptions,
) -> Option<SharedWorkspaceWantedKey> {
    ctx.workspace.cache.share_workspace_resolutions
        .then(|| shared_workspace_key(ctx, cache_key, wanted, opts))
        .flatten()
}

pub(super) fn workspace_result_key(
    shared_workspace_key: Option<SharedWorkspaceWantedKey>,
    canonical_workspace: Option<&pnpm_resolving_resolver_base::ResolveResult>,
    result_id: &pnpm_resolving_resolver_base::PkgResolutionId,
) -> Option<WorkspaceFinalWantedKey> {
    match (shared_workspace_key, canonical_workspace) {
        (Some(shared_wanted), Some(canonical)) => {
            Some(WorkspaceFinalWantedKey::new(shared_wanted, &canonical.id, result_id))
        }
        _ => None,
    }
}
