//! Refuses to pack dotenv files that the manifest's `files` field never
//! named. npm-compatible file selection packs them whenever no ignore file
//! excludes them, so they leak local secrets on publish. Naming a file in
//! `files` is how a package ships one on purpose.

use super::{
    PackError,
    Path,
    PathBuf,
    Value,
};
use pnpm_fs_packlist::{
    build_files_matcher,
    expand_braces,
};
use pnpm_text_sanitize::sanitize_inline;

/// Dotenv files that document variables rather than hold their values.
const DOTENV_TEMPLATES: &[&str] = &[".env.example", ".env.sample", ".env.template"];

/// Fail with every packed dotenv file that no `files` entry names.
pub(super) fn reject_unlisted_dotenv_files(
    pkg_dir: &Path,
    publish_manifest: &Value,
    files_map: &indexmap::IndexMap<String, PathBuf>,
) -> Result<(), PackError> {
    let files_field = publish_manifest
        .get("files")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[][..]);
    let is_listed = named_in_files(files_field);
    let unlisted: Vec<&str> = files_map
        .keys()
        .filter_map(|name| name.strip_prefix("package/"))
        .filter(|path| is_dotenv_file(path))
        .filter(|path| !is_listed(path))
        .collect();
    if unlisted.is_empty() {
        return Ok(());
    }
    Err(PackError::UnlistedDotenvFiles {
        dir: pkg_dir.display().to_string(),
        files: unlisted
            .iter()
            .map(|path| sanitize_inline(path))
            .collect::<Vec<_>>()
            .join("\n  "),
    })
}

/// `.env` and `.env.<suffix>` at any depth, except the committed templates.
pub(super) fn is_dotenv_file(path: &str) -> bool {
    let basename = basename(path);
    basename == ".env" || (basename.starts_with(".env.") && !DOTENV_TEMPLATES.contains(&basename))
}

/// Whether the `files` branches that name dotenv files, negations
/// included, match the packed path with the packlist's own `files`
/// semantics. A branch is an entry with its brace alternatives and top-level
/// `@(...)` groups expanded. It names dotenv files when its last segment
/// starts with `.env`, so a sibling branch such as the `.*` of
/// `{.env.example,.*}` or a `!(...)` group never names one. A branch naming
/// the path itself counts even after a glob exclusion, as it does for the
/// packlist. A branch excluding that exact path always wins. A directory
/// entry such as `dist` that merely contains the file does not count, and
/// neither does a dotenv glob rooted elsewhere.
pub(super) fn named_in_files(files_field: &[Value]) -> impl Fn(&str) -> bool {
    let dotenv_branches: Vec<String> = files_field
        .iter()
        .filter_map(Value::as_str)
        .flat_map(branches)
        .filter(|branch| {
            basename(branch.trim_start_matches('!').trim_end_matches('/')).starts_with(".env")
        })
        .collect();
    let excluded: Vec<String> = dotenv_branches
        .iter()
        .filter_map(|branch| branch.strip_prefix('!'))
        .map(literal_path)
        .collect();
    let named: Vec<String> = dotenv_branches
        .iter()
        .filter(|branch| !branch.starts_with('!'))
        .map(|branch| literal_path(branch))
        .collect();
    let matcher = build_files_matcher(
        &dotenv_branches
            .into_iter()
            .map(Value::String)
            .collect::<Vec<_>>(),
    );
    move |path| {
        let lowercase = path.to_lowercase();
        !excluded.contains(&lowercase) && (named.contains(&lowercase) || matcher.includes(path))
    }
}

/// The most branches one `files` entry expands to. Further branches are
/// dropped, so they never name a dotenv file.
const MAX_BRANCHES: usize = 1024;

/// `entry` with its brace alternatives and top-level `@(...)` groups
/// expanded, a leading `!` kept on every branch.
fn branches(entry: &str) -> Vec<String> {
    let (negation, pattern) = match entry.strip_prefix('!') {
        Some(pattern) => ("!", pattern),
        None => ("", entry),
    };
    let mut expanded = Vec::new();
    for braced in expand_braces(pattern.to_string()) {
        expand_at_groups(&braced, &mut expanded);
    }
    expanded
        .into_iter()
        .map(|branch| format!("{negation}{branch}"))
        .collect()
}

/// Push the branches of `pattern`'s `@(a|b)` groups to `out`, up to
/// [`MAX_BRANCHES`] in all.
fn expand_at_groups(pattern: &str, out: &mut Vec<String>) {
    if out.len() >= MAX_BRANCHES {
        return;
    }
    let Some((open, close, arms)) = first_at_group(pattern) else {
        out.push(pattern.to_string());
        return;
    };
    for arm in arms {
        let branch = format!("{}{arm}{}", &pattern[..open], &pattern[close + 1..]);
        expand_at_groups(&branch, out);
    }
}

/// The byte offsets of the first `@(` and its `)`, and the group's
/// top-level `|` arms.
fn first_at_group(pattern: &str) -> Option<(usize, usize, Vec<&str>)> {
    let open = pattern.find("@(")?;
    let mut depth = 0usize;
    let mut arm_start = open + 2;
    let mut arms = Vec::new();
    for (offset, char) in pattern[open + 2..].char_indices() {
        let index = open + 2 + offset;
        match char {
            '(' => depth += 1,
            ')' if depth == 0 => {
                arms.push(&pattern[arm_start..index]);
                return Some((open, index, arms));
            }
            ')' => depth -= 1,
            '|' if depth == 0 => {
                arms.push(&pattern[arm_start..index]);
                arm_start = index + 1;
            }
            _ => {}
        }
    }
    None
}

/// A `files` entry as the path it names, lowercased because the packlist
/// matches without case sensitivity, with repeated separators collapsed.
/// A trailing `/` stays: the packlist never reads such an entry as a file.
fn literal_path(entry: &str) -> String {
    let entry = entry.trim_start_matches("./");
    let mut path = entry
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("/")
        .to_lowercase();
    if entry.ends_with('/') {
        path.push('/');
    }
    path
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
