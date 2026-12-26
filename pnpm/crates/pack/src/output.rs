use super::{
    FsCreateDirAll,
    PackError,
    PackFile,
    PackOutputOptions,
    PackResult,
    PackResultJson,
    canonicalize_output_key,
    manifest_entry::is_manifest_entry,
};
use icu_normalizer::DecomposingNormalizerBorrowed;
use serde_json::Value;
use std::{
    borrow::Cow,
    ffi::OsStr,
    path::{
        Path,
        PathBuf,
    },
};

/// Project a [`PackResult`] into its JSON shape.
#[must_use]
pub fn to_pack_result_json(result: &PackResult) -> PackResultJson {
    let manifest = &result.packed_manifest;
    PackResultJson {
        name: manifest
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        version: manifest
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        filename: result.tarball_path.clone(),
        integrity: result.archive.as_ref().map(|archive| archive.integrity.clone()),
        size: result.archive.as_ref().map(|archive| archive.size),
        files: result.contents
            .iter()
            .map(|path| PackFile { path: path.clone() })
            .collect(),
        manifest: manifest.clone(),
    }
}

/// Render packed results the way `pnpm pack` prints them: pretty JSON
/// under `--json`, otherwise a per-package "Tarball Contents / Details"
/// block.
///
/// # Panics
///
/// Panics if `json` is `true` and `results` is empty.
#[must_use]
pub fn format_pack_output(results: &[PackResultJson], json: bool, unicode: bool) -> String {
    if json {
        return if results.len() > 1 {
            serde_json::to_string_pretty(&results)
        } else {
            serde_json::to_string_pretty(&results[0])
        }
        .expect("pack result serializes to JSON");
    }

    let prefix = if unicode { "📦 " } else { "package:" };
    results
        .iter()
        .map(|result| {
            // `name` / `version` / `filename` and the file paths are
            // manifest- and filesystem-derived, so strip control
            // characters before they reach the terminal, a file named
            // with raw ANSI escapes would otherwise spoof the output.
            let files = result.files
                .iter()
                .map(|file| sanitize_for_terminal(&file.path))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "{prefix} {name}@{version}\nTarball Contents\n{files}\nTarball Details\n{filename}",
                name = sanitize_for_terminal(&result.name),
                version = sanitize_for_terminal(&result.version),
                filename = sanitize_for_terminal(&result.filename),
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Strip control characters (keeping `\n` / `\t`) from text headed for the
/// terminal, so a manifest- or filesystem-derived value can't emit raw
/// escape sequences. JSON output is left untouched; it is data, not a
/// terminal rendering.
fn sanitize_for_terminal(text: &str) -> std::borrow::Cow<'_, str> {
    if text
        .chars()
        .any(|character| character.is_control() && character != '\n' && character != '\t')
    {
        std::borrow::Cow::Owned(
            text.chars()
                .filter(|character| {
                    !character.is_control() || *character == '\n' || *character == '\t'
                })
                .collect(),
        )
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// `name.replace('@', '').replace('/', '-')`, first-occurrence only, to
/// match the JS `String.prototype.replace(string, ...)` semantics that
/// build a tarball's default filename.
pub(super) fn normalize_tarball_name(name: &str) -> String {
    name.replacen('@', "", 1).replacen('/', "-", 1)
}

/// Resolve `(tarball_name, pack_destination)` from the `--out` template
/// or the default `<name>-<version>.tgz`. `--out` and
/// `--pack-destination` are mutually exclusive.
pub(super) fn resolve_output(
    opts: &PackOutputOptions,
    normalized_name: &str,
    version: &str,
) -> Result<(String, Option<String>), PackError> {
    resolve_output_values(
        opts.out.as_deref(),
        opts.destination.as_deref(),
        normalized_name,
        version,
    )
}

pub(super) fn resolve_output_values(
    out: Option<&str>,
    pack_destination: Option<&str>,
    normalized_name: &str,
    version: &str,
) -> Result<(String, Option<String>), PackError> {
    let Some(out) = out else {
        return Ok((
            format!("{normalized_name}-{version}.tgz"),
            pack_destination.map(str::to_owned),
        ));
    };
    if pack_destination.is_some() {
        return Err(PackError::OutAndPackDestination);
    }
    let prepared = out.replace("%s", normalized_name).replace("%v", version);
    let prepared_path = Path::new(&prepared);
    // `--out .`, `--out ..`, or `--out ""` resolve to no filename; the
    // join would then target a directory and the write would fail with a
    // confusing OS error, so reject the option up front.
    let Some(tarball_name) = prepared_path
        .file_name()
        .map(OsStr::to_string_lossy)
        .map(Cow::into_owned)
    else {
        return Err(PackError::InvalidOut { out: out.to_owned() });
    };
    let parent = prepared_path
        .parent()
        .map(Path::to_string_lossy)
        .map(Cow::into_owned)
        .unwrap_or_default();
    let pack_destination =
        if parent.is_empty() { pack_destination.map(str::to_owned) } else { Some(parent) };
    Ok((tarball_name, pack_destination))
}

/// Compute the uncanonicalized destination directory and tarball filename for
/// a project without probing the filesystem.
pub fn pack_output_parts(
    base_dir: &Path,
    out: Option<&str>,
    pack_destination: Option<&str>,
    published_name: &str,
    published_version: &str,
) -> Result<(PathBuf, String), PackError> {
    let normalized_name = normalize_tarball_name(published_name);
    let version = strip_build_metadata(published_version);
    let (tarball_name, destination) =
        resolve_output_values(out, pack_destination, &normalized_name, version)?;
    Ok((resolve_dest_dir_from_base(base_dir, destination.as_deref()), tarball_name))
}

/// Resolve the path a pack will write from the manifest identity and output
/// options. Recursive callers use this before dispatch to keep projects that
/// share a destination from packing concurrently.
pub fn pack_output_path(
    base_dir: &Path,
    out: Option<&str>,
    pack_destination: Option<&str>,
    published_name: &str,
    published_version: &str,
) -> Result<PathBuf, PackError> {
    let (dest_dir, tarball_name) =
        pack_output_parts(base_dir, out, pack_destination, published_name, published_version)?;
    Ok(canonicalize_output_key(&dest_dir).join(tarball_name))
}

/// Resolve the directory the tarball is written into.
pub(super) fn resolve_dest_dir(
    source_dir: &Path,
    output: &PackOutputOptions,
    pack_destination: Option<&str>,
) -> PathBuf {
    let base_dir = output.base_dir.as_deref().unwrap_or(source_dir);
    resolve_dest_dir_from_base(base_dir, pack_destination)
}

pub(super) fn resolve_dest_dir_from_base(
    base_dir: &Path,
    pack_destination: Option<&str>,
) -> PathBuf {
    match pack_destination {
        Some(destination) if Path::new(destination).is_absolute() => PathBuf::from(destination),
        Some(destination) => base_dir.join(destination),
        None => base_dir.to_path_buf(),
    }
}

/// A pack output filename, matched the way case- and
/// normalization-insensitive filesystems such as APFS look names up.
pub(super) struct OutputName<'name> {
    name: &'name OsStr,
    folded: String,
}

impl<'name> OutputName<'name> {
    pub(super) fn new(name: &'name OsStr) -> Self {
        Self { name, folded: folded_output_name(name) }
    }

    pub(super) fn matches(&self, other: &OsStr) -> bool {
        self.name == other
            || self.name.eq_ignore_ascii_case(other)
            || ((!self.name.as_encoded_bytes().is_ascii() || !other.as_encoded_bytes().is_ascii())
                && self.folded == folded_output_name(other))
    }
}

fn folded_output_name(name: &OsStr) -> String {
    DecomposingNormalizerBorrowed::new_nfd()
        .normalize(&lowercase_output_name(name))
        .into_owned()
}

fn lowercase_output_name(name: &OsStr) -> String {
    // Lowercase each character on its own, because `str::to_lowercase`
    // turns a word-final `Σ` into `ς`, which case folding maps to `σ`.
    name.to_string_lossy()
        .chars()
        .flat_map(char::to_lowercase)
        .map(|character| if character == 'ς' { 'σ' } else { character })
        .collect()
}

pub(super) fn output_could_be_packed(
    files_map: &indexmap::IndexMap<String, PathBuf>,
    dest_file: &Path,
) -> bool {
    let Some(dest_name) = dest_file.file_name() else {
        return false;
    };
    let dest_name = OutputName::new(dest_name);
    let dest_parent = dest_file.parent().map(realpath_missing);
    files_map
        .iter()
        .any(|(name, path)| {
            !is_manifest_entry(name)
                && path
                    .file_name()
                    .is_some_and(|path_name| dest_name.matches(path_name))
                && path.parent().map(realpath_missing) == dest_parent
        })
}

/// The directory entries that are the existing output at `dest`: every name
/// matching `dest` that is the same file, whichever of them the filesystem
/// resolves `dest` to.
pub(super) fn existing_output_entries(dest: &Path) -> Result<Vec<PathBuf>, PackError> {
    let read_error = |path: &Path| {
        let path = path.display().to_string();
        move |source| PackError::ReadFile { path, source }
    };
    match std::fs::symlink_metadata(dest) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(read_error(dest)(error)),
        Ok(_) => {}
    }
    let parent = dest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let directory = std::fs::canonicalize(parent).map_err(read_error(parent))?;
    let filename = dest.file_name().expect("pack output has a filename");
    let output_name = OutputName::new(filename);
    let mut alternates = Vec::new();
    // Read the directory entry instead of canonicalizing `dest`, which
    // follows a final symlink.
    for entry in std::fs::read_dir(&directory).map_err(read_error(&directory))? {
        let entry = entry.map_err(read_error(&directory))?;
        let name = entry.file_name();
        if output_name.matches(&name) {
            alternates.push(entry.path());
        }
    }
    output_aliases(alternates, dest)
}

/// Keep the alternate spellings that are the same file as `dest`. A
/// filesystem that folds case but not normalization, or the reverse, keeps
/// other matching names as distinct siblings, and every hard link to the
/// output carries the previous archive.
pub(super) fn output_aliases(
    alternates: Vec<PathBuf>,
    dest: &Path,
) -> Result<Vec<PathBuf>, PackError> {
    let mut aliases = Vec::new();
    for alternate in alternates {
        match pnpm_fs::is_same_entry(&alternate, dest) {
            Ok(true) => aliases.push(alternate),
            Ok(false) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(PackError::ReadFile { path: alternate.display().to_string(), source });
            }
        }
    }
    Ok(aliases)
}

/// The reported tarball path: relative to the project root when the
/// tarball landed there, otherwise the absolute destination path.
pub(super) fn packed_tarball_path(
    project_dir: &Path,
    publish_dir: &Path,
    dest_dir: &Path,
    tarball_name: &str,
) -> String {
    if project_dir != dest_dir {
        return dest_dir
            .join(tarball_name)
            .display()
            .to_string();
    }
    pathdiff::diff_paths(publish_dir.join(tarball_name), project_dir)
        .unwrap_or_else(|| PathBuf::from(tarball_name))
        .display()
        .to_string()
}

/// `version` without its `+<build>` metadata segment.
pub(super) fn strip_build_metadata(version: &str) -> &str {
    version.split_once('+').map_or(version, |(base, _)| base)
}

/// Resolve a path's realpath, falling back to the input when it doesn't
/// exist yet (used for the lifecycle `INIT_CWD`-adjacent modules dir).
pub(super) fn realpath_missing(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

pub(super) fn create_dest_dir<Sys: FsCreateDirAll>(dest_dir: &Path) -> Result<(), PackError> {
    Sys::create_dir_all(dest_dir)
        .map_err(|source| PackError::CreateDir { path: dest_dir.display().to_string(), source })
}
