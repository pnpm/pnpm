//! The fetch of a `pypi:` tool: the commands of its environment, which the
//! registered [`pnpm_pypi_tool::PypiToolBuilder`] installs or finds in the
//! store.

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
use pnpm_lockfile::SnapshotEntry;
use pnpm_pypi_tool::{
    LockedPypiTool,
    PypiEnvironment,
};

impl InstallPackageBySnapshot<'_> {
    /// Installing a wheel runs none of its code, so this needs no approval
    /// in `allowBuilds`.
    pub(super) async fn fetch_pypi_tool(
        &self,
        fetch: &SnapshotFetch<'_>,
        snapshot: &SnapshotEntry,
    ) -> Result<FetchedCasPaths, InstallPackageBySnapshotError> {
        let install_failed = |message: String| InstallPackageBySnapshotError::PypiToolInstall {
            package_key: fetch.package_key.to_string(),
            message,
        };
        let Some(version) = fetch.package_key.suffix.pypi_version() else {
            return Err(install_failed("the lockfile key names no version".to_string()));
        };
        let name = fetch.package_key.name.to_string();
        let environment =
            PypiEnvironment::of_locked(fetch.package_key, self.packages, Some(snapshot))
                .map_err(|error| error.to_string())
                .map_err(install_failed)?;
        let tool = LockedPypiTool { name: &name, version, environment: &environment };
        let builder =
            pnpm_pypi_tool::builder().map_err(|error| error.to_string()).map_err(install_failed)?;
        let built = builder
            .build(tool)
            .await
            .map_err(|report| render_report(&report))
            .map_err(install_failed)?;
        fetch_built_tool(built)
            .map_err(|error| match error {
                BuiltToolError::Manifest(message) => install_failed(message),
                BuiltToolError::Install(error) => error,
            })
    }
}
