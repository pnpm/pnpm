//! A tool that a registered builder leaves in the store as a directory: a
//! build of a crate, or the commands of a Python environment. Its
//! [`MANIFEST_FILE`] names the commands, and the install links its files.

use super::{
    InstallPackageBySnapshotError,
    fetch::{
        ExtractedPackageMetadata,
        FetchedCasPaths,
        walk_directory,
    },
};
use pnpm_crate_tool::MANIFEST_FILE;
use pnpm_directory_fetcher::CopyFiles;
use std::{
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// Why a builder's directory cannot be installed.
pub(super) enum BuiltToolError {
    /// The [`MANIFEST_FILE`] is missing or is not JSON.
    Manifest(String),
    Install(InstallPackageBySnapshotError),
}

/// The files of the tool in `built`, with the manifest that names its
/// commands.
pub(super) fn fetch_built_tool(built: PathBuf) -> Result<FetchedCasPaths, BuiltToolError> {
    let manifest = read_manifest(&built).map_err(BuiltToolError::Manifest)?;
    let output = walk_directory(built, CopyFiles::AllFiles)
        .map_err(InstallPackageBySnapshotError::DirectoryFetch)
        .map_err(BuiltToolError::Install)?;
    let extracted = ExtractedPackageMetadata {
        manifest: Some(Arc::new(manifest)),
        requires_build: Some(false),
        bins: None,
    };
    Ok((Arc::new(pnpm_fs::cas_paths_from_paths(output.files_map)), extracted, true))
}

fn read_manifest(built: &Path) -> Result<serde_json::Value, String> {
    let path = built.join(MANIFEST_FILE);
    let manifest =
        std::fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
    serde_json::from_slice(&manifest).map_err(|error| format!("parse {}: {error}", path.display()))
}

/// `report` and its causes, on one line.
pub(super) fn render_report(report: &miette::Report) -> String {
    report
        .chain()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}
