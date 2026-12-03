//! Reading the `package.json` of an archive already extracted to the
//! content-addressed store.

use crate::{
    MAX_UNTRUSTED_PREALLOC_BYTES,
    PLACEHOLDER_PACKAGE_JSON,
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
    let bytes = read_cas_file(cas_paths, relative_path).await?;
    Ok(bytes
        .and_then(|bytes| parse_cas_manifest(&bytes, relative_path))
        .as_ref()
        .and_then(normalize_bundled_manifest))
}

/// Read `relative_path` out of extracted CAS paths as the manifest that
/// names the package at resolution time.
///
/// - `None` when the archive ships no such file.
/// - The bundled-manifest subset otherwise, or an empty object when
///   nothing survives the narrowing or the file is not JSON. The
///   resolver then reports the missing name, as it does for a `file:`
///   tarball with such a manifest.
pub(crate) async fn read_resolution_manifest(
    cas_paths: &pnpm_fs::CasPaths,
    relative_path: &str,
) -> Result<Option<serde_json::Value>, TarballError> {
    let bytes = read_cas_file(cas_paths, relative_path).await?;
    Ok(bytes.map(|bytes| resolution_manifest_of(&bytes, relative_path)))
}

/// [`read_resolution_manifest`] for the archive root, where extraction
/// writes pnpm's placeholder `package.json` for an archive that ships none.
///
/// A root `package.json` byte-identical to [`PLACEHOLDER_PACKAGE_JSON`]
/// reads as none, whether pnpm wrote it or the archive shipped it: CAS paths
/// read back from a cache slot no longer say which. Such an archive resolves
/// as one that ships no `package.json`. Any other root `package.json`,
/// including one with a `_pnpmPlaceholder` field, reads as a manifest.
pub(crate) async fn read_root_resolution_manifest(
    cas_paths: &pnpm_fs::CasPaths,
) -> Result<Option<serde_json::Value>, TarballError> {
    let bytes = read_cas_file(cas_paths, "package.json").await?;
    Ok(bytes
        .filter(|bytes| bytes != PLACEHOLDER_PACKAGE_JSON)
        .map(|bytes| resolution_manifest_of(&bytes, "package.json")))
}

fn resolution_manifest_of(bytes: &[u8], relative_path: &str) -> serde_json::Value {
    parse_cas_manifest(bytes, relative_path)
        .as_ref()
        .and_then(normalize_bundled_manifest)
        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()))
}

/// `None` when `bytes` do not parse as JSON.
fn parse_cas_manifest(bytes: &[u8], relative_path: &str) -> Option<serde_json::Value> {
    parse_manifest_bytes(bytes)
        .inspect_err(|error| {
            tracing::debug!(
                ?error,
                relative_path,
                "package.json in extracted archive failed to parse as JSON",
            );
        })
        .ok()
}

/// The bytes at `relative_path` of extracted CAS paths, `None` when there
/// is no such file.
async fn read_cas_file(
    cas_paths: &pnpm_fs::CasPaths,
    relative_path: &str,
) -> Result<Option<Vec<u8>>, TarballError> {
    let Some(cas_path) = cas_paths.get(relative_path) else { return Ok(None) };
    let file_size = tokio::fs::metadata(cas_path).await
        .map_err(|source| TarballError::ReadLocalTarball { path: cas_path.path.clone(), source })?
        .len();
    if file_size > MAX_UNTRUSTED_PREALLOC_BYTES as u64 {
        return Err(oversized_manifest_error(file_size));
    }
    let bytes = tokio::fs::read(cas_path).await
        .map_err(|source| TarballError::ReadLocalTarball { path: cas_path.path.clone(), source })?;
    Ok(Some(bytes))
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
