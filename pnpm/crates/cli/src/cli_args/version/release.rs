use super::{
    VersionArgs,
    VersionChange,
    error::VersionError,
    run_version_lifecycle_hook,
};
use crate::cli_args::{
    change::{
        render_release_plan,
        to_engine_projects,
    },
    changelog,
    changelog::{
        confirmed_published_versions,
        unpublished_release_dirs,
    },
    recursive::{
        AutoExcludeRoot,
        check_workspace_requirements,
        discover_workspace_projects,
        select_recursive_projects,
    },
};
use miette::Context as _;
use pnpm_config::Config;
use pnpm_versioning::{
    AssembleReleasePlanOptions,
    apply_release_plan,
    assemble_release_plan,
    read_change_intents,
    read_ledger,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::Path,
};

/// The project dirs `--filter` selects, or `None` for an unfiltered run.
fn filtered_project_dirs(
    projects: &[pnpm_workspace::Project],
    config: &Config,
    workspace_dir: &Path,
) -> miette::Result<Option<HashSet<String>>> {
    if config.filter.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        selected_projects(projects, config, workspace_dir)?
            .into_iter()
            .map(|(_, dir)| dir)
            .collect::<HashSet<String>>(),
    ))
}

/// The projects the active `--filter` selectors pick, in graph order, as
/// `(name, workspace-relative dir)` pairs.
pub(crate) fn selected_projects(
    projects: &[pnpm_workspace::Project],
    config: &Config,
    workspace_dir: &Path,
) -> miette::Result<Vec<(Option<String>, String)>> {
    let selection =
        select_recursive_projects(projects, config, workspace_dir, AutoExcludeRoot::Disabled)?;
    Ok(selection.selected
        .iter()
        .map(|(root_dir, node)| {
            let name = node.package.project.manifest
                .value()
                .get("name")
                .and_then(|name| name.as_str())
                .map(ToString::to_string);
            (name, pnpm_versioning::to_project_dir(workspace_dir, root_dir))
        })
        .collect())
}

struct PlannedWorkspaceRelease {
    plan: pnpm_versioning::ReleasePlan,
    projects: Vec<pnpm_versioning::WorkspaceProject>,
    intents: Vec<pnpm_versioning::ChangeIntent>,
    published_names: HashMap<String, String>,
    notes_registries: HashMap<String, String>,
    unfiltered: bool,
}

struct WorkspaceReleaseInputs {
    intents: Vec<pnpm_versioning::ChangeIntent>,
    ledger: pnpm_versioning::Ledger,
    workspace_projects: Vec<pnpm_workspace::Project>,
    projects: Vec<pnpm_versioning::WorkspaceProject>,
    published_names: HashMap<String, String>,
    notes_registries: HashMap<String, String>,
}

/// Checks every workspace project's host requirements before planning when
/// `emit_requirement_warnings` is set, as a run that applies the plan does.
async fn plan_workspace_release(
    config: &Config,
    workspace_dir: &Path,
    emit_requirement_warnings: Option<fn(&pnpm_reporter::LogEvent)>,
) -> miette::Result<PlannedWorkspaceRelease> {
    let inputs = workspace_release_inputs(config, workspace_dir)?;
    if let Some(emit) = emit_requirement_warnings {
        let selection = select_recursive_projects(
            &inputs.workspace_projects,
            config,
            workspace_dir,
            AutoExcludeRoot::Disabled,
        )?;
        check_workspace_requirements(&selection, config, workspace_dir, emit)?;
    }
    let filter = filtered_project_dirs(&inputs.workspace_projects, config, workspace_dir)?;
    let plan =
        assemble_workspace_release_plan(config, workspace_dir, &inputs, filter.clone()).await?;

    Ok(PlannedWorkspaceRelease {
        plan,
        projects: inputs.projects,
        intents: inputs.intents,
        published_names: inputs.published_names,
        notes_registries: inputs.notes_registries,
        unfiltered: filter.is_none(),
    })
}

async fn assemble_workspace_release_plan(
    config: &Config,
    workspace_dir: &Path,
    inputs: &WorkspaceReleaseInputs,
    filter: Option<HashSet<String>>,
) -> miette::Result<pnpm_versioning::ReleasePlan> {
    let assemble = |unpublished_dirs: HashSet<String>| {
        assemble_release_plan(
            &inputs.projects,
            workspace_dir,
            &inputs.intents,
            &inputs.ledger,
            Some(&config.versioning),
            &AssembleReleasePlanOptions {
                filter: filter.clone(),
                snapshot_suffix: None,
                enforce_workspace_protocol: true,
                unpublished_dirs,
            },
        )
    };
    let private_dirs = pnpm_versioning::unpublished_private_project_dirs(
        &inputs.projects,
        workspace_dir,
        Some(&config.versioning),
    )?;
    let unpublished_dirs = unpublished_release_dirs(
        &assemble(HashSet::new())?,
        &changelog::ReleaseRegistryOptions {
            config,
            published_names: &inputs.published_names,
            private_dirs: &private_dirs,
        },
    )
    .await?;
    Ok(assemble(unpublished_dirs)?)
}

fn workspace_release_inputs(
    config: &Config,
    workspace_dir: &Path,
) -> miette::Result<WorkspaceReleaseInputs> {
    let intents = read_change_intents(workspace_dir)?;
    let ledger = read_ledger(workspace_dir)?;
    let (projects, _) = discover_workspace_projects(workspace_dir, config)?;
    let engine_projects = to_engine_projects(&projects);
    let published_names = changelog::published_names(&projects);
    let notes_registries = changelog::notes_registries_by_name(config, &projects);
    Ok(WorkspaceReleaseInputs {
        intents,
        ledger,
        workspace_projects: projects,
        projects: engine_projects,
        published_names,
        notes_registries,
    })
}

impl PlannedWorkspaceRelease {
    async fn confirmed_published_versions(
        &self,
        config: &Config,
        workspace_dir: &Path,
    ) -> miette::Result<HashSet<String>> {
        confirmed_published_versions(
            config,
            workspace_dir,
            &self.published_names,
            &self.notes_registries,
        )
        .await
    }

    /// The releases bound for a registry that stores release notes, and
    /// the summary to go above their composed notes.
    fn notes_options(
        &self,
        config: &Config,
        workspace_dir: &Path,
        summary: Option<String>,
    ) -> miette::Result<pnpm_versioning::ReleaseNotesOptions> {
        // Read from each release's own manifest: same-named projects on
        // different version lines may publish to different registries.
        let registries: HashMap<String, String> = self.plan.releases
            .iter()
            .filter_map(|release| {
                let registry = changelog::notes_registry_of_dir(config, &release.root_dir)?;
                Some((release.dir.clone(), registry))
            })
            .collect();
        let unpublished_private = pnpm_versioning::unpublished_private_project_dirs(
            &self.projects,
            workspace_dir,
            Some(&config.versioning),
        )?;
        let stores_notes = registries
            .keys()
            .any(|dir| !unpublished_private.contains(dir))
            && pnpm_versioning::changelog_storage(Some(&config.versioning))
                == pnpm_versioning::ChangelogStorage::Registry;
        if summary.is_some() && !stores_notes {
            return Err(VersionError::ReleaseNotesWithoutRegistry.into());
        }
        Ok(pnpm_versioning::ReleaseNotesOptions { registries, summary })
    }

    /// A full (unfiltered) run garbage-collects the intent files an empty plan
    /// leaves behind: declined ("none"-only) intents and files a merge
    /// resurrected after every named package had already consumed them. A
    /// filtered run must not; "nothing pending in this scope" is no reason to
    /// delete prose belonging to packages outside the filter.
    async fn apply_empty_release(
        &self,
        args: &VersionArgs,
        config: &Config,
        workspace_dir: &Path,
    ) -> miette::Result<()> {
        if !args.dry_run && self.unfiltered {
            let confirmed = self.confirmed_published_versions(config, workspace_dir).await?;
            apply_release_plan(
                &self.plan,
                workspace_dir,
                &self.projects,
                &self.intents,
                Some(&config.versioning),
                &confirmed,
                &pnpm_versioning::ReleaseNotesOptions::default(),
            )?;
        }
        args.report_no_pending_changes();
        Ok(())
    }

    pub(super) async fn apply<Reporter: pnpm_reporter::Reporter>(
        self,
        args: &VersionArgs,
        config: &Config,
        (workspace_dir, dir): (&Path, &Path),
    ) -> miette::Result<()> {
        if self.plan.releases.is_empty() {
            return self.apply_empty_release(args, config, workspace_dir).await;
        }
        if args.dry_run {
            args.report_dry_run_release_plan(&self.plan);
            return Ok(());
        }

        let notes = self.notes_options(config, workspace_dir, args.release_notes_summary(dir)?)?;
        let confirmed = self.confirmed_published_versions(config, workspace_dir).await?;
        let Self {
            plan,
            projects: engine_projects,
            intents,
            ..
        } = self;
        run_release_lifecycle_hooks::<Reporter>("preversion", &plan.releases, config, dir)?;
        let applied = apply_release_plan(
            &plan,
            workspace_dir,
            &engine_projects,
            &intents,
            Some(&config.versioning),
            &confirmed,
            &notes,
        )?;
        run_release_lifecycle_hooks::<Reporter>("version", &plan.releases, config, dir)?;
        run_release_lifecycle_hooks::<Reporter>("postversion", &plan.releases, config, dir)?;

        args.report_applied_releases(&applied);
        Ok(())
    }
}

fn run_release_lifecycle_hooks<Reporter: pnpm_reporter::Reporter>(
    stage: &str,
    releases: &[pnpm_versioning::PlannedRelease],
    config: &Config,
    init_cwd: &Path,
) -> miette::Result<()> {
    for release in releases {
        let new_version =
            if stage == "preversion" { &release.version.current } else { &release.version.next };
        let change = VersionChange {
            name: release.name.clone(),
            current_version: release.version.current.clone(),
            new_version: new_version.clone(),
            path: release.root_dir.clone(),
            manifest_path: pnpm_workspace::project_manifest_path(&release.root_dir),
        };
        run_version_lifecycle_hook::<Reporter>(stage, &change, config, init_cwd, false)?;
    }
    Ok(())
}

impl VersionArgs {
    pub(super) async fn release_from_intents<Reporter: pnpm_reporter::Reporter>(
        &self,
        config: &Config,
        dir: &Path,
    ) -> miette::Result<()> {
        let Some(workspace_dir) = config.workspace_dir.clone() else {
            return Err(VersionError::ReleaseOutsideWorkspace.into());
        };

        self.check_working_tree(config, &workspace_dir, super::working_tree::Scope::Repository)?;

        let emit_requirement_warnings =
            (!self.dry_run).then_some(<Reporter as pnpm_reporter::Reporter>::emit as fn(&_));
        plan_workspace_release(config, &workspace_dir, emit_requirement_warnings)
            .await?
            .apply::<Reporter>(self, config, (&workspace_dir, dir))
            .await
    }

    /// The `--release-notes` summary, checked against the registry's
    /// content rules before anything is versioned.
    fn release_notes_summary(&self, dir: &Path) -> miette::Result<Option<String>> {
        let Some(value) = &self.release_notes else {
            return Ok(None);
        };
        let summary = crate::cli_args::release_notes::read_release_notes_arg(dir, value)?;
        pnpm_release_notes::validate_note(&summary)
            .map_err(miette::Report::new)
            .wrap_err("Release notes from --release-notes")?;
        Ok(Some(summary))
    }

    fn report_no_pending_changes(&self) {
        if self.json {
            pnpm_diagnostics::println!("[]");
        } else {
            pnpm_diagnostics::println!(r#"No pending changes. Record one with "pnpm change"."#);
        }
    }

    fn report_dry_run_release_plan(&self, plan: &pnpm_versioning::ReleasePlan) {
        if self.json {
            let planned: Vec<pnpm_versioning::AppliedRelease> = plan.releases
                .iter()
                .map(|release| pnpm_versioning::AppliedRelease {
                    name: release.name.clone(),
                    current_version: release.version.current.clone(),
                    new_version: release.version.next.clone(),
                })
                .collect();
            self.report_applied_releases(&planned);
            return;
        }
        pnpm_diagnostics::println!("{}", render_release_plan(plan));
    }

    fn report_applied_releases(&self, applied: &[pnpm_versioning::AppliedRelease]) {
        if self.json {
            pnpm_diagnostics::println!(
                "{}",
                serde_json::to_string_pretty(applied).expect("serialize applied releases"),
            );
            return;
        }

        use std::fmt::Write as _;
        let mut output = String::from("Versions applied:\n");
        for release in applied {
            writeln!(
                output,
                "{}: {} → {}",
                release.name, release.current_version, release.new_version,
            )
            .expect("write to string");
        }
        pnpm_diagnostics::println!("{output}");
    }
}
