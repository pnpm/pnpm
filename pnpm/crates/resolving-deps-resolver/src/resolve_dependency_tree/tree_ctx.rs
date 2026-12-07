//! The per-importer half of the walk: [`TreeCtx`], its builders, and
//! the per-edge [`ResolveOptions`] derivations, the depth-specific
//! pick, the project-relative cache scope, and the `file:` and
//! `workspace:` path specifiers resolved against their declaring
//! manifest's directory.

pub(super) use child_spec::opts_for_child_spec;
mod child_spec;

use jiff::Timestamp;
use pnpm_catalogs_types::{
    Catalogs,
    parse_catalog_protocol,
};
use pnpm_hooks::PnpmfileHooks;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_patching::PatchGroupRecord;
use pnpm_resolving_resolver_base::{
    LinkWorkspacePackages,
    ResolveOptions,
    VersionSelectorEntry,
    VersionSelectorType,
    WantedDependency,
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        OnceLock,
    },
};

use crate::{
    peer_provider::ProviderTiers,
    resolved_tree::{
        DirectDep,
        ResolvedTree,
    },
};

use super::{
    ManifestHook,
    UpdateReuseScope,
    reuse::TargetDistances,
    update_scope::UpdateScope,
    workspace_ctx::WorkspaceTreeCtx,
};

/// Whether a wanted dep's resolution is computed relative to the
/// consuming importer's directory rather than being
/// importer-independent. True for the `link:` / `file:` / `workspace:`
/// protocols and for a bare local path, whose resolved path
/// `resolve_from_local_package` derives from `project_dir`. Such
/// resolutions must not be shared across importers in [`WantedKey`].
///
/// [`WantedKey`]: super::workspace_ctx::WantedKey
pub(super) fn project_relative_cache_scope(
    wanted: &WantedDependency,
    opts: &ResolveOptions,
) -> Option<super::workspace_ctx::PathKey> {
    (wanted.bare_specifier
        .as_deref()
        .is_some_and(|spec| {
            spec.starts_with("link:")
                || spec.starts_with("file:")
                || spec.starts_with("workspace:")
                || pnpm_local_spec::bare_path_is_unambiguous(spec)
        })
        || (opts.project.link_workspace_packages.enabled_at_depth(0)
            && opts.project.workspace_packages.is_some()))
    .then(|| opts.project.project_dir.clone().into())
}

/// The directory the `file:` dependencies declared by a resolved
/// package resolve against, pnpm's `parentPkg.rootDir`. A package
/// copied from a local directory declares them relative to its own
/// directory; every other resolution has no directory of its own, so
/// its `file:` children stay on the consuming importer's.
///
/// Only `file:`-shaped directory resolutions qualify. They record
/// their directory relative to the lockfile root (absolute under
/// `preserveAbsolutePaths`), whereas a `link:`-shaped one records it
/// relative to the consuming importer (workspace links) or absolute
/// (the local resolver). Nothing asks for a linked node's directory:
/// a linked project resolves its own dependencies as a separate
/// importer, so the walk never descends into one.
pub(crate) fn declaring_manifest_dir(
    lockfile_dir: &Path,
    result: &pnpm_resolving_resolver_base::ResolveResult,
) -> Option<Arc<Path>> {
    let pnpm_lockfile::LockfileResolution::Directory(resolution) = &result.resolution else {
        return None;
    };
    if !result.id.as_str().starts_with("file:") {
        return None;
    }
    Some(Arc::from(directory_package_dir(lockfile_dir, &resolution.directory)))
}

/// The directory a `file:`-shaped directory resolution records, as an
/// absolute path: `directory` is relative to `lockfile_dir`, or absolute
/// under `preserveAbsolutePaths`.
#[must_use]
pub fn directory_package_dir(lockfile_dir: &Path, directory: &str) -> PathBuf {
    pnpm_fs::lexical_normalize(&lockfile_dir.join(directory))
}

/// Whether `spec` is a `file:` or `workspace:` path, which resolves
/// from the directory of the manifest that declares it
/// ([`declaring_manifest_dir`]) instead of the consuming importer's.
pub(crate) fn resolves_from_declaring_manifest(spec: &str) -> bool {
    spec.starts_with("file:") || pnpm_workspace_spec::is_workspace_path_specifier(spec)
}

/// Mutable workspace for an in-flight tree walk. The orchestrator
/// (`resolve_importer`) holds one of these across hoist iterations and
/// extends it via [`extend_tree`] so newly-hoisted peer dependencies
/// reuse the existing per-id dedup map instead of restarting the walk.
///
/// The shared per-`pkgIdWithPatchHash` dedup maps live on
/// [`WorkspaceTreeCtx`] behind an `Arc`. In single-importer mode this
/// `Arc` is sole-owned by [`TreeCtx`]; in multi-importer mode
/// `Arc::clone(&workspace)` is handed to every per-importer
/// [`TreeCtx`] so importer N's tree walk reuses importer M's resolved
/// envelopes via the shared maps.
///
/// [`extend_tree`]: super::extend_tree
pub struct TreeCtx {
    /// Workspace catalogs used to resolve `catalog:` children of injected
    /// workspace packages. Other transitive dependencies keep catalog
    /// resolution disabled.
    pub(super) catalogs: Catalogs,
    /// Directory `pnpm-workspace.yaml` sits in, which a `file:` /
    /// `link:` catalog entry's relative path is measured from.
    pub(super) catalogs_dir: Option<PathBuf>,
    pub(super) workspace: Arc<WorkspaceTreeCtx>,
    /// Configured `patchedDependencies` (already grouped by name).
    /// Shared by `Arc` so the lookup table doesn't get cloned per
    /// recursive call. `None` when no patches are configured for this
    /// install.
    pub(super) patched_dependencies: Option<Arc<PatchGroupRecord>>,
    /// The importer-wide slice of the shared workspace-resolution cache
    /// key, built once here so the per-edge key construction shares it.
    /// See [`super::workspace_ctx::WorkspaceResolutionOptionsKey`].
    pub(super) workspace_resolution_options_key:
        Arc<super::workspace_ctx::WorkspaceResolutionOptionsKey>,
    pub(super) options: ResolutionDepthOptions,
    pub(super) importer: TreeImporterContext,
}

pub(super) struct ResolutionDepthOptions {
    pub(super) base: ResolveOptions,
    /// [`ResolveOptions`] handed to the resolver for importer-level
    /// (direct) dependencies, `depth == 0`. Differs from `base_opts`
    /// only in `pick_lowest_version`, which is set under
    /// `resolutionMode: time-based` / `lowest-direct`. Built once per
    /// importer by [`TreeCtx::with_resolution_mode`].
    direct: ResolveOptions,
    /// [`ResolveOptions`] handed to the resolver for transitive
    /// dependencies, `depth > 0`. Disables implicit workspace links
    /// unless deep linking is enabled. Always picks highest; carries the
    /// `time-based` publish-date cutoff in `published_by`. Built once
    /// per importer, then adjusted by [`TreeCtx::with_resolution_mode`].
    subdep: ResolveOptions,
}

pub(super) struct TreeImporterContext {
    /// Absolute root used to make ownerless snapshot `link:` ids stable
    /// across importers at different depths.
    pub(super) lockfile_dir: PathBuf,
    /// The importer this per-importer context walks for. Recorded into
    /// [`WorkspaceTreeCtx`]'s `first_importer_by_pkg` when one of its
    /// occurrences owns a package's shared children context.
    pub(super) id: String,
    pub(super) order: usize,
    /// Importer anchor for re-rendering `link:` targets against
    /// [`Self::lockfile_dir`], derived once here, the per-edge
    /// `pkgIdWithPatchHash` fold reads it for every workspace edge.
    pub(super) link_anchor: crate::link_target::ImporterAnchor,
    /// Like [`Self::link_anchor`], but against `base_opts.lockfile_dir`
    /// verbatim, the pair the per-edge canonical-resolution rendering
    /// computed from, kept separate so the cache changes no behavior
    /// even when the two lockfile-dir spellings differ.
    pub(super) base_link_anchor: crate::link_target::ImporterAnchor,
    /// The [`TargetDistances`] of this importer's update scope, fetched
    /// from the workspace on first use. See [`TreeCtx::target_distances`].
    target_distances: OnceLock<Arc<TargetDistances>>,
    /// The directories of the workspace projects and the publish directories
    /// they link, built on first use. See
    /// `resolves_children_through_catalogs` in the walk.
    pub(super) workspace_project_dirs: OnceLock<HashSet<PathBuf>>,
    /// The catalog each `catalog:` direct dependency of this importer's
    /// manifest names, by alias.
    pub(super) catalog_references: HashMap<String, String>,
}

impl TreeCtx {
    /// Construct a single-importer context with a fresh
    /// [`WorkspaceTreeCtx`]. The multi-importer orchestrator uses
    /// [`Self::with_workspace`] instead so per-importer contexts share
    /// the same workspace ctx.
    #[must_use]
    pub fn new(base_opts: ResolveOptions) -> Self {
        let lockfile_dir = if base_opts.project.lockfile_dir.as_os_str().is_empty() {
            base_opts.project.project_dir.clone()
        } else {
            base_opts.project.lockfile_dir.clone()
        };
        let lockfile_dir = pnpm_fs::lexical_normalize(&lockfile_dir);
        TreeCtx {
            workspace_resolution_options_key: Arc::new(
                super::workspace_ctx::WorkspaceResolutionOptionsKey::new(&base_opts),
            ),
            catalogs: Catalogs::new(),
            catalogs_dir: None,
            workspace: Arc::new(WorkspaceTreeCtx::default()),
            patched_dependencies: None,
            importer: TreeImporterContext {
                link_anchor: crate::link_target::ImporterAnchor::new(
                    &base_opts.project.project_dir,
                    &lockfile_dir,
                ),
                base_link_anchor: crate::link_target::ImporterAnchor::new(
                    &base_opts.project.project_dir,
                    &base_opts.project.lockfile_dir,
                ),
                target_distances: OnceLock::new(),
                workspace_project_dirs: OnceLock::new(),
                lockfile_dir,
                id: pnpm_lockfile::Lockfile::ROOT_IMPORTER_KEY.to_string(),
                order: 0,
                catalog_references: HashMap::default(),
            },
            options: ResolutionDepthOptions {
                direct: base_opts.clone(),
                subdep: create_subdep_options(&base_opts),
                base: base_opts,
            },
        }
    }

    /// Construct a per-importer context that shares its dedup maps
    /// with `workspace`. The caller is responsible for keeping
    /// `workspace` alive across importers (typically via
    /// `Arc::clone(&workspace)`).
    pub fn with_workspace(workspace: Arc<WorkspaceTreeCtx>, base_opts: ResolveOptions) -> Self {
        let lockfile_dir = if base_opts.project.lockfile_dir.as_os_str().is_empty() {
            base_opts.project.project_dir.clone()
        } else {
            base_opts.project.lockfile_dir.clone()
        };
        let lockfile_dir = pnpm_fs::lexical_normalize(&lockfile_dir);
        TreeCtx {
            workspace_resolution_options_key: Arc::new(
                super::workspace_ctx::WorkspaceResolutionOptionsKey::new(&base_opts),
            ),
            catalogs: Catalogs::new(),
            catalogs_dir: None,
            workspace,
            patched_dependencies: None,
            importer: TreeImporterContext {
                link_anchor: crate::link_target::ImporterAnchor::new(
                    &base_opts.project.project_dir,
                    &lockfile_dir,
                ),
                base_link_anchor: crate::link_target::ImporterAnchor::new(
                    &base_opts.project.project_dir,
                    &base_opts.project.lockfile_dir,
                ),
                target_distances: OnceLock::new(),
                workspace_project_dirs: OnceLock::new(),
                lockfile_dir,
                id: pnpm_lockfile::Lockfile::ROOT_IMPORTER_KEY.to_string(),
                order: 0,
                catalog_references: HashMap::default(),
            },
            options: ResolutionDepthOptions {
                direct: base_opts.clone(),
                subdep: create_subdep_options(&base_opts),
                base: base_opts,
            },
        }
    }

    #[must_use]
    pub(crate) fn with_lockfile_dir(mut self, lockfile_dir: &Path) -> Self {
        self.importer.lockfile_dir = pnpm_fs::lexical_normalize(lockfile_dir);
        self.importer.link_anchor = crate::link_target::ImporterAnchor::new(
            &self.options.base.project.project_dir,
            &self.importer.lockfile_dir,
        );
        self
    }

    /// Derive the depth-specific resolve options from `resolutionMode`.
    ///
    /// - `pick_lowest_direct`, resolve direct dependencies to their
    ///   lowest satisfying version (`time-based` / `lowest-direct`).
    /// - `subdep_published_by`, the publish-date cutoff applied to
    ///   transitive dependencies. Under `time-based` this is the
    ///   workspace-wide cutoff computed from the resolved direct deps
    ///   (clamped by `minimumReleaseAge`); otherwise it is just
    ///   `base_opts.published_by` (the `minimumReleaseAge` cutoff),
    ///   leaving subdep resolution unchanged.
    ///
    /// Splits the importer-dep pick from the subdep pick (always
    /// highest, constrained by the computed `publishedBy`).
    #[must_use]
    pub fn with_resolution_mode(
        mut self,
        pick_lowest_direct: bool,
        subdep_published_by: Option<Timestamp>,
    ) -> Self {
        self.options.direct.version.pick_lowest_version = pick_lowest_direct;
        self.options.subdep.version.pick_lowest_version = false;
        self.options.subdep.policy.fallback_published_by = self.options.base
            .policy
            .published_by;
        self.options.subdep.policy.published_by = subdep_published_by;
        self
    }

    /// `catalogs_dir` is where `pnpm-workspace.yaml` sits, the
    /// directory a `file:` / `link:` catalog entry's relative path is
    /// measured from.
    #[must_use]
    pub fn with_catalogs(mut self, catalogs: Catalogs, catalogs_dir: Option<PathBuf>) -> Self {
        self.catalogs = catalogs;
        self.catalogs_dir = catalogs_dir;
        self
    }

    /// Resolve the depth-0 walks that follow with the subdep version policy.
    /// Workspace linking still follows their depth-0 placement.
    ///
    /// The importer orchestrator calls this once the manifest-declared
    /// direct deps have seeded: every later [`extend_tree`] on this ctx
    /// installs hoisted peers, which pnpm resolves like transitive deps
    /// (highest satisfying version, under the subdep publish-date
    /// cutoff) even though they land at the importer level, a hoisted
    /// peer is not a dependency the user declared, so the direct-dep
    /// pick of `resolutionMode: lowest-direct` / `time-based` must not
    /// apply to it.
    ///
    /// [`extend_tree`]: super::extend_tree
    pub fn resolve_new_direct_deps_as_subdeps(&mut self) {
        self.options.direct = ResolveOptions {
            project: pnpm_resolving_resolver_base::ResolverProjectOptions {
                link_workspace_packages: self.options.direct.project.link_workspace_packages,
                ..self.options.subdep.project.clone()
            },
            ..self.options.subdep.clone()
        };
    }

    /// The [`ResolveOptions`] to hand the resolver for a node at the
    /// given `depth`: importer-level deps (`depth == 0`) use
    /// [`ResolutionDepthOptions::direct`]; everything below uses
    /// [`ResolutionDepthOptions::subdep`].
    pub(super) fn opts_for_depth(&self, depth: i32) -> &ResolveOptions {
        if depth == 0 { &self.options.direct } else { &self.options.subdep }
    }

    /// Borrow the shared workspace ctx so callers can hand the same
    /// `Arc::clone` to the next per-importer [`TreeCtx`].
    #[must_use]
    pub fn workspace(&self) -> &Arc<WorkspaceTreeCtx> {
        &self.workspace
    }

    pub(super) fn update_reuse_scope(&self) -> &UpdateReuseScope {
        self.workspace.update_reuse_scope_for(&self.importer.id)
    }

    pub(super) fn update_scope(&self) -> UpdateScope<'_> {
        UpdateScope { reuse: self.update_reuse_scope(), max_depth: self.workspace.reuse.depth }
    }

    /// The [`TargetDistances`] of this importer's update scope, looked up
    /// in the workspace once per importer.
    pub(super) fn target_distances(&self) -> &TargetDistances {
        self.importer.target_distances.get_or_init(|| {
            self.workspace.target_distances_for(&self.importer.id)
        })
    }

    pub(super) fn update_cache_scope(&self) -> Option<String> {
        (!matches!(self.update_reuse_scope(), UpdateReuseScope::All)).then(|| {
            self.importer.id.clone()
        })
    }

    /// Set the importer this context walks for. See [`TreeCtx`]'s
    /// `importer_id` field.
    #[must_use]
    pub fn with_importer_id(mut self, importer_id: String) -> Self {
        self.importer.id = importer_id;
        self.importer.target_distances = OnceLock::new();
        self
    }

    /// Record which catalog each `catalog:` direct dependency of
    /// `manifest` names. A later dependency group overrides an earlier
    /// one, as in the importer's direct specs.
    #[must_use]
    pub(crate) fn with_catalog_references(mut self, manifest: &PackageManifest) -> Self {
        let mut references = HashMap::default();
        for (alias, specifier) in manifest.dependencies([
            DependencyGroup::Peer,
            DependencyGroup::Dev,
            DependencyGroup::Prod,
            DependencyGroup::Optional,
        ]) {
            match parse_catalog_protocol(specifier) {
                Some(catalog) => references.insert(alias.to_string(), catalog.to_string()),
                None => references.remove(alias),
            };
        }
        self.importer.catalog_references = references;
        self
    }

    /// Set this importer's position in the workspace input order.
    /// Child-subtree ownership uses it after depth, matching pnpm's
    /// deterministic `(depth, importer order, parent path)` tie-break.
    #[must_use]
    pub fn with_importer_order(mut self, importer_order: usize) -> Self {
        self.importer.order = importer_order;
        self
    }

    /// Attach the install's `patchedDependencies` map. When `Some`,
    /// the per-node walker looks every resolved `name@version` up via
    /// [`get_patch_info`] and appends `(patch_hash=<hash>)` to the
    /// `pkgIdWithPatchHash` on a match.
    ///
    /// [`get_patch_info`]: pnpm_patching::get_patch_info
    #[must_use]
    pub fn with_patched_dependencies(
        mut self,
        patched_dependencies: Option<Arc<PatchGroupRecord>>,
    ) -> Self {
        self.patched_dependencies = patched_dependencies;
        self
    }

    /// Attach a `readPackageHook` to the underlying [`WorkspaceTreeCtx`].
    /// `manifest_hook` is workspace-wide (one hook per install), so this
    /// passthrough relies on the workspace ctx being sole-owned.
    /// `TreeCtx::new` always satisfies that, and the multi-importer
    /// orchestrator [`fn@crate::resolve_workspace`] hands the hook in via
    /// [`WorkspaceTreeCtx::with_manifest_hook`] before sharing the
    /// `Arc`. Panics if the workspace ctx has already been cloned,
    /// callers must set the hook before sharing the context.
    #[must_use]
    pub fn with_manifest_hook(mut self, manifest_hook: Option<ManifestHook>) -> Self {
        Arc::get_mut(&mut self.workspace)
            .expect("with_manifest_hook called after the workspace ctx was shared via Arc::clone")
            .hooks
            .manifests
            .manifest_hook = manifest_hook;
        self
    }

    /// Attach the post-pnpmfile [`ManifestHook`] (overrides) to the
    /// underlying [`WorkspaceTreeCtx`]; same sole-ownership contract as
    /// [`Self::with_manifest_hook`].
    #[must_use]
    pub fn with_overrides_hook(mut self, overrides_hook: Option<ManifestHook>) -> Self {
        Arc::get_mut(&mut self.workspace)
            .expect("with_overrides_hook called after the workspace ctx was shared via Arc::clone")
            .hooks
            .manifests
            .overrides_hook = overrides_hook;
        self
    }

    #[must_use]
    pub fn with_pnpmfile_hook(mut self, pnpmfile_hook: Option<Arc<dyn PnpmfileHooks>>) -> Self {
        Arc::get_mut(&mut self.workspace)
            .expect("with_pnpmfile_hook called after the workspace ctx was shared via Arc::clone")
            .hooks
            .manifests
            .pnpmfile_hook = pnpmfile_hook;
        self
    }

    /// Attach the `context.log(...)` sink the `pnpmfile_hook`'s
    /// `readPackage` calls forward to. Like [`Self::with_pnpmfile_hook`],
    /// this targets the underlying [`WorkspaceTreeCtx`] and panics if it
    /// has already been shared via `Arc::clone`.
    #[must_use]
    pub fn with_read_package_log(mut self, read_package_log: Option<pnpm_hooks::LogFn>) -> Self {
        Arc::get_mut(&mut self.workspace)
            .expect(
                "with_read_package_log called after the workspace ctx was shared via Arc::clone",
            )
            .hooks
            .read_package_log = read_package_log;
        self
    }

    /// Set the install's `autoInstallPeers` flag on the underlying
    /// [`WorkspaceTreeCtx`]. Like [`Self::with_pnpmfile_hook`], panics if
    /// it has already been shared via `Arc::clone`.
    #[must_use]
    pub fn with_auto_install_peers(mut self, auto_install_peers: bool) -> Self {
        Arc::get_mut(&mut self.workspace)
            .expect(
                "with_auto_install_peers called after the workspace ctx was shared via Arc::clone",
            )
            .policy
            .auto_install_peers = auto_install_peers;
        self
    }

    /// Take ownership of `self` and emit the final [`ResolvedTree`]
    /// the peer-resolution stage consumes. The orchestrator passes its
    /// cumulative [`DirectDep`] list (initial walk + each hoist
    /// iteration's contributions) as `direct`.
    ///
    /// When the [`WorkspaceTreeCtx`] is sole-owned by this context
    /// (single-importer install) the inner mutex contents move
    /// directly into the [`ResolvedTree`]; otherwise the maps are
    /// cloned out via [`WorkspaceTreeCtx::snapshot`].
    #[must_use]
    pub fn into_resolved_tree(self, direct: Vec<DirectDep>) -> ResolvedTree {
        match Arc::try_unwrap(self.workspace) {
            Ok(ws) => ws.into_resolved_tree(direct),
            Err(arc) => arc.snapshot(direct),
        }
    }

    /// Build a snapshot of the current tree state without consuming
    /// `self`. The orchestrator's hoist loop snapshots after each
    /// [`extend_tree`] call to run [`fn@crate::resolve_peers`] over the
    /// growing tree and find missing peers to hoist next.
    ///
    /// [`extend_tree`]: super::extend_tree
    #[must_use]
    pub fn snapshot(&self, direct: Vec<DirectDep>) -> ResolvedTree {
        self.workspace.snapshot(direct)
    }

    /// Build an importer-scoped snapshot for a peer-hoist pass.
    #[must_use]
    pub fn snapshot_reachable_from(&self, direct: Vec<DirectDep>) -> ResolvedTree {
        self.workspace.snapshot_reachable_from(direct)
    }

    /// The preferred-version buckets for `names`: the accepted seed
    /// entries merged with every version this run has resolved into the
    /// settled reachable tree (seed entries win per selector); see
    /// [`WorkspaceTreeCtx::run_preferred_versions`]. The peer-hoist
    /// pickers look up only their missing-peer names, so this
    /// materializes a handful of buckets instead of a per-importer copy
    /// of the whole run history.
    /// Only concrete versions are eligible: manifest ranges would widen
    /// the specifier used to install a missing peer.
    pub(crate) fn preferred_versions_for_names<'name>(
        &self,
        seed: &pnpm_resolving_resolver_base::PreferredVersions,
        names: impl Iterator<Item = &'name str>,
        accepts_seed: impl Fn(&str, &str, &VersionSelectorEntry) -> bool,
    ) -> pnpm_resolving_resolver_base::PreferredVersions {
        let run = self.workspace.run_preferred_versions();
        let mut out = pnpm_resolving_resolver_base::PreferredVersions::new();
        for name in names {
            let mut bucket = seed
                .get(name)
                .cloned()
                .unwrap_or_default();
            let resolved = run.versions.get(name);
            bucket.retain(|version, entry| {
                entry.selector_type() == VersionSelectorType::Version
                    && (resolved.is_some_and(|versions| versions.contains_key(version))
                        || accepts_seed(name, version, entry))
            });
            for (selector, entry) in resolved.into_iter().flatten() {
                bucket.entry(selector.clone()).or_insert_with(|| entry.clone());
            }
            if !bucket.is_empty() {
                out.insert(name.to_string(), bucket);
            }
        }
        out
    }

    /// [`ProviderTiers::optional`] for each of
    /// `names`, from the `locked` versions and the versions this run has
    /// resolved into the settled reachable tree.
    pub(crate) fn optional_peer_version_tiers<'name>(
        &self,
        locked: &HashMap<String, HashSet<String>>,
        names: impl Iterator<Item = &'name str>,
    ) -> HashMap<String, ProviderTiers> {
        let names: Vec<&str> = names.collect();
        let mut resolved = self.run_resolved_versions(names.iter().copied());
        let mut out = HashMap::default();
        for name in names {
            let resolved = resolved.remove(name).unwrap_or_default();
            let tiers = ProviderTiers::optional(locked.get(name), resolved);
            if !tiers.is_empty() {
                out.insert(name.to_string(), tiers);
            }
        }
        out
    }

    /// The versions of each of `names` that this run has resolved into the
    /// settled reachable tree. A name the run has not resolved is absent.
    pub(crate) fn run_resolved_versions<'name>(
        &self,
        names: impl Iterator<Item = &'name str>,
    ) -> HashMap<String, HashSet<String>> {
        let run = self.workspace.run_preferred_versions();
        names
            .filter_map(|name| {
                let versions: HashSet<String> = run.versions
                    .get(name)
                    .into_iter()
                    .map(std::collections::BTreeMap::keys)
                    .flat_map(std::iter::Iterator::cloned)
                    .collect();
                (!versions.is_empty()).then(|| (name.to_string(), versions))
            })
            .collect()
    }
}

fn create_subdep_options(base_opts: &ResolveOptions) -> ResolveOptions {
    ResolveOptions {
        project: pnpm_resolving_resolver_base::ResolverProjectOptions {
            link_workspace_packages: if base_opts.project
                .link_workspace_packages
                .enabled_at_depth(1)
            {
                base_opts.project.link_workspace_packages
            } else {
                LinkWorkspacePackages::Off
            },
            ..base_opts.project.clone()
        },
        ..base_opts.clone()
    }
}
