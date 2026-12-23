use super::{
    discovery::SkillSource,
    recorded_path,
};
use pnpm_config::Config;
use std::{
    collections::{
        BTreeSet,
        HashSet,
    },
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Environment variables by which an agent identifies itself, and the
/// agent skill directory each one reads.
///
/// Specific agent indicators are checked before generic fallbacks.
const AGENT_ENV_DIRS: &[(&str, &str)] = &[
    ("CLAUDECODE", ".claude/skills"),
    ("CLAUDE_CODE", ".claude/skills"),
    ("CURSOR_AGENT", ".cursor/skills"),
    ("GEMINI_CLI", ".gemini/skills"),
    ("ANTIGRAVITY_AGENT", ".agents/skills"),
    ("COPILOT_AGENT", ".github/skills"),
    ("COPILOT_CLI", ".github/skills"),
    ("CODEX_THREAD_ID", ".agents/skills"),
    ("CODEX_SANDBOX", ".agents/skills"),
    ("AI_AGENT", ".agents/skills"),
];

/// The agent skill directory of the agent running pnpm, when one
/// identifies itself in the environment.
#[must_use]
pub fn agent_skills_dir_from_env() -> Option<&'static str> {
    agent_skills_dir_from_lookup(|var| std::env::var_os(var))
}

#[must_use]
pub(crate) fn agent_skills_dir_from_lookup(
    mut lookup: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> Option<&'static str> {
    AGENT_ENV_DIRS
        .iter()
        .find(|(var, _)| lookup(var).is_some_and(|value| !value.is_empty()))
        .map(|(_, dir)| *dir)
}

/// The directories to link skills into, created when missing.
///
/// `skills.dirs` replaces detection. Otherwise these are the `.*/skills`
/// directories that already exist at the workspace root, plus the one of
/// `agent_dir`. Two paths to one directory count once.
pub(super) fn target_dirs(
    config: &Config,
    target_root: &Path,
    agent_dir: Option<&str>,
    approved: &[SkillSource],
) -> Result<Vec<PathBuf>, (PathBuf, io::Error)> {
    let canonical_root =
        dunce::canonicalize(target_root).map_err(|error| (target_root.to_path_buf(), error))?;
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for dir in candidate_dirs(config, target_root, agent_dir) {
        reject_source_destination(&dir, approved).map_err(|error| (dir.clone(), error))?;
        if !create_dir_in_root(target_root, &dir).map_err(|error| (dir.clone(), error))? {
            continue;
        }
        if let Some(relative) =
            resolved_target(&canonical_root, &dir).map_err(|error| (dir, error))?
            && seen.insert(relative.clone())
        {
            targets.push(target_root.join(relative));
        }
    }
    Ok(targets)
}

fn reject_source_destination(dir: &Path, approved: &[SkillSource]) -> io::Result<()> {
    let destination = pnpm_fs::realpath_missing(dir)?;
    for source in approved {
        // Discovery only accepts skills that resolve inside their package.
        if !destination.starts_with(dunce::simplified(&source.package_dir)) {
            continue;
        }
        let skills = source.package_dir.join("skills");
        if destination.starts_with(dunce::canonicalize(&skills)?) {
            return Err(source_destination_error());
        }
        for skill in &source.skills {
            if destination.starts_with(dunce::canonicalize(skills.join(&skill.dir))?) {
                return Err(source_destination_error());
            }
        }
    }
    Ok(())
}

fn source_destination_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Choose a skills.dirs destination outside the package's skills directory",
    )
}

/// Whether the next sync would link into other directories than the ones
/// `linked` is in. Every target receives every entry, so the parents of
/// `linked` are the previous targets. A missing candidate counts as a change
/// because the sync creates it.
pub(super) fn targets_changed(
    config: &Config,
    target_root: &Path,
    agent_dir: Option<&str>,
    linked: &[String],
) -> bool {
    let previous: BTreeSet<_> = linked
        .iter()
        .map(Path::new)
        .filter_map(Path::parent)
        .map(Path::to_path_buf)
        .collect();
    let Ok(canonical_root) = dunce::canonicalize(target_root) else {
        return true;
    };
    let mut current = BTreeSet::new();
    for dir in candidate_dirs(config, target_root, agent_dir) {
        match resolved_target(&canonical_root, &dir) {
            Ok(Some(relative)) => {
                current.insert(relative);
            }
            Ok(None) => {}
            Err(_) => return true,
        }
    }
    previous != current
}

// Record the resolved directory so retargeting an alias cannot redirect cleanup.
fn resolved_target(root: &Path, dir: &Path) -> io::Result<Option<PathBuf>> {
    let canonical = dunce::canonicalize(dir)?;
    let Ok(relative) = canonical.strip_prefix(root) else { return Ok(None) };
    if relative.to_str().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The resolved skill directory must be valid UTF-8",
        ));
    }
    Ok(Some(relative.to_path_buf()))
}

fn create_dir_in_root(target_root: &Path, dir: &Path) -> io::Result<bool> {
    let Ok(rel) = dir.strip_prefix(target_root) else {
        return Ok(false);
    };
    let canonical_root = dunce::canonicalize(target_root)?;
    let mut current = target_root.to_path_buf();
    for component in rel.components() {
        let std::path::Component::Normal(part) = component else {
            return Ok(false);
        };
        current.push(part);
        if !ensure_dir_component(&canonical_root, &current)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn ensure_dir_component(canonical_root: &Path, current: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(current) {
        Ok(meta) => validate_existing_component(canonical_root, current, &meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            create_and_validate_component(canonical_root, current)
        }
        Err(error) => Err(error),
    }
}

fn validate_existing_component(
    canonical_root: &Path,
    current: &Path,
    meta: &fs::Metadata,
) -> io::Result<bool> {
    if meta.file_type().is_symlink() {
        return verify_contained_symlink(canonical_root, current);
    }
    if !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "path component is not a directory",
        ));
    }
    Ok(true)
}

fn verify_contained_symlink(canonical_root: &Path, current: &Path) -> io::Result<bool> {
    let canonical = dunce::canonicalize(current)?;
    Ok(pnpm_fs::is_subdir(canonical_root, &canonical))
}

fn create_and_validate_component(canonical_root: &Path, current: &Path) -> io::Result<bool> {
    match fs::create_dir(current) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let meta = fs::symlink_metadata(current)?;
            return validate_existing_component(canonical_root, current, &meta);
        }
        Err(error) => return Err(error),
    }
    let meta = fs::symlink_metadata(current)?;
    if meta.file_type().is_symlink() {
        return verify_contained_symlink(canonical_root, current);
    }
    Ok(true)
}

fn candidate_dirs(config: &Config, target_root: &Path, agent_dir: Option<&str>) -> Vec<PathBuf> {
    let raw_dirs: Vec<PathBuf> = if let Some(dirs) = &config.skills_dirs {
        dirs.iter()
            .filter_map(|dir| resolve_skills_dir(target_root, dir))
            .collect()
    } else {
        let mut dirs = existing_agent_dirs(target_root);
        dirs.extend(agent_dir.map(|dir| target_root.join(dir)));
        dirs
    };
    raw_dirs
        .into_iter()
        .filter(|dir| recorded_path(target_root, dir).is_some())
        .filter(|dir| is_contained_in_workspace(target_root, dir))
        .collect()
}

fn resolve_skills_dir(target_root: &Path, dir: &str) -> Option<PathBuf> {
    let path = Path::new(dir);
    let joined = if path.is_absolute() { path.to_path_buf() } else { target_root.join(path) };
    pnpm_fs::is_subdir(target_root, &joined).then_some(joined)
}

fn is_contained_in_workspace(target_root: &Path, dir: &Path) -> bool {
    if !pnpm_fs::is_subdir(target_root, dir) {
        return false;
    }
    let Ok(canonical_root) = dunce::canonicalize(target_root) else {
        return false;
    };
    let Ok(resolved_dir) = pnpm_fs::realpath_missing(dir) else {
        return false;
    };
    pnpm_fs::is_subdir(&canonical_root, &resolved_dir)
}

/// `<target_root>/.<agent>/skills` for every agent directory present.
fn existing_agent_dirs(target_root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(target_root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with('.')
        })
        .map(|entry| entry.path())
        .map(|path| path.join("skills"))
        .filter(|dir| dir.is_dir())
        .collect();
    dirs.sort();
    dirs
}

/// Standard agent skill directories offered when choosing where to link
/// skills, covering Universal `.agents/skills` and the standard agent
/// targets.
pub const STANDARD_AGENT_DIRS: &[&str] = &[
    ".agent/skills",
    ".agents/skills",
    ".claude/skills",
    ".cursor/skills",
    ".gemini/skills",
    ".github/skills",
];

/// The `skills.dirs` candidates detection yields at `target_root`: the
/// standard agent directories, any `.*/skills` directories present, and the
/// running agent's own. Workspace-root-relative and slash-separated, the
/// form `skills.dirs` and `.modules.yaml` record. Sorted.
#[must_use]
pub fn detected_agent_dirs(target_root: &Path) -> Vec<String> {
    detected_agent_dirs_with_agent(target_root, agent_skills_dir_from_env())
}

pub(crate) fn detected_agent_dirs_with_agent(
    target_root: &Path,
    agent_dir: Option<&str>,
) -> Vec<String> {
    let mut dirs: Vec<String> = existing_agent_dirs(target_root)
        .iter()
        .filter_map(|dir| recorded_path(target_root, dir))
        .collect();
    if let Some(agent_dir) = agent_dir
        && !dirs.iter().any(|dir| dir == agent_dir)
    {
        dirs.push(agent_dir.to_string());
    }
    for standard in STANDARD_AGENT_DIRS {
        if !dirs.iter().any(|dir| dir == standard) {
            dirs.push((*standard).to_string());
        }
    }
    dirs.sort();
    dirs.dedup();
    dirs
}

#[cfg(test)]
mod tests;
