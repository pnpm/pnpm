mod relocate;
mod snapshots;

use super::{
    DeployArgs,
    DeployError,
    ProjectInfo,
    SelectedProject,
    path_compare::{
        ProjectPathKey,
        is_ancestor_path,
        same_path,
    },
    peers::{
        bind_singleton_peers,
        deploy_peer_edges,
        omit_peers_of_excluded_dependencies,
        prune_deploy_lockfile_graph,
    },
    resolution::{
        ResolveBases,
        convert_package_key,
        convert_package_metadata,
        convert_resolved_dependency_spec,
        create_file_url_key,
    },
    target::relative_path,
    workspace_manifest::{
        DeployWorkspaceSettings,
        deploy_workspace_settings,
    },
};
use crate::state::State;
use miette::Context;
use pnpm_config::Config;
use pnpm_fs::lexical_normalize;
use pnpm_lockfile::{
    DirectoryResolution,
    Lockfile,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    PkgName,
    ProjectSnapshot,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_tool_protocol::is_tool_specifier;
use pnpm_workspace::Project;
use serde_json::{
    Map,
    Value,
};
use snapshots::{
    DeploySnapshots,
    convert_deploy_snapshots,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

pub(super) struct DeployFiles {
    pub(super) manifest: Value,
    pub(super) lockfile: Lockfile,
    pub(super) workspace_manifest: Option<Value>,
    pub(super) workspace_config: DeployWorkspaceSettings,
}

pub(super) struct ConvertCtx<'a> {
    pub(super) projects_by_path: &'a HashMap<ProjectPathKey, ProjectInfo>,
    pub(super) deploy_dir: &'a Path,
    pub(super) lockfile_dir: &'a Path,
    pub(super) deployed_project_root: &'a Path,
    pub(super) references: ReferenceLocation,
}

#[derive(Clone, Copy)]
pub(super) enum ReferenceLocation {
    Workspace,
    Deploy,
}

pub(super) fn deploy_importer<'a>(
    lockfile: &'a Lockfile,
    project_id: &str,
) -> Result<&'a ProjectSnapshot, DeployError> {
    lockfile.importers
        .get(project_id)
        .ok_or_else(|| DeployError::MissingImporter { project_id: project_id.to_string() })
}

pub(super) fn create_deploy_files(
    lockfile: &Lockfile,
    selected: &SelectedProject,
    project_id: &str,
    lockfile_dir: &Path,
    deploy_dir: &Path,
    config: &Config,
    dependency_groups: &[DependencyGroup],
) -> miette::Result<DeployFiles> {
    let deployed_project_root = lexical_normalize(&lockfile_dir.join(project_id));
    let mut ctx = ConvertCtx {
        projects_by_path: &selected.projects_by_path,
        deploy_dir,
        lockfile_dir,
        deployed_project_root: &deployed_project_root,
        references: ReferenceLocation::Workspace,
    };
    let lockfile = &*relocate::prepare_source_lockfile(lockfile, &mut ctx)?;
    let input_snapshot = deploy_importer(lockfile, project_id)?;
    let (declared_dependencies, peer_only_dependencies) =
        dependency_name_sets(&selected.project.manifest);
    let target_snapshot = deploy_snapshot(&DeployedDependencies {
        input_snapshot,
        dependency_groups,
        peer_only_dependencies: &peer_only_dependencies,
        selected,
        ctx: &ctx,
    })?;

    let packages =
        convert_deploy_packages(lockfile, project_id, lockfile_dir, deploy_dir, selected, &ctx)?;
    let converted = convert_deploy_snapshots(lockfile, project_id, lockfile_dir, selected, &ctx)?;
    let deploy_lockfile = converted_deploy_lockfile(
        lockfile,
        &target_snapshot,
        packages,
        converted,
        dependency_groups,
        &deploy_peer_edges(lockfile, config, dependency_groups, &ctx)?,
    )?;

    let manifest =
        deploy_manifest(&selected.project.manifest, &target_snapshot, &declared_dependencies);

    finish_deploy_files(lockfile, config, &ctx, manifest, deploy_lockfile)
}

/// The names the project declares as dependencies, and the peers it does
/// not also depend on itself.
fn dependency_name_sets(manifest: &PackageManifest) -> (HashSet<String>, HashSet<String>) {
    let declared_dependencies = manifest
        .available_dependency_names(None)
        .into_iter()
        .collect::<HashSet<_>>();
    let peer_only_dependencies =
        pnpm_resolving_deps_resolver::PeerSet::from_manifest(manifest.value(), |_| false)
            .taken()
            .keys()
            .filter(|name| !declared_dependencies.contains(*name))
            .cloned()
            .collect();
    (declared_dependencies, peer_only_dependencies)
}

struct DeployedDependencies<'a> {
    input_snapshot: &'a ProjectSnapshot,
    dependency_groups: &'a [DependencyGroup],
    peer_only_dependencies: &'a HashSet<String>,
    selected: &'a SelectedProject,
    ctx: &'a ConvertCtx<'a>,
}

/// Fill the deployed importer's dependency maps. An excluded group's direct
/// dependencies are left out of both the deployed manifest and the deployed
/// importer, because the graph prune drops the packages they would point at;
/// a peer the project only declares stays in whichever group carries it.
/// A runtime reference stays too: the engines field that generates it
/// survives in the deployed manifest and regenerates the edge on every read,
/// so the importer must keep it. The deploy install skips it with the rest
/// of its excluded group.
fn fill_target_dependencies(
    target_snapshot: &mut ProjectSnapshot,
    deployed: &DeployedDependencies<'_>,
) -> miette::Result<()> {
    let selected_root = lexical_normalize(&deployed.selected.project.root_dir);
    let selected_bases =
        ResolveBases { file_base: deployed.ctx.lockfile_dir, link_base: &selected_root };
    for (group, target, source) in [
        (
            DependencyGroup::Prod,
            &mut target_snapshot.dependencies,
            &deployed.input_snapshot.dependencies,
        ),
        (
            DependencyGroup::Dev,
            &mut target_snapshot.dev_dependencies,
            &deployed.input_snapshot.dev_dependencies,
        ),
        (
            DependencyGroup::Optional,
            &mut target_snapshot.optional_dependencies,
            &deployed.input_snapshot.optional_dependencies,
        ),
    ] {
        let included = deployed.dependency_groups.contains(&group);
        fill_target_dependency_map(
            target,
            source
                .iter()
                .flatten()
                .filter(|(name, spec)| {
                    included
                        || deployed.peer_only_dependencies.contains(&name.to_string())
                        || is_tool_specifier(&spec.specifier)
                }),
            deployed.ctx,
            &selected_bases,
        )?;
    }
    drop_empty_dependency_map(&mut target_snapshot.dependencies);
    drop_empty_dependency_map(&mut target_snapshot.dev_dependencies);
    drop_empty_dependency_map(&mut target_snapshot.optional_dependencies);
    Ok(())
}

/// The deployed lockfile: the source lockfile with the deployed project as
/// its only importer and the converted graph, without the workspace-level
/// configuration the target does not carry. The deployed manifest holds
/// concrete dependency versions, so catalog snapshots would refer to
/// configuration that is not copied to the target.
fn converted_deploy_lockfile(
    lockfile: &Lockfile,
    target_snapshot: &ProjectSnapshot,
    packages: HashMap<PackageKey, PackageMetadata>,
    converted: DeploySnapshots,
    dependency_groups: &[DependencyGroup],
    peer_edges: &pnpm_lockfile::PeerSatisfactionEdges,
) -> miette::Result<Lockfile> {
    let mut deploy_lockfile = lockfile.clone();
    deploy_lockfile.catalogs = None;
    deploy_lockfile.patched_dependencies = None;
    deploy_lockfile.overrides = None;
    deploy_lockfile.package_extensions_checksum = None;
    deploy_lockfile.pnpmfile_checksum = None;
    deploy_lockfile.importers =
        HashMap::from([(Lockfile::ROOT_IMPORTER_KEY.to_string(), target_snapshot.clone())]);
    deploy_lockfile.packages = (!packages.is_empty()).then_some(packages);
    deploy_lockfile.snapshots = (!converted.snapshots.is_empty()).then_some(converted.snapshots);
    prune_deploy_lockfile_graph(&mut deploy_lockfile, dependency_groups, peer_edges);
    bind_singleton_peers(&mut deploy_lockfile, &converted.linked_workspace_projects)?;
    Ok(deploy_lockfile)
}

/// The deployed lockfile's `packages` map: every source package with its
/// paths rewritten, plus a directory entry for each other workspace
/// importer the deploy links.
pub(super) fn convert_deploy_packages(
    lockfile: &Lockfile,
    project_id: &str,
    lockfile_dir: &Path,
    deploy_dir: &Path,
    selected: &SelectedProject,
    ctx: &ConvertCtx<'_>,
) -> miette::Result<HashMap<PackageKey, PackageMetadata>> {
    let mut packages = HashMap::new();
    for (key, metadata) in lockfile.packages.iter().flatten() {
        let output_key = convert_package_key(key, ctx)?;
        packages.insert(output_key, convert_package_metadata(metadata, ctx));
    }
    for (importer_path, project_snapshot) in &lockfile.importers {
        if importer_path == project_id {
            continue;
        }
        let project_root = lexical_normalize(&lockfile_dir.join(importer_path));
        for package_dir in
            importer_package_dirs(&project_root, project_snapshot, &selected.projects_by_path)
        {
            packages
                .entry(create_file_url_key(&package_dir, "", &selected.projects_by_path, None)?)
                .or_insert_with(|| {
                    workspace_project_package_metadata(
                        selected,
                        &project_root,
                        &package_dir,
                        deploy_dir,
                    )
                });
        }
    }
    Ok(packages)
}

/// The `packages:` entry of the workspace project at `project_root`,
/// installed from `package_dir`.
fn workspace_project_package_metadata(
    selected: &SelectedProject,
    project_root: &Path,
    package_dir: &Path,
    deploy_dir: &Path,
) -> PackageMetadata {
    let (peer_dependencies, peer_dependencies_meta) = selected
        .project_info(project_root)
        .map(|project| {
            pnpm_resolving_deps_resolver::lockfile_peer_blocks(project.peer_set.declared())
        })
        .unwrap_or_default();
    PackageMetadata {
        specifiers: None,
        resolution: LockfileResolution::Directory(DirectoryResolution {
            directory: relative_path(deploy_dir, package_dir),
        }),
        version: None,
        engines: None,
        cpu: None,
        os: None,
        libc: None,
        deprecated: None,
        // Unknown for a publish directory, whose own manifest declares its
        // bins.
        has_bin: selected.has_bin(package_dir),
        prepare: None,
        bundled_dependencies: None,
        peer_dependencies,
        peer_dependencies_meta,
    }
}

/// The directories the deploy installs the project at `project_root` from:
/// its root, and the publish directory the other importers link it from,
/// when both the project manifest and the lockfile record one that workspace
/// links use.
pub(super) fn importer_package_dirs(
    project_root: &Path,
    project_snapshot: &ProjectSnapshot,
    projects_by_path: &HashMap<ProjectPathKey, ProjectInfo>,
) -> impl Iterator<Item = PathBuf> {
    std::iter::once(project_root.to_path_buf())
        .chain(importer_linked_publish_dir(project_root, project_snapshot, projects_by_path))
}

fn importer_linked_publish_dir(
    project_root: &Path,
    project_snapshot: &ProjectSnapshot,
    projects_by_path: &HashMap<ProjectPathKey, ProjectInfo>,
) -> Option<PathBuf> {
    let publish_directory = project_snapshot.linked_publish_directory()?;
    let publish_dir = lexical_normalize(&project_root.join(publish_directory));
    let project = projects_by_path
        .get(&ProjectPathKey::new(project_root))
        .filter(|project| project.root_dir == project_root)?;
    (project.linked_publish_dir.as_deref() == Some(&*publish_dir)).then_some(publish_dir)
}

/// A lockfile importer records a dependency group only when it has entries.
fn drop_empty_dependency_map(dependencies: &mut Option<ResolvedDependencyMap>) {
    if dependencies.as_ref().is_some_and(HashMap::is_empty) {
        *dependencies = None;
    }
}

fn fill_target_dependency_map<'a>(
    output: &mut Option<ResolvedDependencyMap>,
    input: impl Iterator<Item = (&'a PkgName, &'a ResolvedDependencySpec)>,
    ctx: &ConvertCtx,
    bases: &ResolveBases,
) -> miette::Result<()> {
    let output = output.get_or_insert_with(HashMap::new);
    for (name, spec) in input {
        output.insert(name.clone(), convert_resolved_dependency_spec(name, spec, ctx, bases)?);
    }
    Ok(())
}

fn set_manifest_dependencies(
    manifest: &mut Value,
    field: &str,
    dependencies: Option<&ResolvedDependencyMap>,
) {
    let mut deps = dependencies
        .into_iter()
        .flatten()
        .map(|(name, spec)| (name.to_string(), Value::String(spec.specifier.clone())))
        .collect::<Vec<_>>();
    deps.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
    let deps = deps.into_iter().collect::<Map<_, _>>();
    if let Some(object) = manifest.as_object_mut() {
        object.insert(field.to_string(), Value::Object(deps));
    }
}

impl DeployArgs {
    /// Importer paths must remain inside the shared lockfile directory.
    pub(super) async fn load_deploy_lockfile<ReporterT: pnpm_reporter::Reporter>(
        &self,
        workspace_dir: &Path,
        config: &Config,
        selected: &SelectedProject,
        validated: Option<Arc<Lockfile>>,
        hooks: Option<&Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    ) -> miette::Result<Result<Arc<Lockfile>, String>> {
        let lockfile_dir = config.lockfile_dir_for(workspace_dir);
        if !same_path(workspace_dir, lockfile_dir) && !is_ancestor_path(lockfile_dir, workspace_dir)
        {
            return Ok(Err(format!(
                "The lockfile at {} does not contain the workspace, so its importer paths cannot be deployed. Falling back to installing without it.",
                lockfile_dir.display(),
            )));
        }
        if let Some(lockfile) = validated {
            return Ok(Ok(lockfile));
        }
        let loaded =
            Lockfile::load_wanted_detailed(lockfile_dir, &config.wanted_lockfile_selection())
                .map_err(miette::Report::new)
                .wrap_err("read shared lockfile")?;
        let Some(lockfile) = loaded.lockfile else {
            return Ok(Err(
                "Shared lockfile not found. Falling back to installing without a lockfile."
                    .to_string(),
            ));
        };
        if let Some(importers) = loaded.pre_merge_importers {
            let projects = self.merge_manifests(config, selected, lockfile_dir, &lockfile);
            if let Some(pruned) = pnpm_package_manager::reconcile_deploy_lockfile::<ReporterT>(
                config,
                lockfile_dir,
                &lockfile,
                &importers,
                &projects,
                hooks,
            )
            .await?
            {
                return Ok(Ok(Arc::new(pruned)));
            }
        }
        Ok(Ok(lockfile))
    }
}

fn deploy_manifest(
    source: &PackageManifest,
    target_snapshot: &ProjectSnapshot,
    declared_dependencies: &HashSet<String>,
) -> Value {
    let mut manifest = source.value().clone();
    set_manifest_dependencies(&mut manifest, "dependencies", target_snapshot.dependencies.as_ref());
    set_manifest_dependencies(
        &mut manifest,
        "devDependencies",
        target_snapshot.dev_dependencies.as_ref(),
    );
    set_manifest_dependencies(
        &mut manifest,
        "optionalDependencies",
        target_snapshot.optional_dependencies.as_ref(),
    );
    omit_peers_of_excluded_dependencies(&mut manifest, declared_dependencies, target_snapshot);

    manifest
}

fn deploy_snapshot(deployed: &DeployedDependencies<'_>) -> miette::Result<ProjectSnapshot> {
    let mut snapshot = ProjectSnapshot {
        specifiers: Some(HashMap::new()),
        dependencies: Some(HashMap::new()),
        dev_dependencies: Some(HashMap::new()),
        optional_dependencies: Some(HashMap::new()),
        ..deployed.input_snapshot.clone()
    };
    fill_target_dependencies(&mut snapshot, deployed)?;
    Ok(snapshot)
}

/// The deployed project is the entire workspace, even when the source root contained siblings.
pub(super) fn deployed_workspace_projects(
    state: &State,
    deploy_dir: &Path,
    legacy: bool,
) -> Option<Vec<Project>> {
    (!legacy).then(|| {
        vec![Project {
            root_dir: deploy_dir.to_path_buf(),
            manifest: state.manifest.clone(),
            dependency_manifest: None,
        }]
    })
}

fn finish_deploy_files(
    lockfile: &Lockfile,
    config: &Config,
    ctx: &ConvertCtx<'_>,
    manifest: Value,
    mut deploy_lockfile: Lockfile,
) -> miette::Result<DeployFiles> {
    let (workspace_manifest, workspace_config) =
        deploy_workspace_settings(lockfile, config, ctx, &mut deploy_lockfile)?;
    if deploy_lockfile.is_next_format() {
        deploy_lockfile.normalize_peer_keys_for_next_format()?;
    }

    Ok(DeployFiles {
        manifest,
        lockfile: deploy_lockfile,
        workspace_manifest: Some(Value::Object(workspace_manifest)),
        workspace_config,
    })
}
