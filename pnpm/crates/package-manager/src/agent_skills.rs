//! Agent skills shipped by direct dependencies.
//!
//! A skill is a directory holding a `SKILL.md`, directly under the
//! package's `skills/` or inside category directories below it. pnpm never
//! reads a skill: it finds the directories, records the packages whose
//! skills await approval, and links the approved ones into the project's
//! agent skill directories. A skill is linked under its own name, so
//! agents can invoke it as the skill's ID; when two approved packages ship
//! the same skill name, or the name is already taken in an agent skill
//! directory, the entry is `pnpm-<package>-<skill>` instead.

pub(crate) use installed::resync_agent_skills_dep_paths_at;
pub use installed::{
    ResyncAgentSkillsError,
    SkillApprovalError,
    SkillApprovalOptions,
    resync_global_agent_skills,
    resync_installed_agent_skills,
    skill_approval_options,
};
pub use links::prune_agent_skill_links;
pub use targets::{
    agent_skills_dir_from_env,
    detected_agent_dirs,
};

/// Whether an install whose tree is up to date still has agent skills to
/// link, because an approved skill's target directories changed since the
/// links in `.modules.yaml` were made. Reads nothing unless a skill is
/// approved.
pub(crate) fn agent_skill_targets_changed(config: &Config, workspace_root: &Path) -> bool {
    if config.agent_skills_disabled
        || !config.allow_skills.values().any(SkillsPermission::links_any)
    {
        return false;
    }
    let Ok(Some(modules)) =
        pnpm_modules_yaml::read_modules_layout::<pnpm_modules_yaml::Host>(&config.modules_dir)
    else {
        return false;
    };
    let linked = modules.linked_skills.unwrap_or_default();
    (!linked.is_empty() || modules.has_unlinked_skills.unwrap_or(false))
        && targets::targets_changed(
            config,
            config.agent_skills_target_root.as_deref().unwrap_or(workspace_root),
            agent_skills_dir_from_env(),
            &linked,
        )
}

mod discovery;
mod gitignore;
mod installed;
mod links;
mod targets;

use crate::{
    SkillsPolicy,
    VersionPolicyError,
};
use derive_more::{
    Display,
    Error,
};
use discovery::{
    Skill,
    SkillSource,
    discover_skill_sources,
    local_identity::{
        DIGEST_HEX_LEN,
        MAX_SKILL_ENTRY_BYTES,
        dedup_approved_local_copies,
        disambiguate_local_segments,
        truncate_utf8,
    },
};
use links::{
    is_occupied,
    prune,
    reconcile_links,
};
use miette::Diagnostic;
use pnpm_config::{
    Config,
    SkillsPermission,
};
use pnpm_lockfile::Lockfile;
use pnpm_modules_yaml::IncludedDependencies;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        btree_map,
    },
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// The prefix of every entry pnpm links into an agent skill directory.
pub const AGENT_SKILL_LINK_PREFIX: &str = "pnpm-";

/// What [`sync_agent_skills`] reconciles.
pub struct SyncAgentSkills<'a> {
    pub config: &'a Config,
    pub workspace_root: &'a Path,
    /// The lockfile of what is installed. Its importers name the direct
    /// dependencies.
    pub lockfile: &'a Lockfile,
    pub included: IncludedDependencies,
    /// The entries a previous sync linked, as recorded in `.modules.yaml`.
    pub linked: &'a [String],
    /// The agent skill directory of the agent running pnpm, from
    /// [`agent_skills_dir_from_env`].
    pub agent_dir: Option<&'a str>,
    /// Root directory where skills are linked. Defaults to
    /// `workspace_root`. Global installs pass the user home directory.
    pub target_root: &'a Path,
    /// Where the hoisted linker placed each dep path, as recorded in
    /// `.modules.yaml`. Read only under that linker.
    pub hoisted_locations: Option<&'a BTreeMap<String, Vec<String>>>,
}

/// The agent skills state to record in `.modules.yaml`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AgentSkillsState {
    /// The depPaths of the direct dependencies whose skills await
    /// approval, sorted.
    pub pending: Vec<String>,
    /// The linked entries, relative to the workspace root, sorted.
    pub linked: Vec<String>,
    /// Whether approved skills await a target directory.
    pub has_unlinked_skills: bool,
}

impl AgentSkillsState {
    /// The keys `permissions` approves the pending packages under, sorted.
    #[must_use]
    pub fn pending_keys(&self) -> Vec<String> {
        self.pending
            .iter()
            .map(|dep_path| crate::skill_approval_key(dep_path))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub(crate) fn update_modules(self, modules: &mut pnpm_modules_yaml::Modules) -> bool {
        let pending = (!self.pending.is_empty()).then(|| {
            self.pending
                .into_iter()
                .map(Into::into)
                .collect()
        });
        let linked = (!self.linked.is_empty()).then_some(self.linked);
        let unlinked = self.has_unlinked_skills.then_some(true);
        if modules.pending_skills == pending
            && modules.linked_skills == linked
            && modules.has_unlinked_skills == unlinked
        {
            return false;
        }
        modules.pending_skills = pending;
        modules.linked_skills = linked;
        modules.has_unlinked_skills = unlinked;
        true
    }
}

/// Tell the user which packages' skills await approval, by their short
/// label ([`crate::short_package_label`]) rather than the dep path: the approval
/// key of a git package is a URL. Peer variants of one package dedupe to
/// one label.
pub(crate) fn report_pending_skills<Reporter: pnpm_reporter::Reporter>(dep_paths: Vec<String>) {
    if dep_paths.is_empty() {
        return;
    }
    let package_names: BTreeSet<String> = dep_paths
        .into_iter()
        .map(|dep_path| crate::short_package_label(dep_path.as_str()))
        .collect();
    Reporter::emit(&pnpm_reporter::LogEvent::PendingSkills(pnpm_reporter::PendingSkillsLog {
        level: pnpm_reporter::LogLevel::Debug,
        package_names: package_names.into_iter().collect(),
    }));
}

/// Errors from [`sync_agent_skills`].
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum AgentSkillsError {
    #[display("The agent skills of {first} and {second} would both be linked as {name}")]
    #[diagnostic(
        code(ERR_PNPM_AGENT_SKILL_NAME_COLLISION),
        help("Deny the skills of one of the packages in the permissions setting.")
    )]
    NameCollision { name: String, first: String, second: String },

    #[display(
        "Cannot link an agent skill at {path:?}, because pnpm did not create the entry already there"
    )]
    #[diagnostic(
        code(ERR_PNPM_AGENT_SKILL_PATH_OCCUPIED),
        help(
            "Remove the entry, or name other agent skill directories in the skills.dirs setting."
        )
    )]
    Occupied {
        #[error(not(source))]
        path: PathBuf,
    },

    #[display("Failed to update the agent skill entry at {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_AGENT_SKILL_LINK))]
    Io { path: PathBuf, source: io::Error },

    #[diagnostic(transparent)]
    Policy(#[error(source)] VersionPolicyError),
}

/// Link the approved skills of the direct dependencies, prune the entries
/// that are no longer approved or targeted, and report the packages whose
/// skills await approval.
pub fn sync_agent_skills(
    input: &SyncAgentSkills<'_>,
) -> Result<AgentSkillsState, AgentSkillsError> {
    sync_with_other_links(input, &BTreeSet::new())
}

/// What `.modules.yaml` records about the links of a previous sync.
pub(crate) struct RecordedSkills<'a> {
    pub linked: &'a [String],
    pub has_unlinked_skills: bool,
}

/// [`sync_agent_skills`] for a caller that does not know the links of other
/// global groups. Global groups share one target root, so there it leaves
/// the links as `recorded` and records only the pending skills;
/// [`resync_global_agent_skills`] reconciles the links after activation.
pub(crate) fn sync_or_record_pending(
    input: &SyncAgentSkills<'_>,
    recorded: &RecordedSkills<'_>,
) -> Result<AgentSkillsState, AgentSkillsError> {
    if input.config.agent_skills_target_root.is_none() {
        return sync_agent_skills(input);
    }
    let pending = if input.config.agent_skills_turned_off() {
        Vec::new()
    } else {
        sorted_dep_paths(decide_approvals(input)?.0)
    };
    Ok(AgentSkillsState {
        pending,
        linked: recorded.linked.to_vec(),
        has_unlinked_skills: recorded.has_unlinked_skills,
    })
}

/// The skill sources awaiting approval and the approved ones.
fn decide_approvals(
    input: &SyncAgentSkills<'_>,
) -> Result<(Vec<SkillSource>, Vec<SkillSource>), AgentSkillsError> {
    let policy =
        SkillsPolicy::from_approvals(&input.config.allow_skills).map_err(AgentSkillsError::Policy)?;
    Ok(decide_sources(discover_skill_sources(input), &policy))
}

fn sorted_dep_paths(sources: Vec<SkillSource>) -> Vec<String> {
    let mut dep_paths: Vec<String> = sources
        .into_iter()
        .map(|source| source.dep_path)
        .collect();
    dep_paths.sort();
    dep_paths
}

/// Reconcile one group while protecting links still used by other groups.
fn sync_with_other_links(
    input: &SyncAgentSkills<'_>,
    other_links: &BTreeSet<String>,
) -> Result<AgentSkillsState, AgentSkillsError> {
    // Existing records may name a directory alias for the same link.
    let linked: Vec<String> = installed::canonical_entries(input.target_root, input.linked);
    let input = &SyncAgentSkills { linked: &linked, ..*input };
    if input.config.agent_skills_turned_off() {
        prune(input.target_root, input.linked, other_links)?;
        gitignore::GitignoreBlock::of(input.config)
            .sync(input.target_root, input.linked, other_links)?;
        return Ok(AgentSkillsState::default());
    }
    let (pending_sources, approved) = decide_approvals(input)?;
    let target_root = input.target_root;
    let dirs = if approved.is_empty() {
        Vec::new()
    } else {
        targets::target_dirs(input.config, target_root, input.agent_dir)
            .map_err(|(path, source)| AgentSkillsError::Io { path, source })?
    };
    let entries = if dirs.is_empty() {
        BTreeMap::new()
    } else {
        link_entries(input, &dirs, &approved, other_links)?
    };
    let desired = desired_entries(input, &dirs, &entries);
    reconcile_links(input, &desired, other_links)?;
    Ok(AgentSkillsState {
        pending: sorted_dep_paths(pending_sources),
        linked: desired.into_keys().collect(),
        has_unlinked_skills: !approved.is_empty() && dirs.is_empty(),
    })
}

fn decide_sources(
    sources: impl IntoIterator<Item = SkillSource>,
    policy: &SkillsPolicy,
) -> (Vec<SkillSource>, Vec<SkillSource>) {
    let mut pending = Vec::new();
    let mut approved = Vec::new();
    for source in sources {
        let Some(decision) = policy.check(&source.dep_path) else {
            pending.push(source);
            continue;
        };
        let skills: Vec<Skill> = source.skills
            .iter()
            .filter(|skill| decision.links_skill(&skill.name))
            .cloned()
            .collect();
        if !skills.is_empty() {
            approved.push(SkillSource { skills, ..source });
        }
    }
    dedup_approved_local_copies(&mut approved);
    disambiguate_local_segments(&mut approved);
    (pending, approved)
}

/// The entry name of every approved skill, mapped to the skill directory
/// it links to.
///
/// A skill name one approved package ships is the entry name, unless a
/// target directory holds an entry pnpm must not replace there (a link
/// pnpm recorded may be replaced; anything else may not); then the
/// prefixed name is the entry, in every directory, so the names do not
/// differ across them. A skill name several approved packages ship gets
/// the prefixed form everywhere.
fn link_entries(
    input: &SyncAgentSkills<'_>,
    dirs: &[PathBuf],
    approved: &[SkillSource],
    other_links: &BTreeSet<String>,
) -> Result<BTreeMap<String, PathBuf>, AgentSkillsError> {
    for dir in dirs {
        let resolved = std::fs::canonicalize(dir)
            .map_err(|source| AgentSkillsError::Io { path: dir.clone(), source })?;
        if approved
            .iter()
            .any(|source| resolved.starts_with(source.package_dir.join("skills")))
        {
            return Err(AgentSkillsError::Io {
                path: dir.clone(),
                source: io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Choose a skills.dirs destination outside the package's skills directory",
                ),
            });
        }
    }
    let by_name = skills_by_name(approved);
    let mut entries: BTreeMap<String, (PathBuf, &str)> = BTreeMap::new();
    for providers in by_name.values() {
        insert_skill_entries(input, dirs, providers, &mut entries, other_links)?;
    }
    Ok(entries
        .into_iter()
        .map(|(name, (target, _))| (name, target))
        .collect())
}

/// The approved skills grouped by name, ignoring case: a case-insensitive
/// filesystem holds one entry for names that differ only in case.
fn skills_by_name(approved: &[SkillSource]) -> BTreeMap<String, Vec<(&SkillSource, &Skill)>> {
    let mut by_name: BTreeMap<String, Vec<(&SkillSource, &Skill)>> = BTreeMap::new();
    for source in approved {
        for skill in &source.skills {
            by_name
                .entry(skill.name.to_lowercase())
                .or_default()
                .push((source, skill));
        }
    }
    by_name
}

fn insert_skill_entries<'a>(
    input: &SyncAgentSkills<'_>,
    dirs: &[PathBuf],
    providers: &[(&'a SkillSource, &'a Skill)],
    entries: &mut BTreeMap<String, (PathBuf, &'a str)>,
    other_links: &BTreeSet<String>,
) -> Result<(), AgentSkillsError> {
    if providers.len() > 1 {
        for &(source, skill) in providers {
            insert_entry(entries, prefixed_name(source, skill), target_of(source, skill), source)?;
        }
        return Ok(());
    }
    let (source, skill) = providers[0];
    let target = target_of(source, skill);
    let name = if bare_name_free(input, dirs, &skill.name, &target, other_links) {
        skill.name.clone()
    } else {
        prefixed_name(source, skill)
    };
    insert_entry(entries, name, target, source)
}

/// The directory an approved skill links to, already resolved to the
/// package's real location.
fn target_of(source: &SkillSource, skill: &Skill) -> PathBuf {
    source.package_dir.join("skills").join(&skill.dir)
}

/// The fallback entry name: `pnpm-<package>-<skill>`, shortened with a SHA-256
/// digest of `(dep_path, skill)` when the combined name would exceed
/// [`MAX_SKILL_ENTRY_BYTES`].
fn prefixed_name(source: &SkillSource, skill: &Skill) -> String {
    let full = format!("{AGENT_SKILL_LINK_PREFIX}{}-{}", source.link_segment, skill.name);
    if full.len() <= MAX_SKILL_ENTRY_BYTES {
        return full;
    }
    let digest =
        &pnpm_crypto_hash::create_short_hash(&format!("{}\0{}", source.dep_path, skill.name))
            [..DIGEST_HEX_LEN];
    let min_with_skill =
        AGENT_SKILL_LINK_PREFIX.len() + DIGEST_HEX_LEN + 1 + skill.name.len();
    if min_with_skill <= MAX_SKILL_ENTRY_BYTES {
        let room = MAX_SKILL_ENTRY_BYTES - min_with_skill;
        if room > 1 {
            let prefix = truncate_utf8(&source.link_segment, room - 1);
            if !prefix.is_empty() {
                return format!("{AGENT_SKILL_LINK_PREFIX}{prefix}-{digest}-{}", skill.name);
            }
        }
        return format!("{AGENT_SKILL_LINK_PREFIX}{digest}-{}", skill.name);
    }
    let skill_room = MAX_SKILL_ENTRY_BYTES - AGENT_SKILL_LINK_PREFIX.len() - DIGEST_HEX_LEN - 1;
    let skill_prefix = truncate_utf8(&skill.name, skill_room);
    format!("{AGENT_SKILL_LINK_PREFIX}{digest}-{skill_prefix}")
}

/// Whether every target directory can take an entry named `name`: an
/// absent path is fine and so is a link pnpm recorded, while a link
/// another package made, a real directory, or a file needs the prefixed
/// name.
fn bare_name_free(
    input: &SyncAgentSkills<'_>,
    dirs: &[PathBuf],
    name: &str,
    target: &Path,
    other_links: &BTreeSet<String>,
) -> bool {
    !dirs
        .iter()
        .any(|dir| {
            let path = dir.join(name);
            let entry = skill_entry_path(input, &path);
            if entry
                .as_ref()
                .is_some_and(|entry| other_links.contains(entry))
            {
                return !links::links_to(&path, target);
            }
            let recorded = entry.is_some_and(|entry| input.linked.contains(&entry));
            is_occupied(&path, target, recorded, input.config.virtual_store_dir())
        })
}

/// Record the entry name with the skill directory it links to, erroring
/// when an entry of this sync already claimed the name.
fn insert_entry<'a>(
    entries: &mut BTreeMap<String, (PathBuf, &'a str)>,
    name: String,
    target: PathBuf,
    source: &'a SkillSource,
) -> Result<(), AgentSkillsError> {
    match entries.entry(name) {
        btree_map::Entry::Vacant(slot) => {
            slot.insert((target, source.dep_path.as_str()));
            Ok(())
        }
        btree_map::Entry::Occupied(occupied) => Err(AgentSkillsError::NameCollision {
            name: occupied.key().clone(),
            first: (*occupied.get().1).to_string(),
            second: source.dep_path.clone(),
        }),
    }
}

/// Every entry to link, keyed by the form recorded in `.modules.yaml`.
fn desired_entries(
    input: &SyncAgentSkills<'_>,
    dirs: &[PathBuf],
    entries: &BTreeMap<String, PathBuf>,
) -> BTreeMap<String, PathBuf> {
    dirs.iter()
        .flat_map(|dir| {
            entries
                .iter()
                .filter_map(move |(name, target)| {
                    Some((skill_entry_path(input, &dir.join(name))?, target.clone()))
                })
        })
        .collect()
}

fn skill_entry_path(input: &SyncAgentSkills<'_>, path: &Path) -> Option<String> {
    let entry = recorded_path(input.target_root, path)?;
    if input.config.agent_skills_target_root.is_some() {
        return links::canonical_recorded_entry(input.target_root, &entry);
    }
    Some(entry)
}

pub(super) fn recorded_path(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    if !rel
        .components()
        .all(|component| matches!(component, std::path::Component::Normal(_)))
    {
        return None;
    }
    let path = rel.to_str()?;
    Some(if cfg!(windows) { path.replace('\\', "/") } else { path.to_owned() })
}

#[cfg(test)]
mod tests;
