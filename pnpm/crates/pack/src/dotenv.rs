//! Refuses to pack dotenv files that the manifest's `files` field never
//! named. npm-compatible file selection packs them whenever no ignore file
//! excludes them, so they leak local secrets on publish. Naming a file in
//! `files` is how a package ships one on purpose.

use crate::PackError;
use pnpm_text_sanitize::sanitize_inline;
use serde_json::Value;
use std::path::{
    Path,
    PathBuf,
};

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

/// Whether a `files` entry spells out the packed path, in the same case,
/// and no `!` entry spells it out to exclude it, in any case. An exclusion
/// wins, as it does in the packlist. Only an entry without glob syntax counts. A directory or a glob
/// that happens to match the file does not, so every dotenv file that ships
/// was typed out in `files`.
pub(super) fn named_in_files(files_field: &[Value]) -> impl Fn(&str) -> bool {
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    for entry in files_field.iter().filter_map(Value::as_str) {
        let (list, path) = match entry.strip_prefix('!') {
            Some(path) => (&mut excluded, path),
            None => (&mut included, entry),
        };
        if !has_glob_syntax(path) {
            list.push(literal_path(path));
        }
    }
    let excluded: Vec<String> = excluded
        .iter()
        .map(|path| path.to_lowercase())
        .collect();
    move |path| {
        included
            .iter()
            .any(|entry| entry == path)
            && !excluded.contains(&path.to_lowercase())
    }
}

/// Whether the packlist could read `path` as more than the one path it
/// spells.
fn has_glob_syntax(path: &str) -> bool {
    path.contains(['*', '?', '[', ']', '{', '}', '(', ')', '!', '\\'])
}

/// A `files` entry as the path it names, with repeated separators collapsed.
/// A trailing `/` stays: the packlist never reads such an entry as a file.
fn literal_path(entry: &str) -> String {
    let entry = entry.trim_start_matches("./");
    let mut path = entry
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    if entry.ends_with('/') {
        path.push('/');
    }
    path
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
