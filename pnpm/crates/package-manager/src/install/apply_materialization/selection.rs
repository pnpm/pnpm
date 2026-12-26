use super::super::InstallError;
use crate::InstallWithFreshLockfileError;
use pnpm_config::{
    Config,
    NodeLinker,
};
use pnpm_lockfile::Lockfile;
use pnpm_modules_yaml::IncludedDependencies;
use pnpm_package_manifest::PackageManifest;
use pnpm_reporter::Reporter;
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
};

pub(super) struct SelectMaterializedStateInputs<'a> {
    pub(crate) lockfiles: crate::install::state_options::SelectedLockfiles<'a>,
    pub(crate) projects: crate::install::state_options::SelectedImporters<'a>,
    pub(super) node_linker: NodeLinker,
    pub(super) virtual_store_only: bool,
    pub(super) workspace_root: &'a Path,
    pub(super) groups: crate::GroupSelection,
    pub(super) install_skipped: &'a crate::SkippedSnapshots,
    pub(super) is_inconsistent: bool,
}
pub(super) struct MaterializedState<'a> {
    pub(super) selected_current_lockfile: Option<Lockfile>,
    pub(super) current_lockfile: Option<Lockfile>,
    pub(super) project_manifests: Vec<(PathBuf, &'a PackageManifest)>,
}
pub(super) fn select_materialized_state<'a>(
    inputs: &SelectMaterializedStateInputs<'a>,
) -> MaterializedState<'a> {
    let wanted_lockfile = inputs.lockfiles.fresh.or(inputs.lockfiles.wanted);
    let selected_current_lockfile = wanted_lockfile.and_then(|wanted| {
        inputs.projects.requested_ids.map(|requested| {
            crate::materialization_closure(
                wanted,
                inputs.workspace_root,
                requested,
                &inputs.groups,
                inputs.install_skipped,
            )
            .lockfile
        })
    });
    let current_lockfile =
        wanted_lockfile.map(|wanted| materialized_current_lockfile(inputs, wanted));
    let project_anchor_importer_ids = project_anchor_importers(inputs, wanted_lockfile);
    let project_manifests = inputs.projects.manifests
        .iter()
        .filter(|(project_dir, _)| {
            let importer_id =
                pnpm_workspace::importer_id_from_root_dir(inputs.workspace_root, project_dir);
            project_anchor_importer_ids.contains(&importer_id)
        })
        .cloned()
        .collect();

    MaterializedState { selected_current_lockfile, current_lockfile, project_manifests }
}
pub(super) fn project_anchor_importers(
    inputs: &SelectMaterializedStateInputs<'_>,
    wanted_lockfile: Option<&Lockfile>,
) -> HashSet<String> {
    match (inputs.projects.requested_ids, wanted_lockfile) {
        (Some(requested), Some(wanted)) => {
            crate::materialization_closure(
                wanted,
                inputs.workspace_root,
                requested,
                &crate::GroupSelection::following_every_edge(inputs.groups.included),
                inputs.install_skipped,
            )
            .importer_ids
        }
        (Some(requested), None) => requested.clone(),
        (None, _) => inputs.projects.real_ids.clone(),
    }
}
pub(super) fn materialized_current_lockfile(
    inputs: &SelectMaterializedStateInputs<'_>,
    wanted: &Lockfile,
) -> Lockfile {
    if inputs.virtual_store_only
        && inputs.node_linker == NodeLinker::Hoisted
        && !inputs.is_inconsistent
        && let Some(current) = inputs.lockfiles.current
    {
        current.clone()
    } else if inputs.projects.requested_ids.is_none() && inputs.projects.ignore_manifest_check {
        crate::filter_lockfile_for_current(wanted, &inputs.groups, inputs.install_skipped)
    } else if inputs.node_linker == NodeLinker::Hoisted
        && let Some(requested_ids) = inputs.projects.requested_ids
    {
        crate::selected_materialization_closure(
            wanted,
            inputs.workspace_root,
            requested_ids,
            Some(inputs.projects.real_ids),
            (!inputs.is_inconsistent).then_some(inputs.lockfiles.current).flatten(),
            &inputs.groups,
            &inputs.install_skipped.transient_only(),
        )
        .lockfile
    } else {
        crate::merge_filtered_current_lockfile(
            (inputs.projects.requested_ids.is_some() && !inputs.is_inconsistent)
                .then_some(inputs.lockfiles.current)
                .flatten(),
            wanted,
            inputs.projects.requested_ids.unwrap_or(inputs.projects.real_ids),
            &inputs.groups,
            inputs.install_skipped,
            inputs.workspace_root,
        )
    }
}
pub(super) struct LinkMaterializedProjectsInputs<'a> {
    pub(super) filtered_install: bool,
    pub(super) node_linker: NodeLinker,
    pub(super) config: &'a Config,
    pub(super) lockfiles: LinkMaterializedLockfiles<'a>,
    pub(super) workspace_root: &'a Path,
    pub(super) manifest_links: LinkMaterializedManifestLinks<'a>,
    pub(super) materialized_project_manifests: &'a [(PathBuf, &'a PackageManifest)],
    pub(super) supported_architectures:
        Option<&'a pnpm_package_is_installable::SupportedArchitectures>,
}
pub(super) struct LinkMaterializedManifestLinks<'a> {
    pub(super) workspace_links: Option<crate::WorkspaceLinks<'a>>,
    pub(super) included: IncludedDependencies,
    pub(super) project_manifests: &'a [(PathBuf, &'a PackageManifest)],
}
pub(super) struct LinkMaterializedLockfiles<'a> {
    pub(super) current: Option<&'a Lockfile>,
    pub(super) wanted: Option<&'a Lockfile>,
}
pub(super) async fn link_materialized_projects<Reporter: self::Reporter + 'static>(
    inputs: LinkMaterializedProjectsInputs<'_>,
) -> Result<(), InstallError> {
    if inputs.filtered_install
        && !matches!(inputs.node_linker, NodeLinker::Hoisted)
        && crate::should_write_package_map(inputs.config, inputs.node_linker)
        && let Some(current) = inputs.lockfiles.current.as_ref()
    {
        write_filtered_package_map(&inputs, current).await?;
    }

    // These are importer symlinks, so `virtualStoreOnly` skips them too.
    if !inputs.config.virtual_store_only {
        crate::link_manifest_link_deps::<Reporter>(
            &pnpm_deps_restorer::ImporterModulesDirs::from_config(
                inputs.config,
                inputs.workspace_root,
            ),
            inputs.materialized_project_manifests,
            inputs.lockfiles.wanted.and_then(|lockfile| {
                (!lockfile.importers.is_empty()).then_some(&lockfile.importers)
            }),
            inputs.manifest_links.workspace_links,
            inputs.manifest_links.included,
            &crate::shim_link_options(inputs.config, inputs.node_linker),
        )
        .map_err(InstallError::LinkManifestLinkDeps)?;
    }

    Ok(())
}
/// The lockfile the package map's layout places slots from. A project-local
/// install places the snapshots of every project's tools in the global
/// virtual store, which it reads from the whole wanted lockfile, so the
/// map does too.
fn placement_graph<'l>(
    inputs: &LinkMaterializedProjectsInputs<'l>,
    current: &'l Lockfile,
) -> pnpm_deps_restorer::LockfileGraph<'l> {
    match inputs.lockfiles.wanted {
        Some(wanted) if !inputs.config.enable_global_virtual_store => {
            pnpm_deps_restorer::LockfileGraph::of(wanted)
        }
        _ => pnpm_deps_restorer::LockfileGraph::of(current),
    }
}

pub(super) async fn write_filtered_package_map(
    inputs: &LinkMaterializedProjectsInputs<'_>,
    current: &Lockfile,
) -> Result<(), InstallError> {
    let engine_name = package_map_engine_name(inputs.config, current).await;
    let allow_build_policy = crate::AllowBuildPolicy::from_config(inputs.config)
        .map_err(InstallWithFreshLockfileError::AllowBuildsPolicy)
        .map_err(Box::new)
        .map_err(InstallError::WithFreshLockfile)?;
    let layout = crate::VirtualStoreLayout::for_architectures(
        inputs.config,
        engine_name.as_deref(),
        placement_graph(inputs, current),
        Some(&allow_build_policy),
        Some(inputs.workspace_root),
        inputs.supported_architectures,
    );
    crate::package_map::write_package_map(
        current,
        &crate::package_map::PackageMapOptions {
            lockfile_dir: inputs.workspace_root,
            modules_dir: &inputs.config.modules_dir,
            package_map_type: inputs.config.node_package_map_type,
            layout: &layout,
            project_manifests: inputs.manifest_links.project_manifests,
        },
    )
    .map_err(InstallError::WritePackageMap)?;
    Ok(())
}
pub(super) async fn package_map_engine_name(config: &Config, current: &Lockfile) -> Option<String> {
    if let Some(name) = pnpm_deps_restorer::materialization_plan::engine_name_without_node(config) {
        return Some(name);
    }
    let runtime_pin = pnpm_deps_restorer::find_root_runtime_node_version(&current.importers);
    let target_major = pnpm_deps_restorer::materialization_plan::target_node_major(
        pnpm_deps_restorer::materialization_plan::TargetNodeUse::Execution,
        config.node_version.as_deref(),
        runtime_pin.as_deref(),
        None,
    );
    match target_major {
        Some(major) => Some(pnpm_graph_hasher::engine_name(major, None, None)),
        None if config.enable_global_virtual_store => tokio::task::spawn_blocking(|| {
            pnpm_graph_hasher::detect_node_major()
                .map(|major| pnpm_graph_hasher::engine_name(major, None, None))
        })
        .await
        .ok()
        .flatten(),
        None => None,
    }
}

impl super::ApplyMaterializationInputs<'_, '_> {
    /// The lockfile the fresh path resolved, or else the wanted lockfile the
    /// install loaded, before any dependency selector narrowed it.
    pub(super) fn wanted_lockfile(&self) -> Option<&Lockfile> {
        self.materialized.fresh_lockfile.as_ref().or(self.resolution.loaded)
    }
}
