use super::super::{
    dep_types::detect_dep_types,
    pkg_info::PkgInfoEnv,
};
use miette::Context;
use pnpm_fs::lexical_normalize;
use pnpm_lockfile::{
    Lockfile,
    RegistryOptions,
    WantedLockfileSelection,
};
use pnpm_modules_yaml::{
    Host,
    Modules,
    read_modules_manifest,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// The lockfiles and modules-manifest state one tree build runs
/// against. Owns the loaded lockfiles; [`LoadedState::env`] borrows them.
pub struct LoadedState {
    pub modules_dir: PathBuf,
    /// The configured modules directory relative to the lockfile
    /// directory, e.g. `node_modules` or `www/modules`.
    pub relative_modules_dir: PathBuf,
    pub modules: Option<Modules>,
    pub current_lockfile: Option<Lockfile>,
    pub wanted_lockfile: Option<Lockfile>,
    pub check_wanted_lockfile_only: bool,
}

impl LoadedState {
    pub fn load(
        lockfile_dir: &Path,
        modules_dir_opt: Option<&Path>,
        check_wanted_lockfile_only: bool,
    ) -> miette::Result<LoadedState> {
        Self::load_with_selection(
            lockfile_dir,
            modules_dir_opt,
            check_wanted_lockfile_only,
            &WantedLockfileSelection::default(),
        )
    }

    /// [`Self::load`] reading the wanted lockfile that `selection` names.
    ///
    /// `selection` applies only when the tree is built from the wanted
    /// lockfile, so a broken branch lockfile does not fail the inspection of
    /// an installed graph.
    pub fn load_with_selection(
        lockfile_dir: &Path,
        modules_dir_opt: Option<&Path>,
        check_wanted_lockfile_only: bool,
        selection: &WantedLockfileSelection,
    ) -> miette::Result<LoadedState> {
        let modules_dir_raw = match modules_dir_opt {
            Some(dir) if dir.is_absolute() => dir.to_path_buf(),
            Some(dir) => lockfile_dir.join(dir),
            None => lockfile_dir.join("node_modules"),
        };
        let relative_modules_dir = modules_dir_raw
            .strip_prefix(lockfile_dir)
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| {
                modules_dir_raw
                    .file_name()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("node_modules"))
            });
        let modules_dir = pnpm_fs::realpath_missing(&modules_dir_raw)
            .unwrap_or_else(|_| lexical_normalize(&modules_dir_raw));
        let modules =
            read_modules_manifest::<Host>(&modules_dir).wrap_err("read the modules manifest")?;
        let current_lockfile =
            Lockfile::load_current_from_install_state_dir(&modules_dir.join(".pnpm"))
                .wrap_err("load the current lockfile")?;
        let wanted_lockfile = if !check_wanted_lockfile_only && current_lockfile.is_some() {
            Lockfile::load_wanted_from_dir(lockfile_dir)
        } else {
            Lockfile::load_wanted(lockfile_dir, selection)
        }
        .wrap_err("load the wanted lockfile")?;
        Ok(LoadedState {
            modules_dir,
            relative_modules_dir,
            modules,
            current_lockfile,
            wanted_lockfile,
            check_wanted_lockfile_only,
        })
    }

    /// The lockfile the tree is built from: the wanted lockfile under
    /// `--lockfile-only`, otherwise the current lockfile with the
    /// wanted one as fallback.
    #[must_use]
    pub fn lockfile_to_use(&self) -> Option<&Lockfile> {
        if self.check_wanted_lockfile_only {
            self.wanted_lockfile.as_ref()
        } else {
            self.current_lockfile.as_ref().or(self.wanted_lockfile.as_ref())
        }
    }

    /// [`Self::env`] with every setting read from `config`.
    #[must_use]
    pub fn env_for_config<'a>(
        &'a self,
        lockfile_dir: &Path,
        config: &pnpm_config::Config,
    ) -> Option<PkgInfoEnv<'a>> {
        let mut env = self.env_with_node_linker(
            lockfile_dir,
            usize::try_from(config.virtual_store_dir_max_length).unwrap_or(usize::MAX),
            &config.resolved_registries(),
            config.registry_options_by_url.clone(),
            config.peer_edge_options(),
            config.node_linker,
        )?;
        env.layout.store_dir.get_or_insert_with(|| config.store_dir.root().to_path_buf());
        Some(env)
    }

    #[must_use]
    pub fn env<'a>(
        &'a self,
        lockfile_dir: &Path,
        virtual_store_dir_max_length: usize,
        registries_by_scope: &BTreeMap<String, String>,
        registry_options_by_url: BTreeMap<String, RegistryOptions>,
        peer_edges: pnpm_lockfile::PeerEdgeOptions,
    ) -> Option<PkgInfoEnv<'a>> {
        self.env_with_node_linker(
            lockfile_dir,
            virtual_store_dir_max_length,
            registries_by_scope,
            registry_options_by_url,
            peer_edges,
            pnpm_config::NodeLinker::Isolated,
        )
    }

    #[must_use]
    pub fn env_with_node_linker<'a>(
        &'a self,
        lockfile_dir: &Path,
        virtual_store_dir_max_length: usize,
        registries_by_scope: &BTreeMap<String, String>,
        registry_options_by_url: BTreeMap<String, RegistryOptions>,
        peer_edges: pnpm_lockfile::PeerEdgeOptions,
        node_linker: pnpm_config::NodeLinker,
    ) -> Option<PkgInfoEnv<'a>> {
        let lockfile = self.lockfile_to_use()?;
        let registries: HashMap<String, String> = registries_by_scope
            .iter()
            .map(|(scope, registry)| (scope.clone(), registry.clone()))
            .collect();
        Some(PkgInfoEnv {
            registries,
            registry_options_by_url,
            skipped: self.modules
                .as_ref()
                .map(|modules| {
                    modules.skipped
                        .iter()
                        .cloned()
                        .collect::<HashSet<_>>()
                })
                .unwrap_or_default(),
            current_lockfile: lockfile,
            wanted_lockfile: self.wanted_lockfile.as_ref(),
            dep_types: detect_dep_types(
                lockfile,
                &pnpm_lockfile::PeerSatisfactionEdges::of_lockfile(lockfile, peer_edges),
            ),
            layout: self.layout(lockfile_dir, virtual_store_dir_max_length, node_linker),
        })
    }

    fn layout(
        &self,
        lockfile_dir: &Path,
        virtual_store_dir_max_length: usize,
        node_linker: pnpm_config::NodeLinker,
    ) -> crate::pkg_info::InspectionLayout {
        let modules_linker = self.modules.as_ref().and_then(|modules| modules.node_linker);
        let is_hoisted = match modules_linker {
            Some(linker) => linker == pnpm_modules_yaml::NodeLinker::Hoisted,
            None => node_linker == pnpm_config::NodeLinker::Hoisted,
        };
        crate::pkg_info::InspectionLayout {
            lockfile_dir: lockfile_dir.to_path_buf(),
            modules_dir: self.modules_dir.clone(),
            relative_modules_dir: self.relative_modules_dir.clone(),
            virtual_store_dir: resolve_virtual_store_dir(self.modules.as_ref(), &self.modules_dir),
            virtual_store_dir_max_length: self.modules
                .as_ref()
                .map_or(virtual_store_dir_max_length, |modules| {
                    usize::try_from(modules.virtual_store_dir_max_length).unwrap_or(usize::MAX)
                }),
            store_dir: self.modules
                .as_ref()
                .map(|modules| PathBuf::from(&modules.store_dir))
                .filter(|dir| !dir.as_os_str().is_empty()),
            is_hoisted,
            hoisted_dirs: resolve_hoisted_dirs(lockfile_dir, self.modules.as_ref(), is_hoisted),
        }
    }
}

fn resolve_virtual_store_dir(
    modules: Option<&pnpm_modules_yaml::Modules>,
    modules_dir: &Path,
) -> PathBuf {
    match modules {
        Some(mod_yaml) if !mod_yaml.virtual_store_dir.is_empty() => {
            let dir = PathBuf::from(&mod_yaml.virtual_store_dir);
            if dir.is_absolute() { dir } else { modules_dir.join(dir) }
        }
        _ => modules_dir.join(".pnpm"),
    }
}

fn resolve_hoisted_dirs(
    lockfile_dir: &Path,
    modules: Option<&pnpm_modules_yaml::Modules>,
    is_hoisted: bool,
) -> BTreeMap<String, Vec<PathBuf>> {
    if !is_hoisted {
        return BTreeMap::new();
    }
    let locations = modules.and_then(|mod_yaml| mod_yaml.hoisted_locations.as_ref());
    crate::pkg_info::collect_hoisted_dirs(lockfile_dir, locations)
}
