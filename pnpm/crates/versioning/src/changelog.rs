use std::{
    fs,
    io::ErrorKind,
    path::Path,
};

use crate::{
    error::VersioningError,
    intents::IntentBumpType,
    ledger::normalize_project_dir,
    plan::{
        PlannedRelease,
        is_dir_ref,
    },
    settings::ReleaseBumpType,
};

pub(crate) fn section_title(bump_type: ReleaseBumpType) -> &'static str {
    match bump_type {
        ReleaseBumpType::Major => "Major Changes",
        ReleaseBumpType::Minor => "Minor Changes",
        ReleaseBumpType::Patch => "Patch Changes",
    }
}

/// Renders one release's changelog section. Byte-identical to the TypeScript
/// `composeChangelogSection`, since both stacks write the same CHANGELOG.md.
#[must_use]
#[expect(
    clippy::missing_panics_doc,
    reason = "`entries_by_bump` holds an entry for every `ReleaseBumpType` variant"
)]
pub fn compose_changelog_section(release: &PlannedRelease) -> String {
    let mut entries_by_bump: [(ReleaseBumpType, Vec<String>); 3] = [
        (ReleaseBumpType::Major, Vec::new()),
        (ReleaseBumpType::Minor, Vec::new()),
        (ReleaseBumpType::Patch, Vec::new()),
    ];
    for intent in &release.intents {
        let Some(bump_type) = release_bump_for(&intent.releases, release) else {
            continue;
        };
        if intent.summary.is_empty() {
            continue;
        }
        let entries = &mut entries_by_bump
            .iter_mut()
            .find(|(entry_bump, _)| *entry_bump == bump_type)
            .expect("all bump classes are present")
            .1;
        entries.push(format_list_item(&intent.summary));
    }
    if !release.dependency_updates.is_empty() {
        let dep_lines: Vec<String> = release.dependency_updates
            .iter()
            .map(|dep| format!("  - {}@{}", dep.name, dep.new_version))
            .collect();
        entries_by_bump[2].1.push(format!("- Updated dependencies:\n{}", dep_lines.join("\n")));
    }

    let mut parts = vec![format!("## {}", release.version.next)];
    for (bump_type, entries) in &entries_by_bump {
        if entries.is_empty() {
            continue;
        }
        parts.push(format!("### {}", section_title(*bump_type)));
        parts.push(entries.join("\n\n"));
    }
    format!("{}\n", parts.join("\n\n"))
}

/// The highest bump an intent declares for this release across every
/// reference to the project, by name (sound only when unambiguous, which plan
/// assembly guarantees) or by directory. Plan assembly takes the same maximum.
pub(crate) fn release_bump_for(
    releases: &indexmap::IndexMap<String, IntentBumpType>,
    release: &PlannedRelease,
) -> Option<ReleaseBumpType> {
    releases
        .iter()
        .filter(|(reference, _)| {
            *reference == &release.name
                || (is_dir_ref(reference) && normalize_project_dir(reference) == release.dir)
        })
        .filter_map(|(_, bump_type)| bump_type.release())
        .max()
}

/// The changelog entry an intent's `summary` becomes.
#[must_use]
pub fn format_list_item(summary: &str) -> String {
    let mut lines = summary.split('\n');
    let first_line = lines.next().unwrap_or_default();
    let mut item = format!("- {first_line}");
    for line in lines {
        item.push('\n');
        if !line.is_empty() {
            item.push_str("  ");
            item.push_str(line);
        }
    }
    item
}

/// Whether `text` has a list item that is exactly `entry`, a
/// [`format_list_item`] result.
#[must_use]
pub fn holds_list_item(text: &str, entry: &str) -> bool {
    list_item_continuations(text, entry).any(str::is_empty)
}

/// The continuation of every list item in `text` that starts with the whole
/// lines of `entry`: the blank and indented lines after them, up to the end
/// of the item. Empty when `entry` is the whole item.
pub fn list_item_continuations<'text>(
    text: &'text str,
    entry: &'text str,
) -> impl Iterator<Item = &'text str> {
    let entry = entry.trim_end();
    text.match_indices(entry)
        .filter(|(at, _)| *at == 0 || text[..*at].ends_with('\n'))
        .map(move |(at, _)| &text[at + entry.len()..])
        .filter(|rest| rest.is_empty() || rest.starts_with('\n'))
        .map(|rest| &rest[..continuation_len(rest)])
}

/// The length of the continuation `rest` starts with: lines that are blank
/// or indented by two spaces, without the blank lines after the last
/// indented one.
fn continuation_len(rest: &str) -> usize {
    let Some(lines) = rest.strip_prefix('\n') else {
        return 0;
    };
    let mut consumed = 0;
    let mut end = 0;
    for line in lines.split_inclusive('\n') {
        let content = line.trim_end_matches('\n');
        if !content.is_empty() && !content.starts_with("  ") {
            break;
        }
        consumed += line.len();
        if !content.is_empty() {
            end = consumed - (line.len() - content.len());
        }
    }
    if end == 0 { 0 } else { 1 + end }
}

/// Places `section` at the top of a package's changelog: under the existing
/// `# <name>` title when `existing` is `Some`, or under a freshly created
/// title when `existing` is `None`.
#[must_use]
pub fn render_changelog(existing: Option<&str>, pkg_name: &str, section: &str) -> String {
    let Some(existing) = existing else {
        return format!("# {pkg_name}\n\n{section}");
    };
    let (first_line, rest) = match existing.find('\n') {
        Some(newline_index) => (&existing[..newline_index], &existing[newline_index + 1..]),
        None => (existing, ""),
    };
    if first_line.starts_with("# ") {
        let body = rest.trim_start_matches(['\r', '\n']);
        if body.is_empty() {
            format!("{first_line}\n\n{section}")
        } else {
            format!("{first_line}\n\n{section}\n{body}")
        }
    } else {
        format!("{section}\n{existing}")
    }
}

/// The body of the section [`compose_changelog_section`] wrote for `version`
/// into a CHANGELOG.md that [`render_changelog`] maintains: the lines after
/// its `## <version>` heading, up to the next version or title heading.
/// `None` without that heading.
///
/// A heading indented by two spaces or more is inside an entry, since
/// [`format_list_item`] indents every continuation line by two.
#[must_use]
pub fn composed_changelog_section<'changelog>(
    changelog: &'changelog str,
    version: &str,
) -> Option<&'changelog str> {
    let heading = format!("## {version}");
    let mut offset = 0;
    let mut body_start = None;
    for line in changelog.split_inclusive('\n') {
        let content = line.trim_end_matches(['\n', '\r']);
        match body_start {
            Some(start) if is_section_boundary(content) => return Some(&changelog[start..offset]),
            None if content == heading => body_start = Some(offset + line.len()),
            _ => {}
        }
        offset += line.len();
    }
    body_start.map(|start| &changelog[start..])
}

fn is_section_boundary(line: &str) -> bool {
    let unindented = line.strip_prefix(' ').unwrap_or(line);
    unindented.starts_with("# ") || unindented.starts_with("## ")
}

/// Inserts `section` at the top of the package's CHANGELOG.md, under the
/// `# <name>` title (which is created for a new file).
pub fn prepend_changelog_section(
    pkg_dir: &Path,
    pkg_name: &str,
    section: &str,
) -> Result<(), VersioningError> {
    let changelog_path = pkg_dir.join("CHANGELOG.md");
    let existing = match fs::read_to_string(&changelog_path) {
        Ok(existing) => Some(existing),
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(source) => {
            return Err(VersioningError::Read { path: changelog_path, source });
        }
    };
    let content = render_changelog(existing.as_deref(), pkg_name, section);
    fs::write(&changelog_path, content)
        .map_err(|source| VersioningError::Write { path: changelog_path, source })
}

#[cfg(test)]
mod tests;
