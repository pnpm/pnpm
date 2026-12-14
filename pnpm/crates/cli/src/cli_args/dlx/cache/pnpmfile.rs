use std::{
    ffi::OsStr,
    fs,
    path::{
        Path,
        PathBuf,
    },
};

use miette::{
    Context,
    IntoDiagnostic,
};

/// What a pnpmfile candidate path names. `None` when it is absent. Any
/// other filesystem error propagates: treating it as absent would silently
/// drop an explicitly configured hook from the cache key.
fn file_type(path: &Path) -> miette::Result<Option<fs::FileType>> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata.file_type())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error)
            .into_diagnostic()
            .wrap_err_with(|| format!("checking the pnpmfile at {}", path.display())),
    }
}

fn is_file(path: &Path) -> miette::Result<bool> {
    Ok(file_type(path)?.is_some_and(|file_type| file_type.is_file()))
}

/// Content-hash the pnpmfile Node loads for `path`, or `None` when no file
/// resolves. A file that disappears between resolution and hashing
/// contributes nothing; any other read error is reported.
pub(super) fn hash_pnpmfile(path: &Path) -> Option<miette::Result<String>> {
    let resolved = match resolve_pnpmfile_path(path) {
        Ok(resolved) => resolved?,
        Err(error) => return Some(Err(error)),
    };
    match pnpm_crypto_hash::create_hex_hash_from_file(&resolved) {
        Ok(hash) => Some(Ok(hash)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => Some(
            Err(error)
                .into_diagnostic()
                .wrap_err_with(|| format!("reading the pnpmfile at {}", resolved.display())),
        ),
    }
}

/// The first `path` with one of `suffixes` appended that names a file, or
/// `None` when none does.
fn first_suffix_file(path: &Path, suffixes: &[&str]) -> miette::Result<Option<PathBuf>> {
    for suffix in suffixes {
        let candidate = append_suffix(path, suffix);
        if is_file(&candidate)? {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// The file to hash for a configured pnpmfile path, the first of:
///
/// - the path itself, when it names a file;
/// - for a path without a module extension, the path with `.js`, `.json` or
///   `.node` appended, the suffixes `require` tries;
/// - an error, when the path names anything else, such as a directory;
/// - for a path without a module extension, the `.cjs` sibling. Node does not
///   load it, but the existence probe in `pnpmfile_exists` accepts it as the
///   configured file, so it keeps the key apart from an install cached with
///   no pnpmfile.
pub(super) fn resolve_pnpmfile_path(path: &Path) -> miette::Result<Option<PathBuf>> {
    let literal = file_type(path)?;
    if literal.is_some_and(|file_type| file_type.is_file()) {
        return Ok(Some(path.to_path_buf()));
    }
    let names_a_module = path
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| matches!(extension, "cjs" | "js" | "mjs"));
    if !names_a_module {
        // Only the suffixes `require` tries before falling back to a
        // directory index win over a directory: a `.cjs` sibling is not the
        // file Node loads when the path names a directory with an index.
        if let Some(found) = first_suffix_file(path, &["js", "json", "node"])? {
            return Ok(Some(found));
        }
    }
    // A path that exists but is not a file errors rather than resolving to
    // nothing: dropping it would leave the hook out of the cache key, so an
    // install cached without the hook could be reused.
    if literal.is_some() {
        miette::bail!("the configured pnpmfile at {} is not a file", path.display());
    }
    if !names_a_module && let Some(found) = first_suffix_file(path, &["cjs"])? {
        return Ok(Some(found));
    }
    Ok(None)
}

/// Appends `.suffix` to the full file name.
fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut candidate = path.as_os_str().to_owned();
    candidate.push(".");
    candidate.push(suffix);
    PathBuf::from(candidate)
}
