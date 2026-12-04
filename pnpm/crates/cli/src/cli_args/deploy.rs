use crate::{
    State,
    cli_args::{
        install::{
            InstallArgs,
            NodeLinkerArg,
            resolve_bool_override,
        },
        recursive::{
            AutoExcludeRoot,
            discover_workspace_projects,
            select_recursive_projects,
        },
        workspace_packages::build_workspace_package_manifest_map,
    },
};
use clap::Args;
use derive_more::{
    Display,
    Error,
};
use install::{
    DeployInstallMode,
    source_pnpmfile_hooks,
};
use legacy_source::LegacyDeploySource;
use lockfile::{
    ConvertCtx,
    DeployFiles,
    create_deploy_files,
    deployed_workspace_projects,
    load_deploy_lockfile,
};
use miette::{
    Context,
    Diagnostic,
    IntoDiagnostic,
};
use path_compare::{
    ProjectPathKey,
    is_ancestor_path,
    is_child_path,
    same_path,
};
use peers::{
    LinkedWorkspaceProject,
    bind_singleton_peers,
    deploy_peer_edges,
    omit_peers_of_excluded_dependencies,
    prune_deploy_lockfile_graph,
};
use pnpm_config::{
    Config,
    DeployedManifests,
    NodeLinker,
    PackageImportMethod,
};
use pnpm_directory_fetcher::CopyFiles;
use pnpm_exportable_manifest::WorkspacePackageManifest;
use pnpm_fs::{
    lexical_normalize,
    remove_dirent,
};
use pnpm_lockfile::{
    DirectoryResolution,
    ImporterDepVersion,
    LazyLockfile,
    Lockfile,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    PeerSatisfactionEdges,
    PkgName,
    PkgNameVerPeer,
    ProjectSnapshot,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
    SnapshotDepRef,
    SnapshotEntry,
    TarballResolution,
    VersionPart,
    WantedLockfileSelection,
};
use pnpm_lockfile_preferred_versions::{
    DirectSpecs,
    get_preferred_versions_from_lockfile_and_manifests,
};
use pnpm_package_manager::{
    ImportIndexedDirOpts,
    apply_deploy_manifest_hook,
    import_indexed_dir,
    manifest_has_bin,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};
use pnpm_resolving_resolver_base::PreferredVersions;
use pnpm_workspace::{
    Project,
    WORKSPACE_MANIFEST_FILENAME,
    importer_id_from_root_dir,
};
use published_manifests::PublishedManifests;
use resolution::{
    ResolveBases,
    convert_importer_version_to_snapshot_ref,
    convert_package_key,
    convert_package_metadata,
    convert_resolved_dependency_spec,
    convert_snapshot,
    create_file_url_key,
    project_snapshot_to_snapshot_entry,
};
use serde_json::{
    Map,
    Value,
};
use std::{
    collections::{
        HashMap,
        HashSet,
        VecDeque,
    },
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        atomic::AtomicU8,
    },
};
use target::{
    apply_deploy_hook,
    copy_project,
    prepare_deploy_dir,
    real_deploy_dir,
    relative_path,
    resolve_target_dir,
    validate_deploy_target,
    write_deploy_files,
};
use workspace_manifest::{
    DeployWorkspaceSettings,
    deploy_workspace_settings,
};
use workspace_project_builds::{
    NamedProjectRoot,
    approve_legacy_workspace_project_builds,
    approve_workspace_project_builds,
    deployed_workspace_project_dirs,
};

#[derive(Debug, Args)]
pub struct DeployArgs {
    #[clap(flatten)]
    pub install_args: InstallArgs,

    /// Use the legacy deploy implementation.
    #[clap(long)]
    pub legacy: bool,

    /// Target deploy directory.
    #[arg(value_name = "DIR")]
    pub target_dirs: Vec<PathBuf>,
}

#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
enum DeployError {
    #[display("A deploy is only possible from inside a workspace")]
    #[diagnostic(code(ERR_PNPM_CANNOT_DEPLOY))]
    CannotDeploy,

    #[display("A deploy is only possible from inside a workspace")]
    #[diagnostic(
        code(ERR_PNPM_CANNOT_DEPLOY),
        help(r#"Maybe you wanted to invoke "pnpm run deploy""#)
    )]
    CannotDeployScript,

    #[display("No project was selected for deployment")]
    #[diagnostic(code(ERR_PNPM_NOTHING_TO_DEPLOY))]
    NothingToDeploy,

    #[display("Cannot deploy more than 1 project")]
    #[diagnostic(code(ERR_PNPM_CANNOT_DEPLOY_MANY))]
    CannotDeployMany,

    #[display("This command requires one parameter")]
    #[diagnostic(code(ERR_PNPM_INVALID_DEPLOY_TARGET))]
    InvalidDeployTarget,

    #[display("Deploy path {} is not empty", deploy_dir.display())]
    #[diagnostic(code(ERR_PNPM_DEPLOY_DIR_NOT_EMPTY))]
    DeployDirNotEmpty { deploy_dir: PathBuf },

    #[display("Refusing to deploy to unsafe target {}: {reason}", deploy_dir.display())]
    #[diagnostic(code(ERR_PNPM_INVALID_DEPLOY_TARGET))]
    UnsafeDeployTarget { deploy_dir: PathBuf, reason: &'static str },

    #[display(
        r#"Workspace package '{package}' declares a peer dependency on '{peer}', which resolves to more than one version ({versions}) in the deployed graph. Without "injectWorkspacePackages" there is no snapshot to bind it to."#
    )]
    #[diagnostic(
        code(ERR_PNPM_DEPLOY_AMBIGUOUS_PEER),
        help(
            r#"Pin '{peer}' to a single version with an "overrides" entry, set "injectWorkspacePackages" to true, or run "pnpm deploy" with the "--legacy" flag."#
        )
    )]
    AmbiguousPeer { package: String, peer: String, versions: String },

    #[display("The selected project is missing from pnpm-lock.yaml: {project_id}")]
    #[diagnostic(code(ERR_PNPM_CANNOT_DEPLOY))]
    MissingImporter { project_id: String },
}

#[derive(Clone)]
struct ProjectInfo {
    /// The project's root as discovered. [`ProjectPathKey`] compares paths
    /// lossily, so a check that must name this exact directory compares it.
    root_dir: PathBuf,
    /// The directory dependents link the project from, when its
    /// `publishConfig.directory` applies to workspace links.
    linked_publish_dir: Option<PathBuf>,
    name: Option<String>,
    has_bin: bool,
    peer_set: pnpm_resolving_deps_resolver::PeerSet,
}

struct SelectedProject {
    project: Project,
    projects_by_path: HashMap<ProjectPathKey, ProjectInfo>,
    /// Every named workspace project, in discovery order.
    workspace_projects: Vec<NamedProjectRoot>,
    /// The workspace packages by manifest name, for the `workspace:`
    /// specifiers of the published manifests.
    workspace_packages: HashMap<String, WorkspacePackageManifest>,
}

impl SelectedProject {
    fn project_info(&self, root: &Path) -> Option<&ProjectInfo> {
        self.projects_by_path.get(&ProjectPathKey::new(root))
    }

    fn has_bin(&self, root: &Path) -> Option<bool> {
        self.project_info(root).map(|project| project.has_bin)
    }

    fn all_project_root_dirs(&self) -> Vec<PathBuf> {
        self.projects_by_path
            .values()
            .map(|project| project.root_dir.clone())
            .collect()
    }

    fn all_package_dirs(&self) -> Vec<PathBuf> {
        self.projects_by_path
            .values()
            .flat_map(|project| {
                std::iter::once(project.root_dir.clone())
                    .chain(
                        project.linked_publish_dir
                            .as_deref()
                            .filter(|dir| {
                                pnpm_package_manager::is_verified_publish_dir(
                                    &project.root_dir,
                                    dir,
                                )
                            })
                            .map(Path::to_path_buf),
                    )
            })
            .collect()
    }
}

impl DeployArgs {
    pub async fn run<ReporterT: Reporter + 'static>(
        self,
        config: &'static Config,
        dir: &Path,
    ) -> miette::Result<()> {
        let workspace_dir =
            config.workspace_dir.as_deref().ok_or_else(|| cannot_deploy_error(dir))?;
        let selected = select_project(config, workspace_dir, dir)?;
        if self.target_dirs.len() != 1 {
            return Err(DeployError::InvalidDeployTarget.into());
        }

        // Resolved before the target is prepared: a `pnpmfile` setting
        // naming a file that is not there fails the deploy, and it should
        // do so without having emptied the target first.
        let source_hooks = source_pnpmfile_hooks(config, &selected.project.root_dir)?;

        let force_legacy = self.legacy || config.force_legacy_deploy;
        let deploy_dir = resolve_target_dir(dir, &self.target_dirs[0]);
        self.prepare_target::<ReporterT>(config, workspace_dir, &selected, &deploy_dir, dir)?;
        let published_manifests = PublishedManifests::write(config, &selected, &deploy_dir)?;

        if config.shares_one_lockfile() && !force_legacy {
            match Box::pin(self.deploy_from_shared_lockfile::<ReporterT>(
                config,
                workspace_dir,
                &selected,
                &deploy_dir,
                source_hooks.as_ref().map(Arc::clone),
                published_manifests.manifests(),
            ))
            .await?
            {
                SharedDeployOutcome::Deployed => return Ok(()),
                SharedDeployOutcome::Fallback(warning) => warn::<ReporterT>(&deploy_dir, warning),
            }
        } else if config.shares_one_lockfile() && force_legacy {
            warn::<ReporterT>(
                &deploy_dir,
                "Shared workspace lockfile detected but configuration forces legacy deploy implementation.",
            );
        }

        self.run_legacy_deploy::<ReporterT>(
            config,
            &selected,
            &deploy_dir,
            source_hooks,
            published_manifests.manifests(),
        )
        .await
    }

    async fn run_legacy_deploy<ReporterT: Reporter + 'static>(
        &self,
        config: &'static Config,
        selected: &SelectedProject,
        deploy_dir: &Path,
        source_hooks: Option<Arc<dyn pnpm_hooks::PnpmfileHooks>>,
        deployed_manifests: Arc<DeployedManifests>,
    ) -> miette::Result<()> {
        apply_deploy_hook(deploy_dir, &selected.project.root_dir)?;
        let source_lockfile_dir = config.lockfile_dir_for(&selected.project.root_dir);
        let mut legacy_source = LegacyDeploySource::load::<ReporterT>(config, source_lockfile_dir);
        if let Some(source) = &mut legacy_source {
            source.rebase(selected, deploy_dir, source_lockfile_dir)?;
        }
        // Boxed: the install future exceeds clippy's large-future threshold
        // (the captured `Config` is large).
        Box::pin(self.run_install_in_deploy_dir::<ReporterT>(
            config,
            deploy_dir,
            DeployInstallMode::Legacy {
                workspace_projects: selected.workspace_projects.clone(),
                project_root_dirs: selected.all_project_root_dirs(),
                project_package_dirs: selected.all_package_dirs(),
                source_lockfile_dir: source_lockfile_dir.to_path_buf(),
                deployed_manifests,
            },
            false,
            source_hooks,
            legacy_source,
        ))
        .await
    }

    fn prepare_target<ReporterT: Reporter>(
        &self,
        config: &Config,
        workspace_dir: &Path,
        selected: &SelectedProject,
        deploy_dir: &Path,
        dir: &Path,
    ) -> miette::Result<()> {
        validate_deploy_target(
            deploy_dir,
            workspace_dir,
            &selected.project.root_dir,
            dir,
            self.install_args.materialization.force,
        )?;
        prepare_deploy_dir::<ReporterT>(
            workspace_dir,
            deploy_dir,
            self.install_args.materialization.force,
        )?;
        let extra_symlink_roots: Vec<&Path> = config.enable_global_virtual_store
            .then(|| config.virtual_store_dir())
            .into_iter()
            .collect();
        copy_project(
            &selected.project.root_dir,
            deploy_dir,
            CopyFiles::from_deploy_all_files(config.deploy_all_files),
            &extra_symlink_roots,
        )?;

        Ok(())
    }

    async fn deploy_from_shared_lockfile<ReporterT: Reporter + 'static>(
        &self,
        config: &'static Config,
        workspace_dir: &Path,
        selected: &SelectedProject,
        deploy_dir: &Path,
        source_hooks: Option<Arc<dyn pnpm_hooks::PnpmfileHooks>>,
        deployed_manifests: Arc<DeployedManifests>,
    ) -> miette::Result<SharedDeployOutcome> {
        let deploy_dir = &real_deploy_dir(deploy_dir)?;
        let deploy_files =
            match self.prepare_shared_deploy(config, workspace_dir, selected, deploy_dir)? {
                Ok(files) => files,
                Err(warning) => return Ok(SharedDeployOutcome::Fallback(warning)),
            };
        write_deploy_files(deploy_dir, &deploy_files)?;
        // Boxed for the same large-future reason as the legacy path above.
        Box::pin(self.run_install_in_deploy_dir::<ReporterT>(
            config,
            deploy_dir,
            DeployInstallMode::Shared {
                workspace_config: Box::new(deploy_files.workspace_config),
                project_package_dirs: selected.all_package_dirs(),
                deployed_manifests,
            },
            true,
            source_hooks,
            None,
        ))
        .await?;
        Ok(SharedDeployOutcome::Deployed)
    }
    fn prepare_shared_deploy(
        &self,
        config: &Config,
        workspace_dir: &Path,
        selected: &SelectedProject,
        deploy_dir: &Path,
    ) -> miette::Result<Result<DeployFiles, String>> {
        // The shared lockfile, and the importer ids naming the projects in
        // it, belong to the lockfile dir, which `lockfileDir` can move
        // away from the workspace this deploy selected its project from.
        let lockfile_dir = config.lockfile_dir_for(workspace_dir);
        let lockfile = match load_deploy_lockfile(workspace_dir, lockfile_dir)? {
            Ok(lockfile) => lockfile,
            Err(warning) => return Ok(Err(warning)),
        };

        let project_id = importer_id_from_root_dir(lockfile_dir, &selected.project.root_dir);
        let dependency_groups = self.install_args.dependency_options
            .dependency_groups(config.optional)
            .collect::<Vec<_>>();
        if external_links::has_external_link(
            &lockfile,
            selected,
            lockfile_dir,
            &project_id,
            &dependency_groups,
        ) {
            return Ok(Err(
                "Resolving dependencies for a linked package outside the workspace.".to_owned()
            ));
        }
        let deploy_files = create_deploy_files(
            &lockfile,
            selected,
            &project_id,
            lockfile_dir,
            deploy_dir,
            config,
            &dependency_groups,
        )?;
        Ok(Ok(deploy_files))
    }
}

enum SharedDeployOutcome {
    Deployed,
    Fallback(String),
}

fn cannot_deploy_error(dir: &Path) -> miette::Report {
    let has_deploy_script = PackageManifest::from_path(dir.join("package.json"))
        .is_ok_and(|manifest| manifest.script("deploy", false).is_ok());
    if has_deploy_script {
        DeployError::CannotDeployScript.into()
    } else {
        DeployError::CannotDeploy.into()
    }
}

/// Resolve `--filter` / `--filter-prod` (and `-w`) to the single project
/// to deploy, through the same selection every other filtered command
/// runs against `dir`.
fn select_project(
    config: &Config,
    workspace_dir: &Path,
    dir: &Path,
) -> miette::Result<SelectedProject> {
    let (projects, _patterns) = discover_workspace_projects(workspace_dir, config)?;
    let projects_by_path = index_projects(&projects);
    let workspace_packages = build_workspace_package_manifest_map(&projects);
    let workspace_projects = projects
        .iter()
        .filter_map(|project| {
            let name = project.manifest
                .value()
                .get("name")?
                .as_str()?
                .to_string();
            Some(NamedProjectRoot {
                name,
                root_dir: project.root_dir.clone(),
                linked_publish_dir: linked_publish_dir(project),
            })
        })
        .collect();

    let selected_root = {
        let selection =
            select_recursive_projects(&projects, config, dir, AutoExcludeRoot::Disabled)?;
        let mut selected = selection.selected.keys();
        match (selected.next(), selected.next()) {
            (None, _) => return Err(DeployError::NothingToDeploy.into()),
            (Some(root), None) => lexical_normalize(root),
            (Some(_), Some(_)) => return Err(DeployError::CannotDeployMany.into()),
        }
    };
    let project = projects
        .into_iter()
        .find(|project| lexical_normalize(&project.root_dir) == selected_root)
        .ok_or(DeployError::NothingToDeploy)?;
    Ok(SelectedProject { project, projects_by_path, workspace_projects, workspace_packages })
}

/// Index the workspace projects by [`ProjectPathKey`]. When two roots compare
/// equal, the first discovered project wins.
fn index_projects(projects: &[Project]) -> HashMap<ProjectPathKey, ProjectInfo> {
    let mut projects_by_path = HashMap::with_capacity(projects.len());
    for project in projects {
        projects_by_path
            .entry(ProjectPathKey::new(&project.root_dir))
            .or_insert_with(|| ProjectInfo {
                root_dir: lexical_normalize(&project.root_dir),
                linked_publish_dir: linked_publish_dir(project),
                name: project.manifest
                    .value()
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                has_bin: has_bin_when_published(project.manifest.value()),
                peer_set: pnpm_resolving_deps_resolver::PeerSet::from_manifest(
                    project.manifest.value(),
                    |_| false,
                ),
            });
    }
    projects_by_path
}

/// Whether the project declares bins in its published manifest, which
/// takes `bin` from `publishConfig` when that sets one.
fn has_bin_when_published(manifest: &Value) -> bool {
    manifest_has_bin(Some(manifest)).is_some()
        || manifest
            .get("publishConfig")
            .and_then(|publish_config| publish_config.get("bin"))
            .is_some()
}

fn linked_publish_dir(project: &Project) -> Option<PathBuf> {
    let root_dir = lexical_normalize(&project.root_dir);
    let package_dir =
        lexical_normalize(&pnpm_resolving_npm_resolver::resolve_workspace_package_dir(
            &root_dir,
            project.manifest.value(),
        ));
    (package_dir != root_dir).then_some(package_dir)
}

fn warn<ReporterT: Reporter>(prefix: &Path, message: impl Into<String>) {
    ReporterT::emit(&LogEvent::Pnpm(PnpmLog {
        level: LogLevel::Warn,
        message: message.into(),
        prefix: prefix.to_string_lossy().into_owned(),
    }));
}

#[cfg(test)]
mod tests;

mod target;

mod path_compare;

mod resolution;

mod peers;

mod external_links;
mod lockfile;

mod install;

mod workspace_manifest;

mod published_manifests;

mod workspace_project_builds;

mod legacy_source;
