use super::{
    GLOBAL_VIRTUAL_STORE_LAYOUT_VERSION,
    gvs_version_segment,
    is_local_directory,
};
use crate::{
    AllowBuildPolicy,
    SideEffectsCacheKey,
    install_frozen_lockfile::find_own_runtime_node_major,
};
use indexmap::IndexMap;
use pnpm_deps_path::get_pkg_id_with_patch_hash;
use pnpm_graph_hasher::{
    DepsGraphNode,
    DepsStateCache,
    calc_graph_node_hash,
    engine_name,
    format_global_virtual_store_path,
};
use pnpm_lockfile::{
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    PkgIdWithPatchHash,
    PlatformSelector,
    SnapshotEntry,
    select_platform_variant,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::Path,
};

/// Build the dependency graph from the lockfile's `snapshots` /
/// `packages` sections. Every entry in `snapshots` becomes a node whose
/// `full_pkg_id` is `<pkg_id_with_patch_hash>:<integrity>` (for tarball
/// / registry resolutions) and whose `children` are the
/// alias→snapshot-key edges pulled from the snapshot's combined
/// `dependencies` + `optionalDependencies`.
///
/// Resolved `link:` targets become leaf nodes whose identity is the
/// absolute target path. Modeling them as children makes the target
/// participate in every ancestor's recursive hash while keeping slots
/// shared between projects that resolve the link to the same directory.
///
/// A local directory node's identity includes the lockfile directory;
/// see [`local_directory_id`].
pub(super) fn lockfile_to_dep_graph(
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    packages: Option<&HashMap<PackageKey, PackageMetadata>>,
    lockfile_dir: Option<&Path>,
    platform: &PlatformSelector,
) -> HashMap<String, DepsGraphNode<String>> {
    let mut graph = HashMap::with_capacity(snapshots.len());
    let mut link_target_nodes = HashSet::new();
    for (snapshot_key, snapshot) in snapshots {
        let children = crate::deps_graph::build_children_with(snapshot, |alias, dep_ref| {
            child_graph_key(alias, dep_ref, lockfile_dir)
        });
        link_target_nodes.extend(
            children
                .values()
                .filter(|child_key| child_key.starts_with("link:"))
                .cloned(),
        );
        graph.insert(
            snapshot_key.to_string(),
            DepsGraphNode {
                full_pkg_id: node_id(snapshot_key, packages, lockfile_dir, platform),
                children,
            },
        );
    }
    for link_target_node in link_target_nodes {
        graph.insert(
            link_target_node.clone(),
            DepsGraphNode { full_pkg_id: link_target_node, children: IndexMap::default() },
        );
    }
    graph
}
fn node_id(
    snapshot_key: &PackageKey,
    packages: Option<&HashMap<PackageKey, PackageMetadata>>,
    lockfile_dir: Option<&Path>,
    platform: &PlatformSelector,
) -> String {
    let mut full_pkg_id = full_pkg_id_of(snapshot_key, packages, platform);
    let metadata_key = snapshot_key.without_peer();
    let metadata = packages.and_then(|packages| packages.get(&metadata_key));
    // Slot shims embed paths. Give their physical-root format its own identity
    // so a warm install cannot reuse a shim that still names an old checkout.
    if packages.is_none()
        || metadata.is_some_and(|meta| {
            crate::link_bins::may_have_bin(meta) || meta.bundled_dependencies.is_some()
        })
    {
        full_pkg_id = format!("physical-bin-shim:{full_pkg_id}");
    }
    // A Python tool's environment is made for the Python release series
    // its entry records, which its wheels do not always name.
    if let Some(python) = metadata.and_then(python_series) {
        full_pkg_id = format!("{full_pkg_id}:python-{python}");
    }
    match lockfile_dir {
        Some(lockfile_dir) if is_local_directory(metadata, &metadata_key.suffix) => {
            local_directory_id(&full_pkg_id, lockfile_dir)
        }
        _ => full_pkg_id,
    }
}
/// The Python release series the entry of a Python tool records.
fn python_series(metadata: &PackageMetadata) -> Option<&String> {
    metadata.resolution.pypi_wheels()?;
    metadata.engines.as_ref()?.get(pnpm_pypi_tool::PYTHON_ENGINE)
}
/// The identity of a snapshot taken from a local directory.
///
/// A directory resolution has no integrity. It is a path relative to
/// the lockfile, so `file:dep` names a different directory in every
/// project that depends on a directory of that name. The lockfile
/// directory tells them apart, and every dependent hashes it through
/// its children, so neither the snapshot nor a package linking to it
/// shares a slot with another project.
///
/// The path is converted the way [`GvsHasher`]'s `project_scope` is. It
/// is length-prefixed because both it and the package ID may hold a `:`.
fn local_directory_id(full_pkg_id: &str, lockfile_dir: &Path) -> String {
    let lockfile_dir = lockfile_dir.to_string_lossy();
    format!("{}:{lockfile_dir}:{full_pkg_id}", lockfile_dir.len())
}
pub(super) fn child_graph_key(
    alias: &pnpm_lockfile::PkgName,
    dep_ref: &pnpm_lockfile::SnapshotDepRef,
    lockfile_dir: Option<&Path>,
) -> Option<String> {
    if let Some(snapshot_key) = dep_ref.resolve(alias) {
        return Some(snapshot_key.to_string());
    }
    // A link into the package itself is covered by the package's own
    // integrity, and a path under the project would tie the hash to it.
    if dep_ref.package_root_link_target().is_some() {
        return None;
    }
    let link_target = dep_ref.as_link_target()?;
    let resolved = pnpm_fs::lexical_normalize(&lockfile_dir?.join(link_target));
    Some(format!("link:{}", resolved.to_string_lossy()))
}
pub(super) fn full_pkg_id_of(
    snapshot_key: &PackageKey,
    packages: Option<&HashMap<PackageKey, PackageMetadata>>,
    platform: &PlatformSelector,
) -> String {
    let pkg_id_with_patch_hash =
        PkgIdWithPatchHash::from(get_pkg_id_with_patch_hash(&snapshot_key.to_string()).to_string());
    let resolution = packages
        .and_then(|packages| packages.get(&snapshot_key.without_peer()))
        .map(|meta| &meta.resolution);
    create_full_pkg_id(&pkg_id_with_patch_hash, resolution, platform)
}
/// Length-prefixed so two adjacent fields cannot be confused with one
/// longer field carrying the same bytes.
pub(super) fn write_field(hasher: &mut sha2::Sha256, value: &str) {
    use sha2::Digest as _;
    hasher.update((value.len() as u64).to_le_bytes());
    hasher.update(value.as_bytes());
}
/// Hashes every snapshot's global-virtual-store slot suffix over one dep
/// graph, gating set and memo for the whole lockfile.
pub(super) struct GvsHasher<'h> {
    graph: HashMap<String, DepsGraphNode<String>>,
    /// The engine-agnostic gating set. `None` disables gating so every
    /// snapshot still hashes with its engine string.
    build_required_dep_paths: Option<HashSet<String>>,
    cache: DepsStateCache<String>,
    /// One conversion for the whole lockfile: the same string scopes
    /// every snapshot in `uncached_builds`.
    ///
    /// Lossy on purpose: the TypeScript CLI hashes the same slot from a
    /// JS string, and Node decodes a path as UTF-8 with replacement, so
    /// this is the identical input. Hashing the raw bytes instead would
    /// give the two stacks different slots for the same project.
    project_scope: Option<std::borrow::Cow<'h, str>>,
    /// The snapshots `sideEffectsCache.exclude` names, and every snapshot
    /// that depends on one. An excluded build must not reach another
    /// project, so each takes the project's own slot, and so does a
    /// dependent, whose slot links to it.
    uncached_builds: HashSet<String>,
    /// See [`BuildGating::runs_builds`].
    runs_builds: bool,
    target: BuildTarget<'h>,
    packages: Option<&'h HashMap<PackageKey, PackageMetadata>>,
}
/// What a built snapshot's slot is built for.
#[derive(Clone, Copy)]
struct BuildTarget<'h> {
    /// The install-wide engine, which a snapshot's own `node@runtime:` pin
    /// replaces.
    engine: Option<&'h str>,
    cache_key: &'h SideEffectsCacheKey,
}
/// Which snapshots an install builds, for the slot hash.
#[derive(Clone, Copy)]
pub struct BuildGating<'p> {
    /// `None` gates nothing: every snapshot hashes with the engine.
    pub policy: Option<&'p AllowBuildPolicy>,
    /// `false` under `ignoreScripts`, whose install builds nothing, so
    /// every snapshot takes the slot of its unbuilt package.
    pub runs_builds: bool,
    /// What the project's `sideEffectsCache.key` adds to the slot of a
    /// snapshot that hashes its engine. Under
    /// [`SideEffectsCacheKey::exclude_node_version`] a snapshot's own
    /// `node@runtime:` pin does not replace the engine either.
    pub cache_key: &'p SideEffectsCacheKey,
}

impl<'p> BuildGating<'p> {
    /// The gating of an install under `config`.
    pub(super) fn of(
        config: &pnpm_config::Config,
        policy: Option<&'p AllowBuildPolicy>,
        cache_key: &'p SideEffectsCacheKey,
    ) -> Self {
        BuildGating { policy, runs_builds: !config.ignore_scripts, cache_key }
    }
}

impl<'h> GvsHasher<'h> {
    pub(super) fn new(
        snapshots: &HashMap<PackageKey, SnapshotEntry>,
        packages: Option<&'h HashMap<PackageKey, PackageMetadata>>,
        engine: Option<&'h str>,
        gating: BuildGating<'h>,
        lockfile_dir: Option<&'h Path>,
        platform: &PlatformSelector,
    ) -> Self {
        let graph = lockfile_to_dep_graph(snapshots, packages, lockfile_dir, platform);
        let allow_build_policy = gating.policy;
        let build_required_dep_paths =
            allow_build_policy.map(|policy| engine_gating_dep_paths(policy, snapshots, &graph));
        let uncached_builds = allow_build_policy
            .map(|policy| uncached_build_dep_paths(policy, snapshots, &graph))
            .unwrap_or_default();
        Self {
            graph,
            build_required_dep_paths,
            cache: HashMap::new(),
            project_scope: lockfile_dir.map(|dir| dir.to_string_lossy()),
            uncached_builds,
            runs_builds: gating.runs_builds,
            target: BuildTarget { engine, cache_key: gating.cache_key },
            packages,
        }
    }

    /// Per-snapshot engine resolution: a snapshot that declares its own
    /// `engines.runtime` carries the desugared
    /// `dependencies.node: 'runtime:<version>'` pin, which has to drive
    /// the engine portion of *its* hash rather than the install-wide
    /// fallback. Precedence: own pin first, install-wide fallback
    /// second. Default host platform / arch (`None`, `None`) matches
    /// whatever the caller used to format the fallback `engine` so the
    /// two strings remain comparable across snapshots in one install.
    pub(super) fn suffixes(
        &mut self,
        snapshots: &HashMap<PackageKey, SnapshotEntry>,
    ) -> HashMap<PackageKey, String> {
        let mut gvs_suffixes = HashMap::with_capacity(snapshots.len());
        for (snapshot_key, snapshot) in snapshots {
            gvs_suffixes.insert(snapshot_key.clone(), self.suffix(snapshot_key, snapshot));
        }
        gvs_suffixes
    }

    /// Digest of everything [`Self::suffixes`] would read, so a cached
    /// map can be filed under it.
    ///
    /// Taken from the dep graph this hasher already built, plus the
    /// per-snapshot values `suffix` reads that the graph does not
    /// carry. Hashing the graph rather than the lockfile it came from
    /// is what keeps this honest: the suffixes and the key are then two
    /// functions of the same values, and no re-read can put them out of
    /// step.
    ///
    /// Cheap next to what it guards. On a 1355-node lockfile the graph
    /// build is ~2 ms and the suffix loop it lets us skip is ~8 ms.
    pub(super) fn fingerprint(&self, snapshots: &HashMap<PackageKey, SnapshotEntry>) -> String {
        use sha2::Digest as _;
        let mut hasher = sha2::Sha256::new();
        hasher.update([GLOBAL_VIRTUAL_STORE_LAYOUT_VERSION]);
        // `None` and `Some("")` are different payloads downstream, so
        // they must not collapse here.
        match self.target.engine {
            Some(engine) => {
                hasher.update([1_u8]);
                write_field(&mut hasher, engine);
            }
            None => hasher.update([0_u8]),
        }
        // Written only when set, so a project without one keeps the
        // fingerprints of its cached layouts.
        if let Some(env_hash) = self.target.cache_key.env_hash() {
            write_field(&mut hasher, &format!("env={env_hash}"));
        }
        write_field(&mut hasher, self.project_scope.as_deref().unwrap_or(""));
        self.write_gating_set(&mut hasher);
        hasher.update([u8::from(self.runs_builds)]);
        write_sorted(&mut hasher, &self.uncached_builds);
        self.write_graph(&mut hasher);
        self.write_snapshot_extras(&mut hasher, snapshots);
        format!("{:x}", hasher.finalize())
    }

    /// The set that decides which snapshots carry the engine string.
    ///
    /// Tagged, because `None` is not an empty set: `calc_graph_node_hash`
    /// reads `None` as "gating off" and puts the engine in every
    /// snapshot's hash, while an empty set puts it in none.
    fn write_gating_set(&self, hasher: &mut sha2::Sha256) {
        use sha2::Digest as _;
        let Some(paths) = self.build_required_dep_paths.as_ref() else {
            return hasher.update([0_u8]);
        };
        hasher.update([1_u8]);
        write_sorted(hasher, paths);
    }

    /// The dep graph, in an order a `HashMap` cannot vary.
    fn write_graph(&self, hasher: &mut sha2::Sha256) {
        use sha2::Digest as _;
        let mut node_keys: Vec<&String> = self.graph.keys().collect();
        node_keys.sort_unstable();
        hasher.update((node_keys.len() as u64).to_le_bytes());
        for node_key in node_keys {
            let node = &self.graph[node_key];
            write_field(hasher, node_key);
            write_field(hasher, &node.full_pkg_id);
            hasher.update((node.children.len() as u64).to_le_bytes());
            for (alias, child_key) in &node.children {
                write_field(hasher, alias);
                write_field(hasher, child_key);
            }
        }
    }

    /// What [`Self::suffix`] reads that the graph does not carry: a
    /// snapshot's own `engines.runtime` pin, and the version segment
    /// its metadata contributes.
    fn write_snapshot_extras(
        &self,
        hasher: &mut sha2::Sha256,
        snapshots: &HashMap<PackageKey, SnapshotEntry>,
    ) {
        for (snapshot_key, snapshot) in crate::deps_graph::in_lockfile_order(snapshots) {
            let metadata_key = snapshot_key.without_peer();
            let metadata = self.packages.and_then(|packages| packages.get(&metadata_key));
            write_field(hasher, &snapshot_key.to_string());
            write_field(hasher, &self.own_engine(snapshot).unwrap_or_default());
            write_field(hasher, &gvs_version_segment(metadata, &metadata_key.suffix));
        }
    }

    /// The engine a snapshot's own `node@runtime:` pin implies.
    fn own_engine(&self, snapshot: &SnapshotEntry) -> Option<String> {
        if self.target.cache_key.exclude_node_version {
            return None;
        }
        find_own_runtime_node_major(snapshot).map(|major| engine_name(major, None, None))
    }

    fn suffix(&mut self, snapshot_key: &PackageKey, snapshot: &SnapshotEntry) -> String {
        let own_engine = self.own_engine(snapshot);
        let metadata_key = snapshot_key.without_peer();
        let metadata = self.packages.and_then(|packages| packages.get(&metadata_key));
        let dep_path = snapshot_key.to_string();
        let project_scope = self.project_scope
            .as_deref()
            .filter(|_| self.uncached_builds.contains(&dep_path));
        let hex_digest = calc_graph_node_hash(
            &self.graph,
            &mut self.cache,
            &dep_path,
            own_engine.as_deref().or(self.target.engine),
            pnpm_graph_hasher::BuildRequired {
                dep_paths: self.build_required_dep_paths.as_ref(),
                builds_run: self.runs_builds,
                env_hash: self.target.cache_key.env_hash(),
            },
            project_scope,
        );
        format_global_virtual_store_path(
            &metadata_key.name.to_string(),
            &gvs_version_segment(metadata, &metadata_key.suffix),
            &hex_digest,
        )
    }
}
/// The dep paths of the snapshots whose build `sideEffectsCache.exclude`
/// keeps out of every cache, and of their transitive dependents.
fn uncached_build_dep_paths(
    policy: &AllowBuildPolicy,
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    graph: &HashMap<String, DepsGraphNode<String>>,
) -> HashSet<String> {
    let excluded = snapshots
        .keys()
        .filter(|snapshot_key| !policy.caches_build(snapshot_key))
        .map(ToString::to_string)
        .collect();
    pnpm_graph_hasher::build_required_dep_paths(graph, &excluded)
}

/// Hash a set in an order a `HashSet` cannot vary.
fn write_sorted(hasher: &mut sha2::Sha256, paths: &HashSet<String>) {
    let mut sorted: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .collect();
    sorted.sort_unstable();
    write_field(hasher, &sorted.join("\u{0}"));
}

pub(super) fn engine_gating_dep_paths(
    policy: &AllowBuildPolicy,
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    graph: &HashMap<String, DepsGraphNode<String>>,
) -> HashSet<String> {
    let built_dep_paths = snapshots
        .keys()
        .filter(|key| {
            policy
                .check(&key.without_peer().to_string())
                .unwrap_or(false)
        })
        .map(ToString::to_string)
        .collect();
    pnpm_graph_hasher::build_required_dep_paths(graph, &built_dep_paths)
}
/// A `variations` resolution is identified by the archive `platform`
/// selects, so projects that select different archives of one version
/// get different slots.
pub(super) fn create_full_pkg_id(
    pkg_id_with_patch_hash: &PkgIdWithPatchHash,
    resolution: Option<&LockfileResolution>,
    platform: &PlatformSelector,
) -> String {
    // A Python tool's commands name its environment by path, and the
    // environment depends on the machine. A warm slot is linked without
    // installing the environment again.
    if let Some(wheels) = resolution.filter(|resolution| resolution.pypi_wheels().is_some()) {
        let build_inputs =
            pnpm_pypi_tool::builder().map(|builder| builder.build_inputs()).unwrap_or_default();
        let pkg_id = crate::deps_graph::full_pkg_id_without_builtin_integrity(
            pkg_id_with_patch_hash.as_str(),
            wheels,
        );
        return format!("{pkg_id}:{build_inputs}");
    }
    let resolution = match resolution {
        Some(LockfileResolution::Variations(variations)) => {
            select_platform_variant(&variations.variants, platform)
                .map(|variant| &variant.resolution)
                .or(resolution)
        }
        resolution => resolution,
    };
    // A binary's download does not say how it is unpacked or which of its
    // files are the commands, and both decide what the slot holds.
    if let Some(LockfileResolution::Binary(binary)) = resolution {
        let layout = serde_json::json!([binary.archive, binary.prefix, binary.bin]);
        return format!("{pkg_id_with_patch_hash}:{}:{layout}", binary.integrity);
    }
    // A crate tool's build depends on more than its archive, and a warm slot
    // is linked without building it again.
    if let Some(LockfileResolution::Crate(crate_tool)) = resolution {
        let build_inputs =
            pnpm_crate_tool::builder().map(|builder| builder.build_inputs()).unwrap_or_default();
        return format!("{pkg_id_with_patch_hash}:{}:{build_inputs}", crate_tool.integrity);
    }
    if let Some(integrity) = resolution.and_then(LockfileResolution::integrity) {
        return format!("{pkg_id_with_patch_hash}:{integrity}");
    }
    match resolution {
        // A custom fetcher's bytes can change under the same package id,
        // so the slot has to be named after what identifies them.
        Some(resolution @ LockfileResolution::Custom(_)) => {
            crate::deps_graph::full_pkg_id_without_builtin_integrity(
                pkg_id_with_patch_hash.as_str(),
                resolution,
            )
        }
        _ => pkg_id_with_patch_hash.to_string(),
    }
}
