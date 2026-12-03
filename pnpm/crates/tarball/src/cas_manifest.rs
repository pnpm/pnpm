//! Reading the `package.json` of an archive already extracted to the
//! content-addressed store.

use crate::{
    MAX_UNTRUSTED_PREALLOC_BYTES,
    TarballError,
    oversized_manifest_error,
};
use pnpm_package_manifest::{
    normalize_bundled_manifest,
    parse_manifest_bytes,
};

/// Read `relative_path` out of extracted CAS paths and return the
/// bundled-manifest subset. Missing or unparsable JSON is `None` so
/// the caller can degrade rather than fail the resolve.
pub async fn read_cas_package_json(
    cas_paths: &pnpm_fs::CasPaths,
    relative_path: &str,
) -> Result<Option<serde_json::Value>, TarballError> {
    let parsed = read_cas_manifest(cas_paths, relative_path).await?;
    Ok(parsed
        .flatten()
        .as_ref()
        .and_then(normalize_bundled_manifest))
}

/// Read `relative_path` out of extracted CAS paths as the manifest that
/// names the package at resolution time.
///
/// - `None` when the archive ships no such file.
/// - The bundled-manifest subset otherwise, or [`empty_manifest`] when
///   nothing survives the narrowing or the file is not JSON. The
///   resolver then reports the missing name, as it does for a `file:`
///   tarball with such a manifest.
pub(crate) async fn read_resolution_manifest(
    cas_paths: &pnpm_fs::CasPaths,
    relative_path: &str,
) -> Result<Option<serde_json::Value>, TarballError> {
    let parsed = read_cas_manifest(cas_paths, relative_path).await?;
    Ok(parsed.map(|parsed| resolution_manifest_of(parsed.as_ref())))
}

/// [`read_resolution_manifest`] for the archive root of CAS paths that no
/// longer say whether extraction wrote pnpm's placeholder `package.json`.
/// A root `package.json` carrying `_pnpmPlaceholder` reads as none, so an
/// archive that ships such a file resolves as one that ships none.
pub(crate) async fn read_root_resolution_manifest(
    cas_paths: &pnpm_fs::CasPaths,
) -> Result<Option<serde_json::Value>, TarballError> {
    let Some(parsed) = read_cas_manifest(cas_paths, "package.json").await? else {
        return Ok(None);
    };
    if parsed.as_ref().is_some_and(is_placeholder_manifest) {
        return Ok(None);
    }
    Ok(Some(resolution_manifest_of(parsed.as_ref())))
}

/// The manifest resolution reads for a `package.json` that keeps no
/// bundled field: it names no package.
pub(crate) fn empty_manifest() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

fn resolution_manifest_of(parsed: Option<&serde_json::Value>) -> serde_json::Value {
    parsed.and_then(normalize_bundled_manifest).unwrap_or_else(empty_manifest)
}

/// Whether `parsed` is the placeholder pnpm writes for an archive that
/// ships no `package.json`.
fn is_placeholder_manifest(parsed: &serde_json::Value) -> bool {
    parsed.get("_pnpmPlaceholder").is_some()
}

/// The JSON at `relative_path` of extracted CAS paths: `None` when there
/// is no such file, `Some(None)` when it does not parse.
async fn read_cas_manifest(
    cas_paths: &pnpm_fs::CasPaths,
    relative_path: &str,
) -> Result<Option<Option<serde_json::Value>>, TarballError> {
    let Some(cas_path) = cas_paths.get(relative_path) else { return Ok(None) };
    let file_size = tokio::fs::metadata(cas_path).await
        .map_err(|source| TarballError::ReadLocalTarball { path: cas_path.path.clone(), source })?
        .len();
    if file_size > MAX_UNTRUSTED_PREALLOC_BYTES as u64 {
        return Err(oversized_manifest_error(file_size));
    }
    let bytes = tokio::fs::read(cas_path).await
        .map_err(|source| TarballError::ReadLocalTarball { path: cas_path.path.clone(), source })?;
    match parse_manifest_bytes(&bytes) {
        Ok(parsed) => Ok(Some(Some(parsed))),
        Err(error) => {
            tracing::debug!(
                ?error,
                relative_path,
                "package.json in extracted archive failed to parse as JSON",
            );
            Ok(Some(None))
        }
    }
}

/// Read `<subdir>/package.json` out of a freshly extracted archive.
///
/// Extraction only stashes the *root* `package.json` on the
/// [`pnpm_store_dir::PackageFilesIndex`], so a package living in a subdirectory of the
/// archive has to be read back from the CAS. Returns `None` when the
/// subdirectory has no `package.json`, matching the root path's
/// best-effort contract, the caller degrades rather than failing the
/// resolve.
pub async fn read_subdir_manifest(
    cas_paths: &pnpm_fs::CasPaths,
    subdir: &str,
) -> Result<Option<serde_json::Value>, TarballError> {
    read_cas_package_json(cas_paths, &subdir_manifest_path(subdir)).await
}

/// The key of `<subdir>/package.json` in an archive's CAS paths.
///
/// `cas_paths` is keyed by the archive-relative path left after the
/// top-level prefix strip; the resolution's `path` keeps the leading
/// slash it was written with (`#path:/packages/foo`).
pub(crate) fn subdir_manifest_path(subdir: &str) -> String {
    format!("{}/package.json", subdir.trim_matches('/'))
}
