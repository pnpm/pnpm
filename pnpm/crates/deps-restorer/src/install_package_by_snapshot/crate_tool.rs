//! The fetch of a `crate:` tool: its build, which the registered
//! [`pnpm_crate_tool::CrateToolBuilder`] runs or finds in the store.

use super::{
    InstallPackageBySnapshot,
    InstallPackageBySnapshotError,
    built_tool::{
        BuiltToolError,
        fetch_built_tool,
        render_report,
    },
    fetch::{
        FetchedCasPaths,
        SnapshotFetch,
    },
};
use pnpm_crate_tool::LockedCrateTool;
use pnpm_lockfile::{
    CrateResolution,
    PackageKey,
};
use std::path::PathBuf;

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
        fetch_built_tool(built)
            .map_err(|error| match error {
                BuiltToolError::Manifest(message) => build_failed(message),
                BuiltToolError::Install(error) => error,
            })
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
