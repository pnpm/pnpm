use pnpm_config::{
    Config,
    NodeLinker,
};
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
};
use std::{
    collections::BTreeMap,
    path::Path,
};

/// On-disk probe backing the frozen no-op short-circuit: the
/// short-circuit skips the materialization walk entirely, so it must
/// first prove the tree it would skip is still whole, as pnpm's headless
/// path stats every package dir on every run, which is what repairs a
/// hand-deleted package. Required packages and direct-dependency links are
/// checked; any missing entry falls through to the full
/// frozen path, which re-materializes it (emitting
/// `pnpm:_broken_node_modules`).
///
/// Under a global virtual store the slot paths depend on graph hashes
/// the short-circuit doesn't compute. The slots of runtimes and tools are
/// in the global virtual store in a project-local install too, and are
/// checked there. The hoisted linker has no
/// virtual-store slots. Hoisted packages are probed at their recorded
/// placements, then importer links are checked for both layouts.
pub(crate) fn frozen_tree_intact(
    wanted: &Lockfile,
    modules: &pnpm_modules_yaml::ModulesLayout,
    config: &Config,
    workspace_root: &Path,
    node_linker: NodeLinker,
    supported_architectures: Option<&pnpm_package_is_installable::SupportedArchitectures>,
) -> bool {
    if matches!(node_linker, NodeLinker::Pnp) && !workspace_root.join(crate::PNP_FILENAME).is_file()
    {
        return false;
    }
    let skipped = crate::SkippedSnapshots::from_strings(&modules.skipped);
    if node_linker == NodeLinker::Hoisted
        && !hoisted_packages_present(wanted, config, workspace_root, &skipped)
    {
        return false;
    }
    let probe_slots =
        !matches!(node_linker, NodeLinker::Hoisted) && !config.enable_global_virtual_store;
    let layout = probe_slots.then(|| {
        crate::VirtualStoreLayout::for_architectures(
            config,
            None,
            pnpm_deps_restorer::LockfileGraph::of(wanted),
            None,
            Some(workspace_root),
            supported_architectures,
        )
    });
    if let Some(layout) = &layout
        && let Some(snapshots) = wanted.snapshots.as_ref()
        && (!all_virtual_store_slots_present(snapshots, config, layout, &skipped)
            || !shared_slots_present(snapshots, layout, &skipped))
    {
        return false;
    }
    if !config.symlink {
        return probe_slots;
    }
    let intact = ImporterLinks { modules, config, workspace_root, node_linker };
    intact.all_intact(wanted, &skipped, layout.as_ref())
}

pub(crate) fn hoisted_workspace_packages_present(
    current: &Lockfile,
    config: &Config,
    workspace_root: &Path,
    included: pnpm_modules_yaml::IncludedDependencies,
    projects: &[(std::path::PathBuf, &pnpm_package_manifest::PackageManifest)],
    skipped: &crate::SkippedSnapshots,
) -> bool {
    if !config.hoist_workspace_packages {
        return true;
    }
    let candidates = pnpm_deps_restorer::workspace_packages_for_hoist(workspace_root, projects);
    if candidates.is_empty() {
        return true;
    }
    let private = pnpm_matcher::create_matcher(
        config.hoist_pattern
            .as_deref()
            .unwrap_or(&[]),
    );
    let public = pnpm_matcher::create_matcher(
        config.public_hoist_pattern
            .as_deref()
            .unwrap_or(&[]),
    );
    if private.is_empty() && public.is_empty() {
        return true;
    }
    let claimed_by_dependencies =
        aliases_claimed_by_dependencies(current, config, included, skipped);
    let private_root = config.install_state_dir.join("node_modules");
    candidates
        .iter()
        .all(|(name, (_, project_dir))| {
            let root = if public.matches(name) {
                config.modules_dir.as_path()
            } else if private.matches(name) {
                private_root.as_path()
            } else {
                return true;
            };
            claimed_by_dependencies.contains(&name.to_lowercase())
                || crate::safe_join_modules_dir::safe_join_workspace_modules_dir(root, name)
                    .is_ok_and(|destination| workspace_link_points_to(&destination, project_dir))
        })
}

/// The hoisted linker's `hoist-workspace-packages` links in the root
/// `node_modules`: a project the setting and patterns select has a
/// directory at its name, reached through its own link or the package that
/// holds the name, and a project they do not select is not linked. A name
/// the root project declares as a dependency is its direct-dependency
/// link, which [`frozen_tree_intact`] probes.
pub(crate) fn hoisted_linker_workspace_links_intact(
    current: &Lockfile,
    included: pnpm_modules_yaml::IncludedDependencies,
    config: &Config,
    workspace_root: &Path,
    projects: &[(std::path::PathBuf, &pnpm_package_manifest::PackageManifest)],
) -> bool {
    let candidates = pnpm_deps_restorer::workspace_packages_for_hoist(workspace_root, projects);
    if candidates.is_empty() {
        return true;
    }
    let root_dependencies = root_dependency_aliases(current, included);
    let private = pnpm_matcher::create_matcher(
        config.hoist_pattern
            .as_deref()
            .unwrap_or(&[]),
    );
    let public = pnpm_matcher::create_matcher(
        config.public_hoist_pattern
            .as_deref()
            .unwrap_or(&[]),
    );
    candidates
        .iter()
        .all(|(name, (_, project_dir))| {
            if root_dependencies.contains(name) {
                return true;
            }
            let Ok(destination) = crate::safe_join_modules_dir::safe_join_workspace_modules_dir(
                &config.modules_dir,
                name,
            ) else {
                return true;
            };
            if config.hoist_workspace_packages && (public.matches(name) || private.matches(name)) {
                destination.is_dir()
            } else {
                !workspace_link_points_to(&destination, project_dir)
            }
        })
}

fn root_dependency_aliases(
    lockfile: &Lockfile,
    included: pnpm_modules_yaml::IncludedDependencies,
) -> std::collections::HashSet<String> {
    let groups = pnpm_deps_restorer::selected_groups(included);
    lockfile
        .root_project()
        .into_iter()
        .flat_map(|root| root.dependencies_by_groups(groups.iter().copied()))
        .map(|(alias, _)| alias.to_string())
        .collect()
}

fn workspace_link_points_to(destination: &Path, project_dir: &Path) -> bool {
    let Ok(target) = pnpm_fs::read_symlink_dir(destination) else { return false };
    let target = if target.is_relative() {
        destination
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join(target)
    } else {
        target
    };
    pnpm_fs::lexical_normalize(&target) == pnpm_fs::lexical_normalize(project_dir)
}

/// The aliases the hoist pass gives to a direct dependency, so an equally named
/// workspace project is not expected at a hoist target.
fn aliases_claimed_by_dependencies(
    current: &Lockfile,
    config: &Config,
    included: pnpm_modules_yaml::IncludedDependencies,
    skipped: &crate::SkippedSnapshots,
) -> std::collections::HashSet<String> {
    let Some((snapshots, packages)) = current.snapshots.as_ref().zip(current.packages.as_ref())
    else {
        return std::collections::HashSet::new();
    };
    let graph = pnpm_deps_restorer::build_hoist_graph_with_max_length(
        snapshots,
        packages,
        usize::try_from(config.virtual_store_dir_max_length).unwrap_or(usize::MAX),
    );
    let groups = pnpm_deps_restorer::selected_groups(included);
    pnpm_deps_restorer::build_direct_deps_by_importer(&current.importers, groups)
        .values()
        .flat_map(indexmap::IndexMap::iter)
        .filter(|(_, node_id)| graph.contains_key(*node_id) && !skipped.contains(node_id))
        .map(|(alias, _)| alias)
        .map(|alias| alias.to_lowercase())
        .collect()
}

/// Every required hoisted placement must survive, so a missing nested
/// version cannot silently resolve to a different version at an ancestor.
fn hoisted_packages_present(
    wanted: &Lockfile,
    config: &Config,
    workspace_root: &Path,
    skipped: &crate::SkippedSnapshots,
) -> bool {
    let Some(snapshots) = wanted.snapshots.as_ref() else { return true };
    if snapshots
        .keys()
        .all(|key| skipped.contains(key))
    {
        return true;
    }
    let Ok(Some(modules)) =
        pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(&config.modules_dir)
    else {
        return false;
    };
    let Some(locations) = modules.hoisted_locations else { return false };
    let Some(locations) = hoisted_locations_by_identity(&locations) else { return false };
    let Ok(root) = std::fs::canonicalize(workspace_root) else { return false };
    snapshots
        .keys()
        .filter(|key| !skipped.contains(key))
        .all(|key| {
            locations
                .get(&hoisted_package_identity(key))
                .is_some_and(|dirs| {
                    !dirs.is_empty() && dirs.iter().all(|dir| hoisted_location_present(&root, dir))
                })
        })
}

fn hoisted_locations_by_identity(
    locations: &BTreeMap<String, Vec<String>>,
) -> Option<BTreeMap<String, Vec<&str>>> {
    let mut indexed: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (reference, dirs) in locations {
        let key = reference.parse::<PackageKey>().ok()?;
        indexed
            .entry(hoisted_package_identity(&key))
            .or_default()
            .extend(dirs.iter().map(String::as_str));
    }
    Some(indexed)
}

/// Hoisting collapses registry peer variants, but injected directory variants
/// keep separate copies. A different patch must still require materialization.
fn hoisted_package_identity(key: &PackageKey) -> String {
    let reference = key.to_string();
    if pnpm_real_hoist::pkg_id(key) == reference {
        reference
    } else {
        pnpm_deps_path::get_pkg_id_with_patch_hash(&reference).to_string()
    }
}

fn hoisted_location_present(root: &Path, location: &str) -> bool {
    std::fs::canonicalize(root.join(location))
        .is_ok_and(|package_dir| {
            package_dir.starts_with(root) && package_dir != root && package_dir.is_dir()
        })
}

/// Whether every snapshot the lockfile records still has its virtual-store
/// slot on disk.
///
/// The slots [`crate::VirtualStoreLayout::is_global_slot`] places in the
/// global virtual store are probed by [`shared_slots_present`]. The links
/// to them are checked too: a package's here, and an importer's by
/// [`ImporterLinks::all_intact`].
fn all_virtual_store_slots_present(
    snapshots: &std::collections::HashMap<pnpm_lockfile::PackageKey, pnpm_lockfile::SnapshotEntry>,
    config: &Config,
    layout: &crate::VirtualStoreLayout,
    skipped: &crate::SkippedSnapshots,
) -> bool {
    let in_global_store = |key: &pnpm_lockfile::PackageKey| layout.is_global_slot(key);
    snapshots
        .iter()
        .filter(|(key, _)| !skipped.contains(key) && !in_global_store(key))
        .all(|(key, snapshot)| {
            // The name is lockfile-controlled: join it with the same
            // traversal-rejecting helper the linkers use, and treat a
            // malformed name as not-intact so the full path's
            // structural lockfile gate rejects it.
            let slot_node_modules = layout.slot_dir(key).join("node_modules");
            let resolves = |name: &str| {
                crate::safe_join_modules_dir::safe_join_modules_dir(&slot_node_modules, name)
                    .is_ok_and(|dir| dir.is_dir())
            };
            resolves(&key.name.to_string())
                && (!config.symlink
                    || snapshot.dependencies
                        .iter()
                        .chain(snapshot.optional_dependencies.iter())
                        .flatten()
                        .filter_map(|(alias, dep_ref)| Some((alias, dep_ref.resolve(alias)?)))
                        .filter(|(_, child)| !skipped.contains(child) && in_global_store(child))
                        .all(|(alias, _)| package_complete(&slot_node_modules, &alias.to_string())))
        })
}

/// Whether every snapshot `layout` places in the global virtual store is a
/// complete import there. The layout is built for the install's supported
/// architectures, which select each runtime's archive. Plug'n'Play without
/// symlinks names the slot itself, so no link would reveal a missing one.
fn shared_slots_present(
    snapshots: &std::collections::HashMap<pnpm_lockfile::PackageKey, pnpm_lockfile::SnapshotEntry>,
    layout: &crate::VirtualStoreLayout,
    skipped: &crate::SkippedSnapshots,
) -> bool {
    snapshots
        .keys()
        .filter(|key| !skipped.contains(key))
        .filter(|key| layout.is_global_slot(key))
        .all(|key| {
            package_complete(&layout.slot_dir(key).join("node_modules"), &key.name.to_string())
        })
}

/// Whether the package at `name` under `modules_dir` is a complete import.
/// A shared slot gets its `package.json` last, and another install may have
/// stopped before writing it.
fn package_complete(modules_dir: &Path, name: &str) -> bool {
    pnpm_deps_restorer::safe_join_direct_dep_link(modules_dir, name)
        .map(|runtime| runtime.join("package.json"))
        .is_ok_and(|manifest| manifest.is_file())
}

/// What [`ImporterLinks::all_intact`] probes the importers' links under.
struct ImporterLinks<'a> {
    modules: &'a pnpm_modules_yaml::ModulesLayout,
    config: &'a Config,
    workspace_root: &'a Path,
    node_linker: NodeLinker,
}

impl ImporterLinks<'_> {
    /// Whether every importer's direct dependencies resolve from its own
    /// `node_modules`, or from an ancestor inside a hoisted workspace.
    /// `layout` is `Some` in a project-local install, and decides which
    /// links lead to the global virtual store.
    fn all_intact(
        &self,
        wanted: &Lockfile,
        skipped: &crate::SkippedSnapshots,
        layout: Option<&crate::VirtualStoreLayout>,
    ) -> bool {
        let groups = crate::prune_direct_deps::selected_groups(self.modules.included);
        wanted.importers
            .iter()
            .all(|(importer_id, snapshot)| {
                if crate::symlink_direct_dependencies::validate_importer_id(importer_id).is_err() {
                    return false;
                }
                let shared = layout
                    .map(|layout| shared_slot_links(snapshot, &groups, layout))
                    .unwrap_or_default();
                crate::symlink_direct_dependencies::direct_dep_names_for_importer(
                    snapshot,
                    groups.iter().copied(),
                    skipped,
                    false,
                )
                .iter()
                .map(|name| match self.node_linker {
                    NodeLinker::Hoisted => pnpm_deps_restorer::link_name_alias(name),
                    _ => name,
                })
                .all(|name| self.link_intact(importer_id, name, &shared))
            })
    }

    fn link_intact(
        &self,
        importer_id: &str,
        name: &str,
        shared: &std::collections::HashSet<String>,
    ) -> bool {
        let importer_root =
            crate::symlink_direct_dependencies::importer_root_dir(self.workspace_root, importer_id);
        let modules_dir_name: &std::ffi::OsStr = self.config.modules_dir_name();
        importer_root
            .ancestors()
            .take_while(|dir| {
                dir.starts_with(self.workspace_root)
                    && (self.node_linker == NodeLinker::Hoisted || *dir == importer_root)
            })
            .any(|dir| direct_link_intact(&dir.join(modules_dir_name), name, shared))
    }
}

/// The links of the importer's direct dependencies whose slot `layout`
/// places in the global virtual store.
fn shared_slot_links(
    snapshot: &pnpm_lockfile::ProjectSnapshot,
    groups: &[pnpm_package_manifest::DependencyGroup],
    layout: &crate::VirtualStoreLayout,
) -> std::collections::HashSet<String> {
    groups
        .iter()
        .flat_map(|group| {
            snapshot
                .get_map_by_group(*group)
                .into_iter()
                .flatten()
                .map(move |(alias, spec)| (*group, alias, spec))
        })
        .filter(|(_, alias, spec)| {
            spec.version
                .resolved_key(alias)
                .is_some_and(|key| layout.is_global_slot(&key))
        })
        .map(|(group, alias, spec)| {
            pnpm_deps_restorer::direct_dep_link_name(snapshot, group, alias, spec)
        })
        .collect()
}

/// Whether the importer's link `name` under `modules_dir` leads to its
/// package, a complete import for a link in `shared`.
fn direct_link_intact(
    modules_dir: &Path,
    name: &str,
    shared: &std::collections::HashSet<String>,
) -> bool {
    if shared.contains(name) {
        package_complete(modules_dir, name)
    } else {
        direct_dep_link_resolves(modules_dir, name)
    }
}

fn direct_dep_link_resolves(modules_dir: &Path, name: &str) -> bool {
    match pnpm_deps_restorer::safe_join_direct_dep_link(modules_dir, name) {
        // `metadata` follows the link, so a dangling direct-dep
        // symlink (a wiped GVS store, a hand-deleted target)
        // reads as broken and falls through to the repairing
        // full path.
        Ok(link) => std::fs::metadata(link).is_ok(),
        // A malformed alias never probes the disk; the full
        // path rejects it with its own typed error.
        Err(_) => false,
    }
}
