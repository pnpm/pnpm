use super::{
    FsFileLen,
    PackError,
    collation::en_collator,
    manifest_entry::is_manifest_entry,
};
use pnpm_cmd_shim::get_bins_from_package_manifest;
use serde_json::Value;
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
};

/// Map each packed path to `package/<path>` → absolute source, in
/// packlist order.
pub(super) fn build_files_map(
    files: std::collections::BTreeMap<String, PathBuf>,
) -> indexmap::IndexMap<String, PathBuf> {
    files
        .into_iter()
        .map(|(file, source)| (format!("package/{file}"), source))
        .collect()
}

/// Absolute source paths that should be marked executable in the
/// tarball: the publish manifest's resolved bins plus any
/// `publishConfig.executableFiles`.
pub(super) fn executable_sources(
    publish_manifest: &Value,
    manifest: &Value,
    dir: &Path,
) -> Vec<PathBuf> {
    let mut bins: Vec<PathBuf> =
        get_bins_from_package_manifest::<pnpm_cmd_shim::Host>(publish_manifest, dir)
            .into_iter()
            .map(|command| command.path)
            .collect();
    if let Some(executable_files) = manifest
        .get("publishConfig")
        .and_then(|config| config.get("executableFiles"))
        .and_then(Value::as_array)
    {
        for file in executable_files.iter().filter_map(Value::as_str) {
            bins.push(dir.join(file));
        }
    }
    bins
}

/// Append a workspace-root `LICENSE` to a sub-package tarball that lacks
/// one.
pub(super) fn inject_workspace_license(
    workspace_dir: Option<&Path>,
    dir: &Path,
    files_map: &mut indexmap::IndexMap<String, PathBuf>,
) {
    let Some(workspace_dir) = workspace_dir else { return };
    if dir == workspace_dir || files_map.keys().any(|entry| is_package_license(entry)) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(workspace_dir) else { return };
    for entry in entries.flatten() {
        let name = entry
            .file_name()
            .to_string_lossy()
            .into_owned();
        if !is_license_filename(&name) {
            continue;
        }
        // Only inject a regular file. A directory named `LICENSE` would
        // fail the later read/size pass with "Is a directory", and a
        // symlink could point outside the workspace and leak its target's
        // bytes into the published tarball. `DirEntry::file_type` does not
        // follow symlinks, so `is_file()` rejects both, matching the
        // symlink-skipping `read_readme_file` does in `exportable-manifest`.
        if entry.file_type().is_ok_and(|file_type| file_type.is_file()) {
            files_map.insert(format!("package/{name}"), workspace_dir.join(&name));
        }
    }
}

/// Total uncompressed size of every tar entry. Manifest entries use the
/// serialized publish manifest's length rather than the on-disk file's,
/// since `pack` rewrites them.
pub(super) fn unpacked_size<Sys: FsFileLen>(
    files_map: &indexmap::IndexMap<String, PathBuf>,
    manifest_json_len: u64,
    injected_files: &[(String, Vec<u8>)],
) -> Result<u64, PackError> {
    let mut total = 0u64;
    for (name, source) in files_map {
        total += if is_manifest_entry(name) {
            manifest_json_len
        } else {
            Sys::file_len(source)
                .map_err(|source_err| PackError::ReadFile {
                    path: source.display().to_string(),
                    source: source_err,
                })?
        };
    }
    for (_, bytes) in injected_files {
        total += bytes.len() as u64;
    }
    Ok(total)
}

/// De-duplicated, locale-sorted list of the tarball's contents.
/// Manifest entries collapse to `package.json`; the `package/` prefix is
/// stripped from the rest.
/// [`packed_contents`] plus the injected entries' stripped names, re-sorted.
pub(super) fn packed_contents_with_injected(
    files_map: &indexmap::IndexMap<String, PathBuf>,
    injected: &[(String, Vec<u8>)],
) -> Vec<String> {
    let mut contents = packed_contents(files_map);
    for (name, _) in injected {
        let stripped = name
            .strip_prefix("package/")
            .unwrap_or(name)
            .to_string();
        if !contents.contains(&stripped) {
            contents.push(stripped);
        }
    }
    sort_paths_en_locale(&mut contents);
    contents
}

fn packed_contents(files_map: &indexmap::IndexMap<String, PathBuf>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut contents: Vec<String> = files_map
        .keys()
        .map(|name| {
            if is_manifest_entry(name) {
                "package.json".to_string()
            } else {
                name.strip_prefix("package/")
                    .unwrap_or(name)
                    .to_string()
            }
        })
        .filter(|item| seen.insert(item.clone()))
        .collect();
    sort_paths_en_locale(&mut contents);
    contents
}

/// Sort path strings the way pnpm's `localeCompare(b, 'en')` orders a
/// tarball's file listing.
pub fn sort_paths_en_locale(paths: &mut [String]) {
    let en = en_collator();
    let collator = en.as_borrowed();
    paths.sort_by(|left, right| collator.compare(left, right));
}

/// Whether a `package/<path>` entry is the package's own license. A
/// `LICENSE` or `LICENCE` name counts at any depth. A `COPYING` name counts
/// only at the package root, since nested names such as `src/copying.c` are
/// often source files.
fn is_package_license(entry: &str) -> bool {
    let path = entry.strip_prefix("package/").unwrap_or(entry);
    match path.rsplit_once('/') {
        Some((_, name)) => is_licence_or_license_filename(name),
        None => is_license_filename(path),
    }
}

/// Whether a root filename is a `LICENSE`, `LICENCE`, or `COPYING` file,
/// with or without an extension.
fn is_license_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_licence_or_license_filename(&lower) || lower == "copying" || lower.starts_with("copying.")
}

/// Whether a filename matches `LICEN{S,C}E{,.*}`, case-insensitively.
fn is_licence_or_license_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(lower.as_str(), "license" | "licence")
        || lower.starts_with("license.")
        || lower.starts_with("licence.")
}
