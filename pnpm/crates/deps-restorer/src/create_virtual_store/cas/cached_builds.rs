use super::{
    super::CreateVirtualStoreOutput,
    immutable_download,
    retain_dependency_closure,
};
use pnpm_lockfile::{
    PackageKey,
    SnapshotEntry,
};
use std::collections::HashMap;

struct CachedBuildInputs<'a> {
    selected: &'a mut HashMap<PackageKey, SnapshotEntry>,
    snapshots: Option<&'a HashMap<PackageKey, SnapshotEntry>>,
    packages: Option<&'a HashMap<PackageKey, pnpm_lockfile::PackageMetadata>>,
    fetched: &'a CreateVirtualStoreOutput,
    config: &'a pnpm_config::Config,
    allow_build_policy: &'a crate::AllowBuildPolicy,
    layout: &'a crate::VirtualStoreLayout,
    supported_architectures: Option<&'a pnpm_package_is_installable::SupportedArchitectures>,
}

impl CachedBuildInputs<'_> {
    fn retain(mut self) -> HashMap<PackageKey, String> {
        let Some(snapshots) = self.snapshots else { return HashMap::new() };
        let Some(packages) = self.packages else { return HashMap::new() };
        if !self.config.side_effects_cache_read()
            && self.config.remote_side_effects_cache.is_none()
        {
            return HashMap::new();
        }
        let roots = self.fetched.requires_build_by_snapshot
            .iter()
            .filter(|(_, requires_build)| **requires_build)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        if !roots
            .iter()
            .any(|key| self.fetched.side_effects.maps.contains_key(key))
        {
            return HashMap::new();
        }
        let platform = crate::runtime_platform_selector(self.supported_architectures);
        let graph = crate::build_deps_subgraph(snapshots, packages, (roots, &platform));
        let mut deps_state_cache = pnpm_graph_hasher::DepsStateCache::new();
        self.fetched.requires_build_by_snapshot
            .iter()
            .filter(|(_, requires_build)| **requires_build)
            .filter_map(|(key, _)| {
                self.cache_key(&graph, &mut deps_state_cache, key)
                    .map(|cache_key| (key.clone(), cache_key))
            })
            .collect()
    }

    fn cache_key(
        &mut self,
        graph: &HashMap<PackageKey, pnpm_graph_hasher::DepsGraphNode<PackageKey>>,
        deps_state_cache: &mut pnpm_graph_hasher::DepsStateCache<PackageKey>,
        key: &PackageKey,
    ) -> Option<String> {
        if self.selected.contains_key(key) || !self.allow_build_policy.caches_build(key) {
            return None;
        }
        let snapshots = self.snapshots?;
        if immutable_download(self.fetched.cas_paths_by_pkg_id.as_ref()?, key).is_none() {
            retain_dependency_closure(self.selected, snapshots, vec![key.clone()]);
            return None;
        }
        let overlays = self.fetched.side_effects.maps.get(key)?;
        let should_run_scripts = !self.config.ignore_scripts
            && self.allow_build_policy
                .check(&key.without_peer().to_string())
                .unwrap_or(false);
        let cache_key = pnpm_graph_hasher::calc_dep_state(
            graph,
            deps_state_cache,
            key,
            &pnpm_graph_hasher::CalcDepStateOptions {
                engine_name: self.layout.engine_name()?,
                patch_file_hash: None,
                include_dep_graph_hash: should_run_scripts,
                env_hash: self.layout.env_hash(),
            },
        );
        let overlay = overlays.get(&cache_key)?;
        if !overlay.symlinks.is_empty()
            || overlay.files
                .keys()
                .any(|path| path.ends_with(".node"))
        {
            retain_dependency_closure(self.selected, snapshots, vec![key.clone()]);
            return None;
        }
        Some(cache_key)
    }
}

pub(super) fn retain(
    selected: &mut HashMap<PackageKey, SnapshotEntry>,
    snapshots: Option<&HashMap<PackageKey, SnapshotEntry>>,
    packages: Option<&HashMap<PackageKey, pnpm_lockfile::PackageMetadata>>,
    fetched: &CreateVirtualStoreOutput,
    context: &crate::InstallContext<'_>,
    supported_architectures: Option<&pnpm_package_is_installable::SupportedArchitectures>,
) -> HashMap<PackageKey, String> {
    CachedBuildInputs {
        selected,
        snapshots,
        packages,
        fetched,
        config: context.config,
        allow_build_policy: context.allow_build_policy,
        layout: context.linker.layout,
        supported_architectures,
    }
    .retain()
}
