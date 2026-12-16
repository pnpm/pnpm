mod lockfile_selection;

use super::{
    DedicatedProjectRuns,
    DedicatedProjects,
    InstallFamilyPlan,
    InstallFamilySelection,
    RootExclusion,
    State,
    anchor_active_project,
    select_install_family_plan,
};
use crate::cli_args::fetch::FetchArgs;
use miette::Context;
use pnpm_config::Config;
use pnpm_lockfile::LazyLockfile;
use pnpm_reporter::Reporter;
use std::path::Path;

pub(crate) async fn run_fetch<Rep: Reporter + 'static>(
    args: FetchArgs,
    config: &'static Config,
    manifest_path: &Path,
) -> miette::Result<()> {
    let is_filtered = !config.filter.is_empty() || !config.filter_prod.is_empty();
    if config.recursive && config.shares_one_lockfile() && is_filtered {
        return fetch_filtered_shared_lockfile::<Rep>(args, config, manifest_path).await;
    }
    if config.recursive && !config.shares_one_lockfile() {
        let prefix = manifest_path.parent().expect("manifest path always has a parent dir");
        // Fetching a lockfile does not require sibling projects to finish first.
        let recursive_sort = false;
        if let InstallFamilyPlan::PerProject(projects) = select_install_family_plan::<Rep>(
            config,
            prefix,
            manifest_path,
            recursive_sort,
            RootExclusion::Never,
        )? {
            return fetch_dedicated_projects::<Rep>(args, config, *projects).await;
        }
    }
    fetch_active_lockfile::<Rep>(args, config, manifest_path).await
}

async fn fetch_filtered_shared_lockfile<Rep: Reporter + 'static>(
    args: FetchArgs,
    config: &'static Config,
    manifest_path: &Path,
) -> miette::Result<()> {
    let prefix = manifest_path.parent().expect("manifest path always has a parent dir");
    let lazy_lockfile = State::lazy_lockfile(config, manifest_path, true);
    let selection =
        select_shared_lockfile_fetch::<Rep>(&lazy_lockfile, config, prefix, manifest_path)?;
    if selection.as_ref().is_some_and(|selection| selection.selected_dirs.is_empty()) {
        return Ok(());
    }
    let state = State::init_with_lockfile(manifest_path.to_path_buf(), config, lazy_lockfile)
        .wrap_err("initialize the state")?;
    match selection {
        Some(selection) => args.run_selected::<Rep>(state, &selection).await,
        None => args.run::<Rep>(state).await,
    }
}

fn select_shared_lockfile_fetch<Rep: Reporter>(
    lazy_lockfile: &LazyLockfile,
    config: &Config,
    prefix: &Path,
    manifest_path: &Path,
) -> miette::Result<Option<InstallFamilySelection>> {
    match lazy_lockfile
        .get()
        .map_err(miette::Report::new)
        .wrap_err("reading pnpm-lock.yaml")?
    {
        Some(lockfile)
            if !lockfile_selection::all_importer_manifests_exist(
                lockfile,
                config.lockfile_dir_for(prefix),
            ) =>
        {
            lockfile_selection::select_lockfile_importers::<Rep>(
                lockfile,
                config,
                prefix,
                manifest_path,
            )
            .map(Some)
        }
        _ => match select_install_family_plan::<Rep>(
            config,
            prefix,
            manifest_path,
            false,
            RootExclusion::Never,
        )? {
            InstallFamilyPlan::Shared(selection) => Ok(Some(*selection)),
            InstallFamilyPlan::Single | InstallFamilyPlan::PerProject(_) => Ok(None),
        },
    }
}

async fn fetch_dedicated_projects<Rep: Reporter + 'static>(
    args: FetchArgs,
    config: &'static Config,
    projects: DedicatedProjects,
) -> miette::Result<()> {
    DedicatedProjectRuns {
        config,
        projects,
        require_lockfile: true,
        http_client: Some(State::new_http_client(config)?),
        prune_excludes: false,
        sync_injected_deps: false,
        pipelined: false,
    }
    .run::<Rep, _, _>(|state| {
        let args = args.clone();
        Box::pin(args.run::<Rep>(state))
    })
    .await
}

async fn fetch_active_lockfile<Rep: Reporter + 'static>(
    args: FetchArgs,
    config: &'static Config,
    manifest_path: &Path,
) -> miette::Result<()> {
    let config = if !config.shares_one_lockfile() && config.workspace_dir.is_some() {
        let mut config = config.clone();
        anchor_active_project(&mut config, manifest_path);
        config.leak()
    } else {
        config
    };
    let state =
        State::init(manifest_path.to_path_buf(), config, true).wrap_err("initialize the state")?;
    args.run::<Rep>(state).await
}
