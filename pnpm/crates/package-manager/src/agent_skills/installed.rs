use super::{
    AgentSkillsError,
    AgentSkillsState,
    RecordedSkills,
    SyncAgentSkills,
    agent_skills_dir_from_env,
    decide_sources,
    detected_agent_dirs,
    discovery::{
        SkillSource,
        discover_skill_sources,
    },
    links::canonical_recorded_entry,
    sync_or_record_pending,
    sync_with_other_links,
};
use crate::{
    SkillsPolicy,
    VersionPolicyError,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::Config;
use pnpm_lockfile::{
    LoadLockfileError,
    Lockfile,
};
use pnpm_modules_yaml::{
    Host,
    Modules,
    ReadModulesError,
    WriteModulesError,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    path::Path,
};

/// Errors from [`resync_installed_agent_skills`].
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum ResyncAgentSkillsError {
    #[diagnostic(transparent)]
    FindWorkspaceDir(#[error(source)] pnpm_workspace::FindWorkspaceDirError),

    #[diagnostic(transparent)]
    LoadLockfile(#[error(source)] LoadLockfileError),

    #[diagnostic(transparent)]
    ReadModules(#[error(source)] ReadModulesError),

    #[diagnostic(transparent)]
    WriteModules(#[error(source)] WriteModulesError),

    #[diagnostic(transparent)]
    Sync(#[error(source)] AgentSkillsError),
}

/// Reconcile the agent skills of what is installed under
/// `config.modules_dir` with `config`'s approvals, and record the result in
/// its `.modules.yaml`. For a command that changes approvals without
/// installing. Does nothing when nothing is installed.
pub fn resync_installed_agent_skills(
    config: &Config,
    manifest_dir: &Path,
) -> Result<(), ResyncAgentSkillsError> {
    let workspace_root = crate::install::lockfile_root_dir(config, manifest_dir)
        .map_err(ResyncAgentSkillsError::FindWorkspaceDir)?;
    resync_agent_skills_at(config, &workspace_root, None).map(drop)
}

/// Reconcile an active global group while preserving other groups' links.
pub fn resync_global_agent_skills(
    config: &Config,
    install_dir: &Path,
    other_links: &BTreeSet<String>,
) -> Result<(), ResyncAgentSkillsError> {
    resync_agent_skills(config, install_dir, None, other_links, |input, _| {
        sync_alongside_other_links(input, other_links)
    })
    .map(drop)
}

/// [`resync_installed_agent_skills`] for an install rooted at
/// `workspace_root`, reusing `current_lockfile` when the caller has loaded
/// it. Writes `.modules.yaml` only when the result differs from what it
/// records, and returns the approval keys of the packages whose skills
/// await approval.
pub(crate) fn resync_agent_skills_at(
    config: &Config,
    workspace_root: &Path,
    current_lockfile: Option<&Lockfile>,
) -> Result<Vec<String>, ResyncAgentSkillsError> {
    resync_agent_skills_dep_paths_at(config, workspace_root, current_lockfile)
        .map(|dep_paths| {
            dep_paths
                .iter()
                .map(|dep_path| crate::skill_approval_key(dep_path))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        })
}

/// Resync installed skills and return the dependency paths awaiting approval.
pub(crate) fn resync_agent_skills_dep_paths_at(
    config: &Config,
    workspace_root: &Path,
    current_lockfile: Option<&Lockfile>,
) -> Result<Vec<String>, ResyncAgentSkillsError> {
    let no_other_links = BTreeSet::new();
    resync_agent_skills(
        config,
        workspace_root,
        current_lockfile,
        &no_other_links,
        sync_recording_pending,
    )
}

/// When no lockfile exists and agent skills are turned off, prunes disabled
/// skill links and returns an empty pending state.
fn prune_disabled_skills_state(
    config: &Config,
    workspace_root: &Path,
    other_links: &BTreeSet<String>,
    modules: &Modules,
) -> Result<AgentSkillsState, ResyncAgentSkillsError> {
    let target_root = config.agent_skills_target_root.as_deref().unwrap_or(workspace_root);
    let canonical_other = if config.agent_skills_target_root.is_none() {
        other_links.clone()
    } else {
        canonical_entries(target_root, other_links)
    };
    super::prune_disabled_skills(
        config,
        target_root,
        modules.linked_skills.as_deref().unwrap_or_default(),
        &canonical_other,
    )
    .map_err(ResyncAgentSkillsError::Sync)
}

fn resync_agent_skills(
    config: &Config,
    workspace_root: &Path,
    current_lockfile: Option<&Lockfile>,
    other_links: &BTreeSet<String>,
    sync: impl FnOnce(&SyncAgentSkills<'_>, &Modules) -> Result<AgentSkillsState, AgentSkillsError>,
) -> Result<Vec<String>, ResyncAgentSkillsError> {
    let Some(modules) = pnpm_modules_yaml::read_modules_manifest::<Host>(&config.modules_dir)
        .map_err(ResyncAgentSkillsError::ReadModules)?
    else {
        return Ok(Vec::new());
    };

    let Some(lockfile) = current_lockfile else {
        let state = sync_installed_skills(config, workspace_root, lockfile, &modules, sync)?;
        return record_agent_skills_state(config, state, modules);
    };

    let loaded = Lockfile::load_current_from_install_state_dir(&config.install_state_dir)
        .map_err(ResyncAgentSkillsError::LoadLockfile)?;
    let Some(lockfile) = loaded.as_ref() else {
        if config.agent_skills_turned_off() {
            let state = prune_disabled_skills_state(config, workspace_root, other_links, &modules)?;
            return record_agent_skills_state(config, state, modules);
        }
        return Ok(Vec::new());
    };
    let state = sync_installed_skills(config, workspace_root, lockfile, &modules, sync)?;
    record_agent_skills_state(config, state, modules)
}

/// Records the synced skill state and persists the modules manifest when it changed.
fn record_agent_skills_state(
    config: &Config,
    state: AgentSkillsState,
    mut modules: Modules,
) -> Result<Vec<String>, ResyncAgentSkillsError> {
    let pending_dep_paths = state.pending.clone();
    if state.update_modules(&mut modules) {
        pnpm_modules_yaml::write_modules_manifest::<Host>(&config.modules_dir, modules)
            .map_err(ResyncAgentSkillsError::WriteModules)?;
    }
    Ok(pending_dep_paths)
}

fn sync_installed_skills(
    config: &Config,
    workspace_root: &Path,
    lockfile: &Lockfile,
    modules: &Modules,
    sync: impl FnOnce(&SyncAgentSkills<'_>, &Modules) -> Result<AgentSkillsState, AgentSkillsError>,
) -> Result<AgentSkillsState, ResyncAgentSkillsError> {
    let target_root = config.agent_skills_target_root.as_deref().unwrap_or(workspace_root);
    let input = SyncAgentSkills {
        config,
        workspace_root,
        lockfile,
        included: modules.included,
        linked: modules.linked_skills.as_deref().unwrap_or_default(),
        agent_dir: agent_skills_dir_from_env(),
        target_root,
        hoisted_locations: modules.hoisted_locations.as_ref(),
    };
    sync(&input, modules).map_err(ResyncAgentSkillsError::Sync)
}

fn sync_recording_pending(
    input: &SyncAgentSkills<'_>,
    modules: &Modules,
) -> Result<AgentSkillsState, AgentSkillsError> {
    sync_or_record_pending(
        input,
        &RecordedSkills {
            linked: modules.linked_skills.as_deref().unwrap_or_default(),
            has_unlinked_skills: modules.has_unlinked_skills.unwrap_or(false),
        },
    )
}

fn sync_alongside_other_links(
    input: &SyncAgentSkills<'_>,
    other_links: &BTreeSet<String>,
) -> Result<AgentSkillsState, AgentSkillsError> {
    if input.config.agent_skills_target_root.is_none() {
        return sync_with_other_links(input, other_links);
    }
    sync_with_other_links(input, &canonical_entries(input.target_root, other_links))
}

/// `entries` identified by their directories, as [`canonical_recorded_entry`]
/// does, dropping the ones outside `target_root`.
pub(super) fn canonical_entries<'entry, Canonical: FromIterator<String>>(
    target_root: &Path,
    entries: impl IntoIterator<Item = &'entry String>,
) -> Canonical {
    entries
        .into_iter()
        .filter_map(|entry| canonical_recorded_entry(target_root, entry))
        .collect()
}

/// Errors from [`skill_approval_options`].
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum SkillApprovalError {
    #[diagnostic(transparent)]
    FindWorkspaceDir(#[error(source)] pnpm_workspace::FindWorkspaceDirError),

    #[diagnostic(transparent)]
    LoadLockfile(#[error(source)] LoadLockfileError),

    #[diagnostic(transparent)]
    ReadModules(#[error(source)] ReadModulesError),

    #[diagnostic(transparent)]
    Policy(#[error(source)] VersionPolicyError),
}

/// The inputs of an agent-skills approval prompt: what each package
/// awaiting approval ships, and where skills can link at all.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SkillApprovalOptions {
    /// The skills each package awaiting approval ships, keyed by the
    /// package's approval key.
    pub skills_by_key: BTreeMap<String, Vec<String>>,
    /// The `skills.dirs` candidates detection yields at the workspace root,
    /// workspace-root-relative, sorted.
    pub detected_dirs: Vec<String>,
}

/// The inputs of an agent-skills approval prompt at the install rooted at
/// `manifest_dir`. Reads what is installed; links and records nothing.
pub fn skill_approval_options(
    config: &Config,
    manifest_dir: &Path,
) -> Result<SkillApprovalOptions, SkillApprovalError> {
    let workspace_root = crate::install::lockfile_root_dir(config, manifest_dir)
        .map_err(SkillApprovalError::FindWorkspaceDir)?;
    let Some(modules) = pnpm_modules_yaml::read_modules_manifest::<Host>(&config.modules_dir)
        .map_err(SkillApprovalError::ReadModules)?
    else {
        return Ok(SkillApprovalOptions::default());
    };
    let loaded;
    let lockfile = {
        loaded = Lockfile::load_current_from_install_state_dir(&config.install_state_dir)
            .map_err(SkillApprovalError::LoadLockfile)?;
        let Some(lockfile) = loaded.as_ref() else {
            return Ok(SkillApprovalOptions::default());
        };
        lockfile
    };
    let target_root =
        config.agent_skills_target_root.clone().unwrap_or_else(|| workspace_root.clone());
    let sources = discover_skill_sources(&SyncAgentSkills {
        config,
        workspace_root: &workspace_root,
        lockfile,
        included: modules.included,
        linked: &[],
        agent_dir: agent_skills_dir_from_env(),
        target_root: &target_root,
        hoisted_locations: modules.hoisted_locations.as_ref(),
    });
    let policy =
        SkillsPolicy::from_approvals(&config.allow_skills).map_err(SkillApprovalError::Policy)?;
    let (pending, _) = decide_sources(sources, &policy);
    Ok(SkillApprovalOptions {
        skills_by_key: pending_skills_by_key(pending),
        detected_dirs: detected_agent_dirs(&target_root),
    })
}

fn pending_skills_by_key(pending: Vec<SkillSource>) -> BTreeMap<String, Vec<String>> {
    let mut by_key: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for source in pending {
        let names = by_key.entry(source.approval_key).or_default();
        for skill in source.skills {
            names.insert(skill.name);
        }
    }
    by_key
        .into_iter()
        .map(|(key, names)| (key, names.into_iter().collect()))
        .collect()
}

#[cfg(test)]
mod tests;
