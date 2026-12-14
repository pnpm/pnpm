//! The `# pnpm` block of each agent skill directory's `.gitignore`.

use super::{
    AgentSkillsError,
    links::recorded_parent_is_within_root,
};
use pnpm_config::Config;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// The ignore rule that older pnpm versions added for links named
/// `pnpm-<package>-<skill>`.
const LEGACY_GITIGNORE_RULE: &str = "pnpm-*";

/// The name of the `.gitignore` block that lists pnpm's entries.
const GITIGNORE_SECTION: &str = "pnpm";

/// Refuse the update [`update_gitignores`] would refuse, before any link
/// changes: the links it would leave behind are recorded nowhere.
fn check_gitignores_writable<'entry>(
    target_root: &Path,
    affected: impl IntoIterator<Item = &'entry String>,
) -> Result<(), AgentSkillsError> {
    affected_dirs(target_root, affected)
        .into_keys()
        .try_for_each(|dir| {
            let path = dir.join(".gitignore");
            reject_symlinked_gitignore(&path)?;
            read_gitignore(&path).map(drop)
        })
}

/// The text of the `.gitignore` at `path`, or `None` when there is none.
fn read_gitignore(path: &Path) -> Result<Option<String>, AgentSkillsError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(AgentSkillsError::Io { path: path.to_path_buf(), source }),
    }
}

/// What a sync does with pnpm's ignore block in the affected directories.
#[derive(Clone, Copy)]
pub(super) enum GitignoreBlock {
    /// Rewrite it to list the surviving links.
    Listed,
    /// Remove it, so no block goes stale while pnpm does not maintain
    /// it. A project opts into this with `skills.gitignore: false`.
    Removed,
}

impl GitignoreBlock {
    pub(super) fn of(config: &Config) -> Self {
        if config.lists_skill_links_in_gitignore() { Self::Listed } else { Self::Removed }
    }

    /// Refuse what [`GitignoreBlock::sync`] would refuse, before any link
    /// changes.
    pub(super) fn check_writable<'entry>(
        self,
        target_root: &Path,
        affected: impl IntoIterator<Item = &'entry String>,
    ) -> Result<(), AgentSkillsError> {
        match self {
            Self::Listed => check_gitignores_writable(target_root, affected),
            Self::Removed => affected_dirs(target_root, affected)
                .into_keys()
                .try_for_each(|dir| regular_gitignore(&dir.join(".gitignore")).map(drop)),
        }
    }

    pub(super) fn sync<'entry>(
        self,
        target_root: &Path,
        affected: impl IntoIterator<Item = &'entry String>,
        desired: &BTreeSet<String>,
    ) -> Result<(), AgentSkillsError> {
        match self {
            Self::Listed => update_gitignores(target_root, affected, desired),
            Self::Removed => remove_gitignore_blocks(target_root, affected),
        }
    }
}

/// Remove pnpm's ignore block from each affected directory and keep every
/// other byte of the file.
fn remove_gitignore_blocks<'entry>(
    target_root: &Path,
    affected: impl IntoIterator<Item = &'entry String>,
) -> Result<(), AgentSkillsError> {
    for dir in affected_dirs(target_root, affected).into_keys() {
        let path = dir.join(".gitignore");
        let Some(existing) = regular_gitignore(&path)? else { continue };
        let Some(remaining) = without_blocks(&existing) else { continue };
        let written =
            if remaining.is_empty() { fs::remove_file(&path) } else { fs::write(&path, remaining) };
        written.map_err(|source| AgentSkillsError::Io { path, source })?;
    }
    Ok(())
}

/// The text of the `.gitignore` at `path` when it is a regular file, the
/// only kind pnpm writes its block to. Nothing else is read: a named pipe
/// would block.
fn regular_gitignore(path: &Path) -> Result<Option<String>, AgentSkillsError> {
    if is_regular_file(path)? { read_gitignore(path) } else { Ok(None) }
}

/// Whether `path` is a regular file. A missing entry is not one.
fn is_regular_file(path: &Path) -> Result<bool, AgentSkillsError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_file()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(AgentSkillsError::Io { path: path.to_path_buf(), source }),
    }
}

/// `existing` without its `# pnpm` blocks, or `None` when it has none.
fn without_blocks(existing: &str) -> Option<String> {
    let sections = pnpm_text_section::find_sections(existing, GITIGNORE_SECTION);
    if sections.is_empty() {
        return None;
    }
    let mut remaining = String::new();
    let mut cursor = 0;
    for section in sections {
        remaining.push_str(&existing[cursor..section.range.start]);
        cursor = end_of_line(existing, section.range.end);
    }
    remaining.push_str(&existing[cursor..]);
    Some(remaining)
}

/// List the surviving links in pnpm's ignore block for each affected directory.
pub(super) fn update_gitignores<'entry>(
    target_root: &Path,
    affected: impl IntoIterator<Item = &'entry String>,
    desired: &BTreeSet<String>,
) -> Result<(), AgentSkillsError> {
    let mut by_dir = affected_dirs(target_root, affected);
    if by_dir.is_empty() {
        return Ok(());
    }
    for entry in desired.iter().filter(|entry| recorded_parent_is_within_root(target_root, entry)) {
        let path = Path::new(entry);
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { continue };
        if let Some(rules) = by_dir.get_mut(&target_root.join(dir)) {
            rules.insert(gitignore_rule(&name.to_string_lossy()));
        }
    }
    for (dir, rules) in by_dir {
        update_gitignore(&dir.join(".gitignore"), &rules)?;
    }
    Ok(())
}

/// The directories of the `affected` entries, each with no rules yet.
fn affected_dirs<'entry>(
    target_root: &Path,
    affected: impl IntoIterator<Item = &'entry String>,
) -> BTreeMap<PathBuf, BTreeSet<String>> {
    affected
        .into_iter()
        .filter(|entry| recorded_parent_is_within_root(target_root, entry))
        .map(Path::new)
        .filter_map(Path::parent)
        .map(|dir| (target_root.join(dir), BTreeSet::new()))
        .collect()
}

fn reject_symlinked_gitignore(path: &Path) -> Result<(), AgentSkillsError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(AgentSkillsError::Io {
            path: path.to_path_buf(),
            source: io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cannot write through a symlinked .gitignore",
            ),
        }),
        _ => Ok(()),
    }
}

/// Rewrite the `# pnpm` block of the `.gitignore` at `path` to list
/// `rules`. The file is created only when there is a rule to list, and
/// removed when no line remains.
fn update_gitignore(path: &Path, rules: &BTreeSet<String>) -> Result<(), AgentSkillsError> {
    let io_error = |source| AgentSkillsError::Io { path: path.to_path_buf(), source };
    reject_symlinked_gitignore(path)?;
    let existing = match read_gitignore(path)? {
        Some(text) => text,
        None if rules.is_empty() => return Ok(()),
        None => String::new(),
    };
    let updated = updated_gitignore(&existing, rules);
    if updated == existing {
        return Ok(());
    }
    if updated.is_empty() {
        return fs::remove_file(path).map_err(io_error);
    }
    fs::write(path, updated).map_err(io_error)
}

/// `existing` with its first `# pnpm` block listing `rules`, or with one
/// appended, and without any other `# pnpm` block or the legacy rule. An
/// empty `rules` removes the block.
fn updated_gitignore(existing: &str, rules: &BTreeSet<String>) -> String {
    let block = (!rules.is_empty()).then(|| {
        let body = rules
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        pnpm_text_section::wrap_section(GITIGNORE_SECTION, &body)
    });
    let sections = pnpm_text_section::find_sections(existing, GITIGNORE_SECTION);
    let mut updated = String::new();
    let mut cursor = 0;
    for (index, section) in sections.iter().enumerate() {
        updated.push_str(&existing[cursor..section.range.start]);
        if let (0, Some(block)) = (index, &block) {
            updated.push_str(block);
            cursor = section.range.end;
        } else {
            cursor = end_of_line(existing, section.range.end);
        }
    }
    updated.push_str(&existing[cursor..]);
    let mut lines: Vec<&str> = updated
        .lines()
        .filter(|line| line.trim_end() != LEGACY_GITIGNORE_RULE)
        .collect();
    if sections.is_empty()
        && let Some(block) = &block
    {
        lines.push(block);
    }
    lines
        .iter()
        .flat_map(|line| [*line, "\n"])
        .collect()
}

/// The offset after the line break that follows `offset`, or the end of
/// `text`.
fn end_of_line(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map(|position| offset + position + 1)
        .unwrap_or(text.len())
}

/// The `.gitignore` rule that matches exactly the entry `name` of its
/// directory.
fn gitignore_rule(name: &str) -> String {
    let mut rule = String::from("/");
    for character in name.chars() {
        if matches!(character, '\\' | '*' | '?' | '[' | ']' | ' ' | '!' | '#') {
            rule.push('\\');
        }
        rule.push(character);
    }
    rule
}
