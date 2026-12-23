//! Turning a lockfile into the dependency graph the registry audits.

use super::package_version;
use pnpm_lockfile::{
    EnvLockfile,
    ImporterDepVersion,
    Lockfile,
    PackageKey,
    PackageMetadata,
    PeerEdgeGraph,
    PeerEdgeOptions,
    PeerSatisfactionEdges,
    PkgName,
    ResolvedDependencyMap,
    SnapshotEntry,
    SpecifierAndResolution,
};
use std::collections::{
    BTreeMap,
    HashMap,
    HashSet,
};

#[derive(Debug, Default)]
pub(crate) struct AuditIndexRequest {
    pub(crate) request: BTreeMap<String, Vec<String>>,
    pub(crate) total_dependencies: usize,
    pub(crate) dependencies: usize,
    pub(crate) dev_dependencies: usize,
    pub(crate) optional_dependencies: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Include {
    pub(crate) dependencies: bool,
    pub(crate) dev_dependencies: bool,
    pub(crate) optional_dependencies: bool,
    /// How the graph decides which importers provide a peer.
    pub(crate) peer_edges: PeerEdgeOptions,
}

impl Include {
    /// A walk over only some groups leaves out the peer-satisfaction edges.
    pub(crate) fn excludes_a_group(self) -> bool {
        pnpm_modules_yaml::IncludedDependencies {
            dependencies: self.dependencies,
            dev_dependencies: self.dev_dependencies,
            optional_dependencies: self.optional_dependencies,
        }
        .excludes_a_group()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DepKind {
    Prod,
    Dev,
    Optional,
}

#[derive(Debug, Clone)]
pub(crate) struct Edge {
    pub(crate) key: PackageKey,
}

#[derive(Debug)]
pub(crate) struct GraphImporter {
    pub(crate) path_segment: String,
    pub(crate) roots: Vec<(DepKind, Edge)>,
}

#[derive(Debug)]
pub(crate) struct AuditGraph<'a> {
    pub(crate) importers: Vec<GraphImporter>,
    pub(crate) snapshots: &'a HashMap<PackageKey, SnapshotEntry>,
    pub(crate) packages: &'a HashMap<PackageKey, PackageMetadata>,
    /// The peer-satisfaction edges a walk over only some groups leaves out,
    /// and a dependency-type classification always does.
    pub(crate) peer_satisfaction_edges: PeerSatisfactionEdges,
}

impl<'a> AuditGraph<'a> {
    /// See [`PeerEdgeGraph::listed_by_every_importer`].
    pub(crate) fn new(
        importers: Vec<GraphImporter>,
        listed_by_every_importer: HashSet<PackageKey>,
        snapshots: &'a HashMap<PackageKey, SnapshotEntry>,
        packages: &'a HashMap<PackageKey, PackageMetadata>,
    ) -> Self {
        let peer_satisfaction_edges = PeerSatisfactionEdges::of_graph(&PeerEdgeGraph {
            importers: importers
                .iter()
                .map(|importer| {
                    importer.roots
                        .iter()
                        .map(|(_, edge)| edge.key.clone())
                        .collect()
                })
                .collect(),
            listed_by_every_importer,
            snapshots,
            packages,
        });
        Self { importers, snapshots, packages, peer_satisfaction_edges }
    }
}

pub(crate) fn empty_snapshots() -> &'static HashMap<PackageKey, SnapshotEntry> {
    use std::sync::OnceLock;

    static EMPTY: OnceLock<HashMap<PackageKey, SnapshotEntry>> = OnceLock::new();
    EMPTY.get_or_init(HashMap::new)
}

pub(crate) fn empty_packages() -> &'static HashMap<PackageKey, PackageMetadata> {
    use std::sync::OnceLock;

    static EMPTY: OnceLock<HashMap<PackageKey, PackageMetadata>> = OnceLock::new();
    EMPTY.get_or_init(HashMap::new)
}

pub(crate) fn importer_roots(importer: &pnpm_lockfile::ProjectSnapshot) -> Vec<(DepKind, Edge)> {
    let mut roots = Vec::new();
    append_importer_edges(&mut roots, DepKind::Prod, importer.dependencies.as_ref());
    append_importer_edges(&mut roots, DepKind::Dev, importer.dev_dependencies.as_ref());
    append_importer_edges(&mut roots, DepKind::Optional, importer.optional_dependencies.as_ref());
    roots
}

pub(crate) fn append_importer_edges(
    roots: &mut Vec<(DepKind, Edge)>,
    kind: DepKind,
    deps: Option<&ResolvedDependencyMap>,
) {
    let Some(deps) = deps else { return };
    for (name, spec) in deps {
        if let Some(key) = spec.version.resolved_key(name) {
            roots.push((kind, Edge { key }));
        }
    }
}

pub(crate) fn env_roots(deps: &BTreeMap<String, SpecifierAndResolution>) -> Vec<Edge> {
    deps.iter()
        .filter_map(|(name, spec)| {
            let name = name.parse::<PkgName>().ok()?;
            let version = spec.version.parse::<ImporterDepVersion>().ok()?;
            version
                .resolved_key(&name)
                .map(|key| Edge { key })
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DepClass {
    pub(crate) dev_only: bool,
    pub(crate) optional_only: bool,
}

pub(crate) fn classify_graph(
    graph: &AuditGraph<'_>,
    include: Include,
) -> HashMap<PackageKey, DepClass> {
    let dev_include = Include { dependencies: false, optional_dependencies: false, ..include };
    let non_dev_include = Include { dev_dependencies: false, ..include };
    let dev_reachable = walk_reachable(graph, dev_include, include.optional_dependencies);
    let non_dev_reachable = walk_reachable(graph, non_dev_include, include.optional_dependencies);
    let optional_only = collect_optional_only_keys(graph, include);
    dev_reachable
        .union(&non_dev_reachable)
        .cloned()
        .map(|key| {
            let class = DepClass {
                dev_only: dev_reachable.contains(&key) && !non_dev_reachable.contains(&key),
                optional_only: optional_only.contains(&key),
            };
            (key, class)
        })
        .collect()
}

pub(crate) fn collect_optional_only_keys(
    graph: &AuditGraph<'_>,
    include: Include,
) -> HashSet<PackageKey> {
    if !include.optional_dependencies {
        return HashSet::new();
    }
    let with_optional = walk_reachable(graph, include, true);
    let without_optional =
        walk_reachable(graph, Include { optional_dependencies: false, ..include }, false);
    with_optional
        .difference(&without_optional)
        .cloned()
        .collect()
}

pub(crate) fn walk_reachable(
    graph: &AuditGraph<'_>,
    include: Include,
    include_optional_edges: bool,
) -> HashSet<PackageKey> {
    let mut seen = HashSet::new();
    let mut stack =
        selected_root_edges(graph, include).map(|edge| edge.key.clone()).collect::<Vec<_>>();
    while let Some(key) = stack.pop() {
        if !seen.insert(key.clone()) {
            continue;
        }
        stack.extend(
            graph
                .children(
                    &key,
                    Include { optional_dependencies: include_optional_edges, ..include },
                )
                .into_iter()
                .map(|edge| edge.key),
        );
    }
    seen
}

pub(crate) fn selected_root_edges<'a>(
    graph: &'a AuditGraph<'a>,
    include: Include,
) -> impl Iterator<Item = &'a Edge> {
    graph.importers
        .iter()
        .flat_map(move |importer| {
            importer.roots
                .iter()
                .filter(move |(kind, _)| root_included(*kind, include))
                .map(|(_, edge)| edge)
        })
}

pub(crate) fn root_included(kind: DepKind, include: Include) -> bool {
    match kind {
        DepKind::Prod => include.dependencies,
        DepKind::Dev => include.dev_dependencies,
        DepKind::Optional => include.optional_dependencies,
    }
}

pub(crate) fn lockfile_to_audit_request(
    lockfile: &Lockfile,
    env_lockfile: Option<&EnvLockfile>,
    include: Include,
) -> AuditIndexRequest {
    let mut request = AuditRequestBuilder::default();
    let main = AuditGraph::main(lockfile, include.peer_edges);
    request.register_graph(&main, include);
    if let Some(env_lockfile) = env_lockfile {
        let env = AuditGraph::env(env_lockfile);
        request.register_graph(&env, include);
    }
    request.finish()
}

#[derive(Default)]
pub(crate) struct AuditRequestBuilder {
    pub(crate) request: BTreeMap<String, Vec<String>>,
    pub(crate) states_by_name: BTreeMap<String, BTreeMap<String, VersionState>>,
    pub(crate) total_dependencies: usize,
    pub(crate) dependencies: usize,
    pub(crate) dev_dependencies: usize,
    pub(crate) optional_dependencies: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct VersionState {
    pub(crate) dev_only: bool,
    pub(crate) optional_only: bool,
}

pub(crate) fn collect_reachable_keys(
    graph: &AuditGraph<'_>,
    include: Include,
) -> HashSet<PackageKey> {
    let mut seen = HashSet::new();
    let mut stack =
        selected_root_edges(graph, include).map(|edge| edge.key.clone()).collect::<Vec<_>>();
    while let Some(key) = stack.pop() {
        if !seen.insert(key.clone()) {
            continue;
        }
        stack.extend(
            graph
                .children(&key, include)
                .into_iter()
                .map(|edge| edge.key),
        );
    }
    seen
}

impl AuditRequestBuilder {
    pub(crate) fn register_graph(&mut self, graph: &AuditGraph<'_>, include: Include) {
        let classes = classify_graph(graph, include);
        for key in collect_reachable_keys(graph, include) {
            let class = classes
                .get(&key)
                .copied()
                .unwrap_or(DepClass { dev_only: false, optional_only: false });
            self.register_occurrence(&key, graph.packages, class);
        }
    }

    pub(crate) fn register_occurrence(
        &mut self,
        key: &PackageKey,
        packages: &HashMap<PackageKey, PackageMetadata>,
        class: DepClass,
    ) {
        let Some(version) = package_version(key, Some(packages)) else { return };
        let name = key.name.to_string();
        let version_states = self.states_by_name.entry(name.clone()).or_default();
        let Some(state) = version_states.get_mut(&version) else {
            version_states.insert(
                version.clone(),
                VersionState { dev_only: class.dev_only, optional_only: class.optional_only },
            );
            self.request
                .entry(name)
                .or_default()
                .push(version);
            self.count_first_occurrence(class);
            return;
        };
        let was_production = !state.dev_only && !state.optional_only;
        if state.dev_only && !class.dev_only {
            state.dev_only = false;
            self.dev_dependencies -= 1;
        }
        if state.optional_only && !class.optional_only {
            state.optional_only = false;
            self.optional_dependencies -= 1;
        }
        if !was_production && !state.dev_only && !state.optional_only {
            self.dependencies += 1;
        }
    }

    fn count_first_occurrence(&mut self, class: DepClass) {
        self.total_dependencies += 1;
        if class.dev_only {
            self.dev_dependencies += 1;
        }
        if class.optional_only {
            self.optional_dependencies += 1;
        }
        if !class.dev_only && !class.optional_only {
            self.dependencies += 1;
        }
    }

    pub(crate) fn finish(self) -> AuditIndexRequest {
        AuditIndexRequest {
            request: self.request,
            total_dependencies: self.total_dependencies,
            dependencies: self.dependencies,
            dev_dependencies: self.dev_dependencies,
            optional_dependencies: self.optional_dependencies,
        }
    }
}
