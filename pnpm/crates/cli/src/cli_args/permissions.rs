pub(crate) mod decisions;
pub(crate) mod render;

pub(crate) use decisions::Approval;
pub(crate) use render::{
    PermissionStatus,
    render_permissions,
};
pub(crate) use selection::{
    ApproveCommand,
    CapabilitySelection,
};

mod global_approvals;
mod named_approval;
mod repository_scope;
mod selection;
mod skills_review;

use crate::{
    cli_args::{
        approve_builds::{
            ApprovalStore,
            ApproveBuildsError,
            disambiguated_labels,
            retain_builds_awaiting_approval,
            retain_undecided_builds,
            validate_params,
        },
        ignored_builds::{
            IgnoredBuildsScan,
            get_automatically_ignored_builds,
        },
        rebuild::{
            RebuildSelection,
            run_rebuild,
        },
    },
    confirm_prompt::PromptAvailability,
    state::State,
};
use clap::{
    Args,
    Subcommand,
};
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_config::{
    Config,
    PermissionCapability,
};
use pnpm_deps_restorer::AllowBuildPolicy;
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
};
use pnpm_package_manager::{
    allow_build_key_from_ignored_build,
    resync_installed_agent_skills,
    skill_approval_key,
};
use pnpm_reporter::Reporter;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// Review what dependencies may do: run build scripts (`build`) and provide
/// agent skills (`skills`). With no subcommand, lists the decisions and what
/// awaits approval.
#[derive(Debug, Args)]
pub struct PermissionsArgs {
    #[clap(subcommand)]
    pub command: Option<PermissionsCommand>,
}

#[derive(Debug, Subcommand)]
pub enum PermissionsCommand {
    /// Approve or deny what the dependencies awaiting approval may do.
    Approve(ApproveArgs),
    /// List the decisions in pnpm-workspace.yaml and what awaits approval.
    #[clap(visible_alias = "ls")]
    List(ListArgs),
    /// Fail when dependencies have permissions awaiting approval.
    Check,
}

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
    let undecided = undecided_permissions(config, manifest_dir)?;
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
    for (project_dir, name) in projects {
        let mut project_config = config.clone();
        project_config.anchor_dedicated_project(project_dir, name.as_deref());
        let undecided = undecided_permissions(&project_config, project_dir)?;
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
fn undecided_permissions(
    config: &Config,
    manifest_dir: &Path,
) -> miette::Result<BTreeMap<String, Capabilities>> {
    let mut pending = pending_permissions(config)?;
    pending.exclude_requests(config, retain_builds_awaiting_approval)?;
    pending.include_deferred_builds(config)?;
    pending.include_installed_skills(config, manifest_dir)?;
    Ok(pending.by_package)
}

fn package_rows(pending: &BTreeMap<String, Capabilities>) -> String {
    package_choices(pending)
        .into_iter()
        .map(|(_, row)| row)
        .collect::<Vec<_>>()
        .join("\n  ")
}

/// List the decisions in pnpm-workspace.yaml and what awaits approval.
#[derive(Debug, Args)]
pub struct ListArgs {
    /// List only these capabilities: `build` or `skills`.
    #[clap(long = "capability", value_name = "CAPABILITY", value_delimiter = ',', value_parser = selection::capability_parser())]
    pub capabilities: Vec<PermissionCapability>,

    /// List only the packages with these statuses: `granted`, `denied`, or
    /// `pending`.
    #[clap(long = "status", value_name = "STATUS", value_delimiter = ',', value_enum)]
    pub statuses: Vec<PermissionStatus>,
}

/// Approve or deny what dependencies may do: run build scripts and provide
/// agent skills.
#[derive(Debug, Args)]
pub struct ApproveArgs {
    /// Packages to approve (`<pkg>`) or deny (`!<pkg>`). A package is
    /// approved or denied for everything it requests. To approve a package
    /// with no pending request, pass `--capability` or select its
    /// permissions interactively. With no packages, choose the pending
    /// packages interactively, then choose which of their skills to
    /// approve. To approve a Git package across updates, select its
    /// repository in the prompt or pass `<name>@<git-url>` without a
    /// commit.
    pub packages: Vec<String>,

    /// Approve everything awaiting approval without interactive prompts.
    #[clap(long)]
    pub all: bool,

    /// Approve permissions for globally installed packages.
    #[clap(short = 'g', long)]
    pub global: bool,

    /// Decide only these capabilities: `build` or `skills`. A named package
    /// with no pending request is approved or denied for them without a
    /// prompt.
    #[clap(long = "capability", value_name = "CAPABILITY", value_delimiter = ',', value_parser = selection::capability_parser())]
    pub capabilities: Vec<PermissionCapability>,

    #[clap(skip)]
    pub(crate) command: ApproveCommand,
}

type Capabilities = BTreeSet<PermissionCapability>;

/// What awaits approval, by the key a package is approved under.
pub(crate) struct PendingPermissions {
    pub(crate) by_package: BTreeMap<String, Capabilities>,
    scan: IgnoredBuildsScan,
}

impl PendingPermissions {
    /// Keep approved builds that still need rebuilding and drop settled skills.
    fn exclude_settled_requests(&mut self, config: &Config) -> miette::Result<()> {
        self.exclude_requests(config, retain_undecided_builds)
    }

    /// Keep only requests that still need a decision.
    fn exclude_requests(
        &mut self,
        config: &Config,
        retain_builds: impl Fn(
            &mut Vec<String>,
            Option<&pnpm_modules_yaml::Modules>,
            &Config,
        ) -> miette::Result<()>,
    ) -> miette::Result<()> {
        let mut undecided: Vec<String> = self.by_package
            .iter()
            .filter(|(_, capabilities)| capabilities.contains(&PermissionCapability::Build))
            .map(|(pkg, _)| pkg.clone())
            .collect();

        retain_builds(&mut undecided, self.scan.modules_manifest.as_ref(), config)?;

        let skills_policy = pnpm_deps_restorer::SkillsPolicy::from_approvals(&config.allow_skills)
            .map_err(miette::Report::new)?;
        let undecided_skills = self.scan.modules_manifest
            .iter()
            .flat_map(|modules| modules.pending_skills.iter().flatten())
            .filter(|dep_path| skills_policy.check(dep_path.as_str()).is_none())
            .map(pnpm_modules_yaml::DepPath::as_str)
            .map(skill_approval_key)
            .collect::<BTreeSet<_>>();
        let skills_off = config.agent_skills_turned_off();
        self.by_package.retain(|pkg, capabilities| {
            if !undecided.contains(pkg) {
                capabilities.remove(&PermissionCapability::Build);
            }
            if skills_off || !undecided_skills.contains(pkg) {
                capabilities.remove(&PermissionCapability::Skills);
            }
            !capabilities.is_empty()
        });
        Ok(())
    }

    fn include_installed_skills(
        &mut self,
        config: &Config,
        manifest_dir: &Path,
    ) -> miette::Result<()> {
        if config.agent_skills_turned_off() {
            return Ok(());
        }
        for package in pnpm_package_manager::skill_approval_options(config, manifest_dir)
            .map_err(miette::Report::new)?
            .skills_by_key
            .into_keys()
        {
            self.by_package
                .entry(package)
                .or_default()
                .insert(PermissionCapability::Skills);
        }
        Ok(())
    }

    /// Add the dependency builds an `--ignore-scripts` install deferred
    /// without consulting the build policy, while no decision covers them.
    /// [`is_project_entry`] leaves out a project's own deferred scripts.
    fn include_deferred_builds(&mut self, config: &Config) -> miette::Result<()> {
        let has_deferred = self.scan.modules_manifest
            .as_ref()
            .is_some_and(|modules| !modules.pending_builds.is_empty());
        if !has_deferred {
            return Ok(());
        }
        let current = Lockfile::load_current_from_install_state_dir(&config.install_state_dir)
            .into_diagnostic()
            .wrap_err("Loading the installed lockfile")?;
        self.include_deferred_builds_outside(config, current.as_ref())
    }

    /// [`Self::include_deferred_builds`], leaving out the projects of
    /// `current`. Without it, project entries are included too.
    fn include_deferred_builds_outside(
        &mut self,
        config: &Config,
        current: Option<&Lockfile>,
    ) -> miette::Result<()> {
        let Some(modules) = self.scan.modules_manifest.as_ref() else { return Ok(()) };
        let policy = AllowBuildPolicy::from_config(config).into_diagnostic()?;
        let undecided = modules.pending_builds
            .iter()
            .filter(|entry| !is_project_entry(current, entry))
            .filter(|dep_path| {
                policy
                    .check(pnpm_deps_path::remove_suffix(dep_path))
                    .is_none()
            });
        for dep_path in undecided {
            self.by_package
                .entry(allow_build_key_from_ignored_build(dep_path))
                .or_default()
                .insert(PermissionCapability::Build);
        }
        Ok(())
    }
}

/// Whether a `pendingBuilds` entry is an importer id of the installed
/// lockfile. An entry that also names an installed package counts as a
/// dependency.
fn is_project_entry(current: Option<&Lockfile>, entry: &str) -> bool {
    let Some(current) = current.filter(|current| current.importers.contains_key(entry)) else {
        return false;
    };
    let Ok(key) = entry.parse::<PackageKey>() else { return true };
    let is_snapshot = current.snapshots
        .as_ref()
        .is_some_and(|snapshots| snapshots.contains_key(&key));
    let is_package = current.packages
        .as_ref()
        .is_some_and(|packages| packages.contains_key(&key.without_peer()));
    !is_snapshot && !is_package
}

/// Read the pending build scripts and agent skills from `.modules.yaml`.
pub(crate) fn pending_permissions(config: &Config) -> miette::Result<PendingPermissions> {
    let scan = get_automatically_ignored_builds(config)?;
    Ok(PendingPermissions { by_package: recorded_requests(&scan), scan })
}

/// The requests an install recorded as awaiting approval, by approval key.
fn recorded_requests(scan: &IgnoredBuildsScan) -> BTreeMap<String, Capabilities> {
    let mut by_package: BTreeMap<String, Capabilities> = BTreeMap::new();
    for name in scan.names.iter().flatten() {
        by_package
            .entry(name.clone())
            .or_default()
            .insert(PermissionCapability::Build);
    }
    let pending_skills = scan.modules_manifest
        .iter()
        .flat_map(|modules| modules.pending_skills.iter().flatten());
    for dep_path in pending_skills {
        by_package
            .entry(skill_approval_key(dep_path.as_str()))
            .or_default()
            .insert(PermissionCapability::Skills);
    }
    by_package
}

use self::{
    named_approval::{
        NamedRequests,
        named_approval,
    },
    skills_review::review_skills,
};
use decisions::{
    add_node_peers_to_decided_builds,
    capability_list,
    clear_decided,
    decisions_by_approval,
    decisions_for_all,
    pending_builds_approved,
    write_decisions,
};

impl ApproveArgs {
    /// Decide, write the decisions to `pnpm-workspace.yaml`, clear them
    /// from `.modules.yaml`, link the approved agent skills, and rebuild the
    /// packages approved to build.
    pub async fn run<Reporter: self::Reporter + 'static>(
        self,
        dir: &Path,
        config: &'static Config,
        manifest_path: &Path,
    ) -> miette::Result<()> {
        validate_params(&self.packages, self.all)?;
        if self.global {
            return self.run_global::<Reporter>(config).await;
        }
        let manifest_dir = manifest_path.parent().unwrap_or(dir);
        let pending = self.pending(config, manifest_dir)?;
        if pending.by_package.is_empty() && self.packages.is_empty() {
            pnpm_diagnostics::println!("There are no packages awaiting approval");
            return Ok(());
        }
        let Some(approval) = self.decide_pending::<Reporter>(&pending, config, manifest_dir)?
        else {
            return Ok(());
        };
        let settings_dir = config.workspace_dir.clone().unwrap_or_else(|| dir.to_path_buf());
        if !approval.skills_dirs.is_empty() {
            ApprovalStore::Workspace(&settings_dir)
                .write_skills_dirs(config, &approval.skills_dirs)?;
        }
        write_decisions(&settings_dir, &approval.decisions)?;
        add_node_peers_to_decided_builds(config, &settings_dir, &approval.decisions)?;
        clear_decided(pending.scan, &approval.decisions)?;

        let approved_config =
            ApprovalStore::Workspace(&settings_dir).config_with_approvals(config)?;
        if approval.decisions.values().any(|decided| decided.skills.is_some()) {
            resync_installed_agent_skills(approved_config, manifest_dir)?;
        }
        let build_packages = pending_builds_approved(&approval.decisions, &pending.by_package);
        if build_packages.is_empty() {
            return Ok(());
        }
        let rebuild_state = State::init(manifest_path.to_path_buf(), approved_config, true)
            .wrap_err("initialize the rebuild state")?;
        let selection =
            RebuildSelection { snapshots: None, names: Some(build_packages), projects: Vec::new() };
        Box::pin(run_rebuild::<Reporter>(&rebuild_state, selection, None)).await
    }

    fn pending(&self, config: &Config, manifest_dir: &Path) -> miette::Result<PendingPermissions> {
        let mut pending = pending_permissions(config)?;
        if self.packages.is_empty() {
            pending.exclude_settled_requests(config)?;
        }
        let selection = self.selection();
        if selection.contains(PermissionCapability::Build) {
            if self.only_denies() {
                // A denial must be saved even when the lockfile is unreadable.
                pending.include_deferred_builds_outside(config, None)?;
            } else {
                pending.include_deferred_builds(config)?;
            }
        }
        // A named run decides what the user names, so rediscovered skills
        // must not narrow the capabilities a bare-name decision covers.
        if self.packages.is_empty() && selection.contains(PermissionCapability::Skills) {
            pending.include_installed_skills(config, manifest_dir)?;
        }
        selection.retain_in(&mut pending.by_package);
        Ok(pending)
    }

    fn only_denies(&self) -> bool {
        !self.packages.is_empty()
            && self.packages
                .iter()
                .all(|param| param.starts_with('!'))
    }

    pub(super) fn selection(&self) -> CapabilitySelection {
        CapabilitySelection::of(&self.capabilities)
    }

    pub(super) fn non_interactive_error(&self) -> miette::Report {
        match self.command {
            ApproveCommand::Approve => ApproveNonInteractive.into(),
            ApproveCommand::ApproveBuilds => ApproveBuildsError::NonInteractive.into(),
        }
    }

    fn decide_pending<Reporter: self::Reporter>(
        &self,
        pending: &PendingPermissions,
        config: &'static Config,
        manifest_dir: &Path,
    ) -> miette::Result<Option<Approval>> {
        if self.packages.is_empty() {
            return self.decide::<Reporter>(&pending.by_package, config, manifest_dir);
        }
        named_approval::<Reporter>(
            &self.packages,
            NamedRequests {
                pending: &pending.by_package,
                recorded: &recorded_requests(&pending.scan),
            },
            &self.selection(),
            PromptAvailability::detect(config.ci),
        )
    }

    fn decide<Reporter: self::Reporter>(
        &self,
        pending: &BTreeMap<String, Capabilities>,
        config: &'static Config,
        manifest_dir: &Path,
    ) -> miette::Result<Option<Approval>> {
        self.decide_with_prompt::<Reporter>(
            pending,
            config,
            manifest_dir,
            PromptAvailability::detect(config.ci),
        )
    }

    fn decide_with_prompt<Reporter: self::Reporter>(
        &self,
        pending: &BTreeMap<String, Capabilities>,
        config: &'static Config,
        manifest_dir: &Path,
        prompt: PromptAvailability,
    ) -> miette::Result<Option<Approval>> {
        if !self.packages.is_empty() {
            let requests = NamedRequests::all_recorded(pending);
            return named_approval::<Reporter>(&self.packages, requests, &self.selection(), prompt);
        }
        if self.all {
            return Ok(Some(Approval {
                decisions: decisions_for_all(pending),
                skills_dirs: Vec::new(),
            }));
        }
        if pending.is_empty() {
            return Ok(None);
        }
        if !prompt.is_available() {
            return Err(self.non_interactive_error());
        }
        let Some(approved) = repository_scope::prompt_for_packages(pending)? else {
            return Ok(None);
        };
        let pending = repository_scope::group_requests(pending.clone(), &approved);
        let Some(review) = review_skills(config, manifest_dir, &approved, &pending)? else {
            return Ok(None);
        };
        let decisions = decisions_by_approval(&approved, &pending, &review.skills_by_package);
        Ok(Some(Approval { decisions, skills_dirs: review.dirs }))
    }
}

/// Offer the permissions an install left pending, limited to `capabilities`
/// (every capability when empty).
pub(crate) async fn prompt_approve_install_permissions<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    install_dir: &Path,
    store: ApprovalStore<'_>,
    capabilities: &[PermissionCapability],
) -> miette::Result<&'static Config> {
    let auto_approve = std::env::var("PNPM_AUTO_APPROVE_BUILDS_FOR_TESTS").as_deref() == Ok("1");
    if !auto_approve && !PromptAvailability::detect(config.ci).is_available() {
        return Ok(config);
    }
    let args = ApproveArgs {
        packages: Vec::new(),
        all: auto_approve,
        global: false,
        capabilities: capabilities.to_vec(),
        command: ApproveCommand::Approve,
    };
    let mut pending = pending_permissions(config)?;
    args.selection().retain_in(&mut pending.by_package);
    pending.exclude_settled_requests(config)?;
    if pending.by_package.is_empty() {
        return Ok(config);
    }
    let Some(approval) = args.decide::<Reporter>(&pending.by_package, config, install_dir)? else {
        return Ok(config);
    };
    if !approval.skills_dirs.is_empty() {
        store.write_skills_dirs(config, &approval.skills_dirs)?;
    }
    store.write_permission_decisions(&approval.decisions)?;
    clear_decided(pending.scan, &approval.decisions)?;

    let approved_config = store.config_with_approvals(config)?;
    let build_packages = pending_builds_approved(&approval.decisions, &pending.by_package);
    if !build_packages.is_empty() {
        let rebuild_state = State::init(install_dir.join("package.json"), approved_config, true)
            .wrap_err("initialize the install approval state")?;
        let selection =
            RebuildSelection { snapshots: None, names: Some(build_packages), projects: Vec::new() };
        run_rebuild::<Reporter>(&rebuild_state, selection, None).await?;
    }
    Ok(approved_config)
}

pub(crate) fn package_choices(pending: &BTreeMap<String, Capabilities>) -> Vec<(String, String)> {
    let labels = disambiguated_labels(pending.keys().map(String::as_str));
    pending
        .iter()
        .map(|(pkg, capabilities)| {
            (pkg.clone(), format!("{}  {}", labels[pkg.as_str()], capability_list(capabilities)))
        })
        .collect()
}

#[derive(Debug, derive_more::Display, derive_more::Error, miette::Diagnostic)]
#[display(r#""pnpm approve" without package arguments or --all requires an interactive terminal"#)]
#[diagnostic(
    code(ERR_PNPM_APPROVE_NON_INTERACTIVE),
    help(
        r#"Run "pnpm approve" in an interactive terminal outside CI, pass --all, or pass the package names to approve (<pkg>) or deny (!<pkg>)."#
    )
)]
pub(super) struct ApproveNonInteractive;

#[cfg(test)]
mod tests;
