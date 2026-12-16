use crate::{
    PackageManifestError,
    serialization::parse_project_manifest,
};
use serde_json::Value;
use std::{
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Supported project manifests in precedence order.
pub const PROJECT_MANIFEST_BASENAMES: &[&str] = &["package.json", "package.json5", "package.yaml"];

/// Select the existing project manifest, or the JSON path for a new project.
#[must_use]
pub fn project_manifest_path(project_dir: &Path) -> PathBuf {
    PROJECT_MANIFEST_BASENAMES
        .iter()
        .map(|basename| project_dir.join(basename))
        .find(|path| match fs::metadata(path) {
            Ok(_) => true,
            Err(error) => error.kind() != io::ErrorKind::NotFound,
        })
        .unwrap_or_else(|| project_dir.join("package.json"))
}

/// Read an unmodified project manifest in precedence order. Only missing files
/// are skipped; an unreadable or invalid preferred manifest is an error.
pub fn safe_read_project_manifest_from_dir(
    dir: &Path,
) -> Result<Option<Value>, PackageManifestError> {
    for basename in PROJECT_MANIFEST_BASENAMES {
        let path = dir.join(basename);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if pnpm_fs::is_not_found(&error) => continue,
            Err(source) => return Err(PackageManifestError::Read { path, source }),
        };
        return parse_project_manifest(&path, &text).map(Some);
    }
    Ok(None)
}

/// `publishConfig.directory` of `manifest`, relative to the project.
#[must_use]
pub fn publish_directory(manifest: &Value) -> Option<&str> {
    manifest
        .get("publishConfig")?
        .get("directory")?
        .as_str()
}

/// The [`publish_directory`] that stands in for the project when another
/// project links or injects it. `None` when `publishConfig.linkDirectory` is
/// `false`.
#[must_use]
pub fn linked_publish_directory(manifest: &Value) -> Option<&str> {
    let links_publish_directory = manifest
        .get("publishConfig")?
        .get("linkDirectory")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    links_publish_directory.then(|| publish_directory(manifest)).flatten()
}

/// Whether `manifest` at `project_dir` sets [`publish_directory`] to a path
/// that lexically normalizes to `normalized_target`.
#[must_use]
pub fn publishes_from_directory(
    project_dir: &Path,
    manifest: &Value,
    normalized_target: &Path,
) -> bool {
    publish_directory(manifest)
        .is_some_and(|dir| pnpm_fs::lexical_normalize(&project_dir.join(dir)) == normalized_target)
}

/// The manifest of the project enclosing `target` whose `publishConfig.directory`
/// resolves to `target`, or `None` when no ancestor publishes from it.
pub fn find_parent_publish_manifest(target: &Path) -> Result<Option<Value>, PackageManifestError> {
    let normalized_target = pnpm_fs::lexical_normalize(target);
    for parent in normalized_target.ancestors().skip(1) {
        let Some(manifest) = safe_read_project_manifest_from_dir(parent)? else {
            continue;
        };
        if publishes_from_directory(parent, &manifest, &normalized_target) {
            return Ok(Some(manifest));
        }
    }
    Ok(None)
}

/// The name a manifest publishes under, when it renames itself via
/// `publishConfig.name`. An empty rename is no rename.
#[must_use]
pub fn published_name(manifest: &Value) -> Option<&str> {
    manifest
        .get("publishConfig")?
        .get("name")?
        .as_str()
        .filter(|name| !name.is_empty())
}

/// Whether a manifest marks its package private. Like npm, any truthy
/// `private` value counts, so `"private": "yes"` blocks publishing too.
#[must_use]
pub fn is_private(manifest: &Value) -> bool {
    manifest.get("private").is_some_and(crate::is_truthy)
}

/// The aliases `dependencies_meta`, a `dependenciesMeta` value, marks
/// `optional`. Such a direct dependency is optional wherever it is declared:
/// an install skips it when the host cannot install it.
pub fn meta_optional_dependencies(dependencies_meta: Option<&Value>) -> impl Iterator<Item = &str> {
    dependencies_meta
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, entry)| {
            entry
                .get("optional")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .map(|(alias, _)| alias.as_str())
}
