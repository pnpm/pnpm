//! The fetch of a `crate:` tool: its build, which the registered
//! [`pnpm_crate_tool::CrateToolBuilder`] runs or finds in the store.

use super::{
    InstallPackageBySnapshot,
    InstallPackageBySnapshotError,
    fetch::{
        ExtractedPackageMetadata,
        FetchedCasPaths,
        SnapshotFetch,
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
use std::{
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

impl InstallPackageBySnapshot<'_> {
    pub(super) async fn fetch_crate_tool(
        &self,
        fetch: &SnapshotFetch<'_>,
        resolution: &CrateResolution,
    ) -> Result<FetchedCasPaths, InstallPackageBySnapshotError> {
        let build_failed = |message: String| InstallPackageBySnapshotError::CrateBuild {
            package_key: fetch.package_key.to_string(),
            message,
        };
        let Some(version) = fetch.package_key.suffix.crate_version() else {
            return Err(build_failed("the lockfile key names no crate version".to_string()));
        };
        let name = fetch.package_key.name.to_string();
        self.check_crate_build_approval(fetch.package_key, name.clone())?;
        let version = version.to_string();
        let tool = LockedCrateTool { name: &name, version: &version, resolution };
        let built = build(tool).await
            .map_err(|failure| match failure {
                BuildFailure::FrozenStore(error) => {
                    InstallPackageBySnapshotError::CrateFrozenStore(error)
                }
                BuildFailure::Other(message) => build_failed(message),
            })?;
        let manifest = read_manifest(&built).map_err(build_failed)?;
        let output = walk_directory(built, CopyFiles::AllFiles)
            .map_err(InstallPackageBySnapshotError::DirectoryFetch)?;
        let extracted = ExtractedPackageMetadata {
            manifest: Some(Arc::new(manifest)),
            requires_build: Some(false),
            bins: None,
        };
        Ok((Arc::new(pnpm_fs::cas_paths_from_paths(output.files_map)), extracted, true))
    }

    /// A crate tool builds only with an approval in `allowBuilds` of
    /// `crate:<name>` or of its exact key, `<name>@crate:<version>`, or under
    /// `dangerouslyAllowAllBuilds`. An approval of an npm package of the same
    /// name approves another artifact.
    fn check_crate_build_approval(
        &self,
        package_key: &PackageKey,
        crate_name: String,
    ) -> Result<(), InstallPackageBySnapshotError> {
        let approval_key = package_key.without_peer().to_string();
        match self.ctx.allow_build_policy.check(&approval_key) {
            Some(true) => Ok(()),
            Some(false) => {
                Err(InstallPackageBySnapshotError::CrateBuildDenied { crate_name, approval_key })
            }
            None => Err(InstallPackageBySnapshotError::CrateBuildNotApproved {
                crate_name,
                approval_key,
            }),
        }
    }
}

/// Why [`build`] produced no build.
enum BuildFailure {
    FrozenStore(pnpm_crate_tool::FrozenStoreNeedsBuildError),
    Other(String),
}

/// The directory of the build of `tool`.
async fn build(tool: LockedCrateTool<'_>) -> Result<PathBuf, BuildFailure> {
    let builder = pnpm_crate_tool::builder()
        .map_err(|error| error.to_string())
        .map_err(BuildFailure::Other)?;
    builder
        .build(tool)
        .await
        .map_err(|report| {
            match report.downcast_ref::<pnpm_crate_tool::FrozenStoreNeedsBuildError>() {
                Some(error) => BuildFailure::FrozenStore(error.clone()),
                None => BuildFailure::Other(render_report(&report)),
            }
        })
}

/// The [`MANIFEST_FILE`] of the build in `built`.
fn read_manifest(built: &Path) -> Result<serde_json::Value, String> {
    let path = built.join(MANIFEST_FILE);
    let manifest =
        std::fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
    serde_json::from_slice(&manifest).map_err(|error| format!("parse {}: {error}", path.display()))
}

/// `report` and its causes, on one line.
fn render_report(report: &miette::Report) -> String {
    report
        .chain()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}
