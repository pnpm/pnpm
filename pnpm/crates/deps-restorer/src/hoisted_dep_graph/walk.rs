use super::{
    DepHierarchy,
    DependenciesGraph,
    DependenciesGraphNode,
    DirectDependenciesByImporterId,
    HoistedDepGraphError,
    LockfileToDepGraphResult,
    LockfileToHoistedDepGraphOptions,
    installability_skip,
    lookup_package_metadata,
    package_present_at,
    path_relative_to_lockfile_dir,
    resolution_changed_at,
};
use crate::safe_join_modules_dir::safe_join_modules_dir;
use indexmap::IndexSet;
use pnpm_deps_path::get_pkg_id_with_patch_hash;
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    PackageKey,
    PkgIdWithPatchHash,
};
use pnpm_modules_yaml::DepPath;
use pnpm_real_hoist::{
    HoisterResult,
    RcByPtr,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// Every directory each package landed in, in visit order. The first
/// entry wins for parent → child wiring.
///
/// A lookup tries the exact snapshot key, then falls back to
/// [`pnpm_real_hoist::pkg_id`]. A directory is recorded under its own
/// key and under every peer variant the hoister deduplicated into it,
/// so an edge finds the copy that serves the variant it declares. The
/// package id covers an edge whose variant reached no directory.
#[derive(Default)]
pub(super) struct PackageLocations {
    by_pkg_id: BTreeMap<String, Vec<PathBuf>>,
    by_package_key: HashMap<PackageKey, Vec<PathBuf>>,
}

impl PackageLocations {
    fn first(&self, pkg_key: &PackageKey) -> Option<&PathBuf> {
        self.first_exact(pkg_key)
            .or_else(|| {
                self.by_pkg_id
                    .get(&pnpm_real_hoist::pkg_id(pkg_key))
                    .and_then(|locations| locations.first())
            })
    }

    fn first_exact(&self, pkg_key: &PackageKey) -> Option<&PathBuf> {
        self.by_package_key.get(pkg_key).and_then(|locations| locations.first())
    }

    /// Record `dir` under a further snapshot key it serves: a peer
    /// variant the hoister deduplicated into this copy.
    fn record_served(&mut self, pkg_key: PackageKey, dir: PathBuf) {
        self.by_package_key
            .entry(pkg_key)
            .or_default()
            .push(dir);
    }

    fn record(&mut self, pkg_key: &PackageKey, dir: &Path) {
        self.by_pkg_id
            .entry(pnpm_real_hoist::pkg_id(pkg_key))
            .or_default()
            .push(dir.to_path_buf());
        self.by_package_key
            .entry(pkg_key.clone())
            .or_default()
            .push(dir.to_path_buf());
    }
}

impl WalkState<'_> {
    /// Pass 2, fill in each node's `children` map from the
    /// now-complete package location index, then assemble the result.
    ///
    /// The walk intentionally leaves `children` empty: every sibling and
    /// descendant of a node must have its directory recorded in
    /// package locations before any node resolves its children,
    /// so the location index is complete by the time children are
    /// computed. The simplest way to preserve that invariant is to
    /// insert everything first and resolve children second.
    pub(super) fn into_result(
        mut self,
        root_hierarchy: DepHierarchy,
    ) -> Result<LockfileToDepGraphResult, HoistedDepGraphError> {
        fill_children(&mut self.result.graph, &self.package_locations, self.lockfile)?;

        // The hoister produced a children order; the directory keys in
        // `root_hierarchy` follow it, and
        // `direct_dependencies_by_importer_id["."]` is built from that
        // order.
        let mut direct_dependencies_by_importer_id: DirectDependenciesByImporterId =
            BTreeMap::new();
        direct_dependencies_by_importer_id.insert(
            Lockfile::ROOT_IMPORTER_KEY.to_string(),
            root_direct_deps(&root_hierarchy, &self.result.graph),
        );

        // `link:` entries are skipped; they don't enter the hoist tree
        // and have no `pkg_locations` entry. The install pipeline handles
        // them via [`crate::SymlinkDirectDependencies`]'s `link_only` pass
        // after the hoisted linker runs.
        for importer_id in self.per_importer_direct_deps.keys() {
            let Some(importer) = self.lockfile.importers.get(importer_id) else { continue };
            let modules_dir = self.opts.modules_dirs.of_importer_id(importer_id);
            direct_dependencies_by_importer_id.insert(
                importer_id.clone(),
                importer_direct_deps(
                    importer,
                    &modules_dir,
                    &self.result.graph,
                    &self.package_locations,
                ),
            );
        }

        // Hierarchy: one entry per importer root. Root importer gets
        // `lockfile_dir`; non-root workspace importers get
        // `<lockfile_dir>/<importer_id>`, the linker walks each
        // importer's subtree under its own root.
        let mut hierarchy = BTreeMap::new();
        hierarchy.insert(self.opts.modules_dirs.lockfile_dir().to_path_buf(), root_hierarchy);
        hierarchy.extend(self.per_importer_hierarchies);

        Ok(LockfileToDepGraphResult {
            direct_dependencies_by_importer_id,
            hierarchy,
            ..self.result
        })
    }
}
/// The root importer's direct dependencies, in the children order the
/// hoister produced.
pub(super) fn root_direct_deps(
    root_hierarchy: &DepHierarchy,
    graph: &DependenciesGraph,
) -> BTreeMap<String, PathBuf> {
    let mut direct_deps = BTreeMap::new();
    for child_dir in root_hierarchy.0.keys() {
        if let Some(alias) = graph.get(child_dir).and_then(|node| node.alias.as_deref()) {
            direct_deps.insert(alias.to_string(), child_dir.clone());
        }
    }
    direct_deps
}
/// One non-root importer's direct dependencies, read off its declared
/// lockfile entries rather than off its hoist-tree node: the hoister
/// moves dedupe-able deps up to root, leaving the workspace node's
/// children empty even when the importer declared those deps.
///
/// Each dependency resolves through [`direct_dep_location`].
pub(super) fn importer_direct_deps(
    importer: &pnpm_lockfile::ProjectSnapshot,
    modules_dir: &Path,
    graph: &DependenciesGraph,
    pkg_locations: &PackageLocations,
) -> BTreeMap<String, PathBuf> {
    let mut direct_deps = BTreeMap::new();
    for dep_map in [
        importer.dependencies.as_ref(),
        importer.dev_dependencies.as_ref(),
        importer.optional_dependencies.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        for (alias, spec) in dep_map {
            // For an aliased dep the snapshot key uses the alias's own
            // (name, suffix); for a regular dep it's `(alias, version)`.
            let Some(dep_key) = spec.version.resolved_key(alias) else { continue };
            let own_copy = modules_dir.join(alias.to_string());
            if let Some(location) = direct_dep_location(own_copy, &dep_key, graph, pkg_locations) {
                direct_deps.insert(alias.to_string(), location);
            }
        }
    }
    direct_deps
}
/// Where an importer finds its direct dependency `dep_key`.
///
/// A copy the hoister placed in the importer's own `modules_dir` is the one
/// the importer resolves, even when another importer's copy of the same
/// snapshot was recorded first. An exact snapshot match is taken before a
/// package-id match, so a copy of another peer variant in `own_copy` never
/// shadows the variant's own location; the package id still finds a variant
/// the hoister collapsed.
fn direct_dep_location(
    own_copy: PathBuf,
    dep_key: &PackageKey,
    graph: &DependenciesGraph,
    pkg_locations: &PackageLocations,
) -> Option<PathBuf> {
    let own_key = graph
        .get(&own_copy)
        .and_then(|node| {
            node.package.dep_path
                .as_str()
                .parse::<PackageKey>()
                .ok()
        });
    if own_key.as_ref() == Some(dep_key) {
        return Some(own_copy);
    }
    if let Some(exact) = pkg_locations.first_exact(dep_key) {
        return Some(exact.clone());
    }
    if own_key.is_some_and(|key| pnpm_real_hoist::pkg_id(&key) == pnpm_real_hoist::pkg_id(dep_key))
    {
        return Some(own_copy);
    }
    pkg_locations.first(dep_key).cloned()
}
/// Second walker pass: with every node's directory already in
/// `pkg_locations`, resolve each graph node's `children: alias →
/// dir` map by looking up the node's snapshot in the lockfile.
pub(super) fn fill_children(
    graph: &mut DependenciesGraph,
    pkg_locations: &PackageLocations,
    lockfile: &Lockfile,
) -> Result<(), HoistedDepGraphError> {
    let dirs: Vec<PathBuf> = graph.keys().cloned().collect();
    for dir in dirs {
        let reference = graph[&dir].package.dep_path.as_str().to_string();
        let pkg_key: PackageKey = match reference.parse() {
            Ok(key) => key,
            Err(source) => {
                return Err(HoistedDepGraphError::BadReference { reference, source });
            }
        };
        let snapshot = lockfile.snapshots
            .as_ref()
            .and_then(|m| m.get(&pkg_key));
        let children = compute_children(snapshot, pkg_locations);
        if let Some(node) = graph.get_mut(&dir) {
            node.children = children;
        }
    }
    Ok(())
}
/// Mutable scratch space the recursive walker threads through
/// every level. Borrowing the lockfile + opts up
/// front avoids passing four separate arguments. `skipped` is
/// owned (cloned from `opts.skipped`) because the walker mutates
/// it; every dep that fails the installability check gets added.
pub(super) struct WalkState<'a> {
    pub result: LockfileToDepGraphResult,
    pub(super) lockfile: &'a Lockfile,
    pub(super) opts: &'a LockfileToHoistedDepGraphOptions<'a>,
    /// The graph the current lockfile produces, when there is one. Only
    /// [`walk_dep`]'s presence check reads it, to see whether the
    /// package the previous install put at a directory resolves the same
    /// way as the one going there now. `None` on the fresh-lockfile
    /// path, which has no current lockfile to walk.
    pub(super) prev_graph: Option<&'a DependenciesGraph>,
    pub(super) package_locations: PackageLocations,
    /// Per-non-root-importer hierarchy emitted while walking
    /// `Workspace`-kind nodes. Outer key is the importer's root
    /// directory (`<lockfile_dir>/<importer_id>`). Folded into
    /// [`LockfileToDepGraphResult::hierarchy`] alongside the root
    /// importer's hierarchy by [`build_dep_graph`](crate::hoisted_dep_graph::build_dep_graph).
    pub(super) per_importer_hierarchies: BTreeMap<PathBuf, DepHierarchy>,
    /// Per-non-root-importer direct dependencies emitted while
    /// walking `Workspace`-kind nodes. Outer key is the importer
    /// id from the lockfile (e.g. `packages/foo`). Folded into
    /// [`LockfileToDepGraphResult::direct_dependencies_by_importer_id`]
    /// alongside the root importer's entry by [`build_dep_graph`](crate::hoisted_dep_graph::build_dep_graph).
    pub(super) per_importer_direct_deps: DirectDependenciesByImporterId,
}
/// Recursive walker over `HoisterResult.dependencies`. Skips the
/// store-fetch / installability path; here the walker only computes
/// node identity, location, children, and hoisted-location records.
///
/// No cycle detection, the walk trusts the hoister to produce a
/// DAG. The hoister's own cyclic-input tests pin that property.
pub(super) fn walk_deps(
    state: &mut WalkState<'_>,
    modules: &Path,
    deps: &IndexSet<RcByPtr<HoisterResult>>,
) -> Result<DepHierarchy, HoistedDepGraphError> {
    let mut hierarchy: BTreeMap<PathBuf, DepHierarchy> = BTreeMap::new();
    for dep in deps {
        if let Some((dir, inner_hierarchy)) = walk_dep(state, modules, dep)? {
            hierarchy.insert(dir, inner_hierarchy);
        }
    }
    Ok(DepHierarchy(hierarchy))
}
/// One node of [`walk_deps`]. `None` when the node contributes nothing
/// to the parent's hierarchy: a workspace importer, a link placeholder,
/// or a package the installability filter skipped.
pub(super) fn walk_dep(
    state: &mut WalkState<'_>,
    modules: &Path,
    dep: &RcByPtr<HoisterResult>,
) -> Result<Option<(PathBuf, DepHierarchy)>, HoistedDepGraphError> {
    // The first reference is the snapshot key of the copy that holds
    // this directory; see `record_served_variants` for the rest.
    let Some(reference) = dep.0.references
        .borrow()
        .iter()
        .next()
        .cloned()
    else {
        return Ok(None);
    };

    if state.result.skipped.contains(&reference) {
        return Ok(None);
    }

    if let Some(importer_id) = reference.strip_prefix("workspace:") {
        walk_workspace_importer(state, dep, importer_id)?;
        return Ok(None);
    }

    let Some(resolved) = resolve_reference(state, &reference)? else {
        return Ok(None);
    };

    if installability_skip(state, &resolved.pkg_key, resolved.metadata, resolved.snapshot)? {
        state.result.skipped.insert(reference);
        return Ok(None);
    }

    let dir = safe_join_modules_dir(modules, &dep.0.name)?;
    let dep_location = path_relative_to_lockfile_dir(&dir, state.opts.modules_dirs.lockfile_dir());
    let present = package_is_reusable(state, &resolved, &reference, &dep_location, modules, &dir);

    // Insert *before* recursing (insert + push to `pkg_locations`, then
    // recurse) so every node's location is recorded ahead of any child
    // that needs to resolve to it. `children` is filled in by
    // `fill_children` after the whole walk is done.
    state.result.graph.insert(
        dir.clone(),
        graph_node(dep, reference.clone(), &resolved, present, dir.clone(), modules.to_path_buf()),
    );
    record_package_location(state, &resolved.pkg_key, &dir);
    record_served_variants(state, &dep.0, &dir);

    record_injected_location(&mut state.result, &resolved, &reference, &dir);

    let hierarchy = walk_deps(state, &dir.join("node_modules"), &dep.0.dependencies.borrow())?;

    // `hoistedLocations` is pushed AFTER the recursion. The
    // pre-recursion sites that mutate state are for graph/index
    // identity; this one is the user-visible location list that the
    // linker consumes.
    state.result.hoisted_locations
        .entry(reference)
        .or_default()
        .push(dep_location);
    Ok(Some((dir, hierarchy)))
}
fn record_injected_location(
    result: &mut super::LockfileToDepGraphResult,
    resolved: &ResolvedReference<'_>,
    reference: &str,
    dir: &Path,
) {
    // Directory resolutions are injected workspace packages. Record
    // every dir an injected dep lands in for the post-install re-mirror
    // step, so a future re-mirror pass has the input it needs.
    if let LockfileResolution::Directory(_) = &resolved.metadata.resolution {
        result.injection_targets_by_dep_path
            .entry(reference.to_owned())
            .or_default()
            .push(dir.to_path_buf());
    }
}
/// Mutable directory dependencies need a fresh copy unless a selected rebuild
/// leaves them out. Other packages must match both the previous recorded
/// location and the on-disk manifest version, and retain their resolution. A
/// patched package is no exception: `reference` carries its `patch_hash`, so a
/// changed patch is recorded under another key.
pub(super) fn package_is_reusable(
    state: &WalkState<'_>,
    resolved: &ResolvedReference<'_>,
    reference: &str,
    dep_location: &str,
    modules: &Path,
    dir: &Path,
) -> bool {
    let is_directory = matches!(resolved.metadata.resolution, LockfileResolution::Directory(_));
    let reuse_directory = is_directory
        && state.opts.rebuild.is_some_and(|rebuild| !rebuild.selects_snapshot(&resolved.pkg_key));
    let expected_version = if is_directory {
        resolved.metadata.version.clone()
    } else {
        Some(
            resolved.metadata.version
                .clone()
                .unwrap_or_else(|| resolved.pkg_key.suffix.version().to_string()),
        )
    };
    !state.opts.force
        && (!is_directory || reuse_directory)
        && state.opts.current_hoisted_locations.is_some_and(|locations| {
            locations
                .get(reference)
                .is_some_and(|dirs| {
                    dirs.iter()
                        .any(|dir| dir == dep_location)
                })
        })
        && !resolution_changed_at(state.prev_graph, dir, &resolved.metadata.resolution)
        && package_present_at(
            modules,
            dir,
            expected_version.as_deref(),
            state.opts.rebuild.is_some_and(|rebuild| {
                rebuild.selects_git_package(&resolved.pkg_key, &resolved.metadata.resolution)
            }),
        )
}
/// Workspace-kind hoister children are non-root workspace importers.
/// Recurse into their (post-hoist, often-empty) dependencies under
/// the importer's modules directory to capture any deps the
/// hoister couldn't move up; those become nested entries in the
/// per-importer hierarchy. The workspace node itself is *not* added to
/// the graph or to the parent's hierarchy: it has no package contents
/// to import. Per-importer `direct_dependencies_by_importer_id` is
/// computed in [`WalkState::into_result`] from the lockfile (not from
/// the hoister tree) because hoisted siblings don't appear in the
/// workspace node's children.
pub(super) fn walk_workspace_importer(
    state: &mut WalkState<'_>,
    dep: &RcByPtr<HoisterResult>,
    importer_id: &str,
) -> Result<(), HoistedDepGraphError> {
    let importer_root = state.opts.modules_dirs.lockfile_dir().join(importer_id);
    let modules_dir = state.opts.modules_dirs.of(&importer_root);
    let importer_hierarchy = walk_deps(state, &modules_dir, &dep.0.dependencies.borrow())?;
    let has_deps = state.lockfile.importers
        .get(importer_id)
        .is_some_and(|importer| {
            importer.dependencies
                .as_ref()
                .is_some_and(|deps| !deps.is_empty())
                || importer.dev_dependencies
                    .as_ref()
                    .is_some_and(|deps| !deps.is_empty())
                || importer.optional_dependencies
                    .as_ref()
                    .is_some_and(|deps| !deps.is_empty())
        })
        || !dep.0.dependencies.borrow().is_empty();
    if has_deps {
        state.per_importer_hierarchies.insert(importer_root, importer_hierarchy);
    }
    // Reserve the importer's slot so [`WalkState::into_result`]'s
    // post-walk loop knows the importer was visited, even when it ends
    // up with zero direct deps.
    state.per_importer_direct_deps.entry(importer_id.to_string()).or_default();
    Ok(())
}
/// The lockfile's metadata and snapshot for a hoister reference. `None`
/// for a link / external placeholder the wrapper strips, which the
/// walker skips.
pub(super) struct ResolvedReference<'l> {
    pkg_key: PackageKey,
    metadata: &'l pnpm_lockfile::PackageMetadata,
    snapshot: Option<&'l pnpm_lockfile::SnapshotEntry>,
}
pub(super) fn resolve_reference<'l>(
    state: &WalkState<'l>,
    reference: &str,
) -> Result<Option<ResolvedReference<'l>>, HoistedDepGraphError> {
    // A `link:<root>/...` placeholder the hoister kept next to its package;
    // `link_hoisted_package_root_links` creates the link.
    if reference.starts_with("link:") {
        return Ok(None);
    }
    let pkg_key: PackageKey = match reference.parse() {
        Ok(key) => key,
        Err(source) => {
            return Err(HoistedDepGraphError::BadReference {
                reference: reference.to_string(),
                source,
            });
        }
    };
    let Some(metadata) = lookup_package_metadata(state.lockfile, &pkg_key) else {
        return Ok(None);
    };
    let snapshot = state.lockfile.snapshots
        .as_ref()
        .and_then(|snapshots| snapshots.get(&pkg_key));
    Ok(Some(ResolvedReference { pkg_key, metadata, snapshot }))
}
pub(super) fn graph_node(
    dep: &RcByPtr<HoisterResult>,
    reference: String,
    resolved: &ResolvedReference<'_>,
    present: bool,
    dir: PathBuf,
    modules: PathBuf,
) -> DependenciesGraphNode {
    DependenciesGraphNode {
        package: crate::HoistedPackageMetadata {
            dep_path: DepPath::from(reference),
            pkg_id_with_patch_hash: PkgIdWithPatchHash::from(
                get_pkg_id_with_patch_hash(&resolved.pkg_key.to_string()).to_string(),
            ),
            name: resolved.pkg_key.name.to_string(),
            version: resolved.pkg_key.suffix.version().to_string(),
            has_bin: resolved.metadata.has_bin.unwrap_or(false),
            has_bundled_dependencies: resolved.metadata.bundled_dependencies.is_some(),
            patch: None,
            resolution: resolved.metadata.resolution.clone(),
        },
        alias: Some(dep.0.name.clone()),
        // `pkgIdWithPatchHash` strips peer-graph hashes but keeps
        // `(patch_hash=...)`.
        dir,
        modules,
        optional: resolved.snapshot.is_some_and(|snapshot| snapshot.optional),
        optional_dependencies: resolved.snapshot
            .and_then(|snap| snap.optional_dependencies.as_ref())
            .map(|map| {
                map.keys()
                    .map(std::string::ToString::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        present,
        children: BTreeMap::new(),
    }
}
/// Compute the `children: alias → dir` map for a node: look up
/// every direct (and optional, with `include` always on here) dep
/// of the snapshot, resolve it to its snapshot key via
/// `SnapshotDepRef::resolve`, and take the first recorded
/// location.
pub(super) fn compute_children(
    snapshot: Option<&pnpm_lockfile::SnapshotEntry>,
    pkg_locations: &PackageLocations,
) -> BTreeMap<String, PathBuf> {
    let mut children: BTreeMap<String, PathBuf> = BTreeMap::new();
    let Some(snapshot) = snapshot else { return children };

    let dep_iter = snapshot.dependencies
        .iter()
        .flatten()
        .chain(snapshot.optional_dependencies.iter().flatten());
    for (alias_name, dep_ref) in dep_iter {
        // `link:` deps return `None` here; they live outside the
        // virtual store and don't show up in `pkg_locations`.
        let Some(child_key) = dep_ref.resolve(alias_name) else {
            continue;
        };
        if let Some(first) = pkg_locations.first(&child_key) {
            children.insert(alias_name.to_string(), first.clone());
        }
    }
    children
}

/// The hoister lists the snapshot keys a directory serves, its own first.
/// The rest are peer variants it deduplicated into this copy, so an edge
/// declared against one of them resolves here.
fn record_served_variants(state: &mut WalkState<'_>, node: &HoisterResult, dir: &Path) {
    let references = node.references.borrow();
    for reference in references.iter().skip(1) {
        if let Ok(pkg_key) = reference.parse::<PackageKey>() {
            state.package_locations.record_served(pkg_key, dir.to_path_buf());
        }
    }
}

fn record_package_location(state: &mut WalkState<'_>, pkg_key: &PackageKey, dir: &Path) {
    state.package_locations.record(pkg_key, dir);
}
