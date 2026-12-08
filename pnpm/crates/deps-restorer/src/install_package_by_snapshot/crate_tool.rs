//! The fetch of a `crate:` tool: its build, which the registered
//! [`pnpm_crate_tool::CrateToolBuilder`] runs or finds in the store.

use super::{
    InstallPackageBySnapshot,
    InstallPackageBySnapshotError,
    fetch::{
        ExtractedPackageMetadata,
        FetchedCasPaths,
        walk_directory,
    },
};
use pnpm_crate_tool::{
    LockedCrateTool,
    MANIFEST_FILE,
};
use pnpm_directory_fetcher::CopyFiles;
use pnpm_lockfile::{
    CrateResolution,
    PackageKey,
};
use std::sync::Arc;

impl InstallPackageBySnapshot<'_> {
    pub(super) async fn fetch_crate_tool(
        &self,
        package_key: &PackageKey,
        resolution: &CrateResolution,
    ) -> Result<FetchedCasPaths, InstallPackageBySnapshotError> {
        let package_key_text = package_key.to_string();
        let build_failed = |message: String| InstallPackageBySnapshotError::CrateBuild {
            package_key: package_key_text.clone(),
            message,
        };
        let suffix = &package_key.without_peer().suffix;
        let Some((name, version)) = suffix.crate_tool() else {
            return Err(build_failed("the lockfile key names no crate".to_string()));
        };
        self.check_crate_build_approval(name, version)?;
        let builder = pnpm_crate_tool::builder().map_err(|error| build_failed(error.to_string()))?;
        let built = builder
            .build(LockedCrateTool { name, version, resolution })
            .await
            .map_err(|report| build_failed(render_report(&report)))?;
        let manifest_path = built.join(MANIFEST_FILE);
        let manifest = std::fs::read(&manifest_path)
            .map_err(|error| format!("read {}: {error}", manifest_path.display()))
            .and_then(|manifest| {
                serde_json::from_slice::<serde_json::Value>(&manifest)
                    .map_err(|error| format!("parse {}: {error}", manifest_path.display()))
            })
            .map_err(build_failed)?;
        let output = walk_directory(built, CopyFiles::AllFiles)
            .map_err(InstallPackageBySnapshotError::DirectoryFetch)?;
        let extracted = ExtractedPackageMetadata {
            manifest: Some(Arc::new(manifest)),
            requires_build: Some(false),
            bins: None,
        };
        Ok((Arc::new(pnpm_fs::cas_paths_from_paths(output.files_map)), extracted, true))
    }

    /// A crate tool builds only with an approval of its crate's name in
    /// `allowBuilds`, as an npm package runs its scripts only with one of
    /// its own.
    fn check_crate_build_approval(
        &self,
        name: &str,
        version: &str,
    ) -> Result<(), InstallPackageBySnapshotError> {
        match self.ctx.allow_build_policy.check(&format!("{name}@{version}")) {
            Some(true) => Ok(()),
            Some(false) | None => Err(InstallPackageBySnapshotError::CrateBuildNotApproved {
                crate_name: name.to_string(),
            }),
        }
    }
}

/// `report` and its causes, on one line.
fn render_report(report: &miette::Report) -> String {
    report
        .chain()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}
