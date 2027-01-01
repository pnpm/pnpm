use super::{
    Capabilities,
    CapabilitySelection,
    package_choices,
    pending_permissions,
};
use crate::cli_args::approve_builds::retain_builds_awaiting_approval;
use pnpm_config::Config;
use std::{
    collections::BTreeMap,
    path::{
        Path,
        PathBuf,
    },
};

#[derive(Debug, derive_more::Display, derive_more::Error, miette::Diagnostic)]
#[display("Some dependencies have permissions awaiting approval")]
#[diagnostic(code(ERR_PNPM_PERMISSIONS_PENDING))]
pub(crate) struct PermissionsPending {
    #[help]
    help: &'static str,
}

pub(crate) fn check_pending_permissions(
    config: &Config,
    manifest_dir: &Path,
) -> miette::Result<()> {
    let undecided = undecided_permissions(config, manifest_dir, &CapabilitySelection::of(&[]))?;
    if undecided.is_empty() {
        pnpm_diagnostics::println!("No packages are awaiting approval");
        return Ok(());
    }
    pnpm_diagnostics::println!("Packages awaiting approval:\n  {}", package_rows(&undecided));
    Err(PermissionsPending { help: r#"Run "pnpm approve" to review them."# }.into())
}

/// [`check_pending_permissions`] for each of `projects`, given as directory
/// and manifest name, in a workspace whose projects keep their own lockfiles.
pub(crate) fn check_projects_pending_permissions(
    config: &Config,
    workspace_root: &Path,
    projects: &[(PathBuf, Option<String>)],
) -> miette::Result<()> {
    let mut found = false;
    let selection = CapabilitySelection::of(&[]);
    for (project_dir, name) in projects {
        let mut project_config = config.clone();
        project_config.anchor_dedicated_project(project_dir, name.as_deref());
        let undecided = undecided_permissions(&project_config, project_dir, &selection)?;
        if undecided.is_empty() {
            continue;
        }
        found = true;
        pnpm_diagnostics::println!(
            "Packages awaiting approval in {}:\n  {}",
            pnpm_workspace::importer_id_from_root_dir(workspace_root, project_dir),
            package_rows(&undecided),
        );
    }
    if found {
        let help = r#"Run "pnpm approve" in each listed project to review them."#;
        return Err(PermissionsPending { help }.into());
    }
    pnpm_diagnostics::println!("No packages are awaiting approval");
    Ok(())
}

/// What the dependencies installed for `manifest_dir` request without a
/// decision.
pub(super) fn undecided_permissions(
    config: &Config,
    manifest_dir: &Path,
    selection: &CapabilitySelection,
) -> miette::Result<BTreeMap<String, Capabilities>> {
    let mut pending = pending_permissions(config)?;
    pending.exclude_requests(config, retain_builds_awaiting_approval)?;
    if selection.contains(pnpm_config::PermissionCapability::Build) {
        pending.include_deferred_builds(config)?;
    }
    if selection.contains(pnpm_config::PermissionCapability::Skills) {
        pending.include_installed_skills(config, manifest_dir)?;
    }
    selection.retain_in(&mut pending.by_package);
    Ok(pending.by_package)
}

fn package_rows(pending: &BTreeMap<String, Capabilities>) -> String {
    package_choices(pending)
        .into_iter()
        .map(|(_, row)| row)
        .collect::<Vec<_>>()
        .join("\n  ")
}
