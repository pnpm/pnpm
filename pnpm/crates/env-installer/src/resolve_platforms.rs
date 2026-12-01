//! `supportedArchitectures.resolve` in the env lockfile: which optional
//! subdependencies of config dependencies it records, and whether they were
//! resolved for the platforms the setting names. `packageManagerDependencies`
//! records every platform, since the pinned pnpm runs on every machine.

use crate::{
    manifest_lockfile::runs_on_any,
    options::ConfigDepsInstallOptions,
};
use pnpm_lockfile::EnvLockfile;
use pnpm_package_is_installable::{
    SupportedArchitectures,
    SupportedPlatform,
};
use serde_json::Value;

/// Whether the config dependencies of `env_lockfile` were resolved for
/// `resolve_platforms`, or for every platform when it is `None`.
pub(crate) fn covers_resolve_platforms(
    env_lockfile: &EnvLockfile,
    resolve_platforms: Option<&[SupportedPlatform]>,
) -> bool {
    env_lockfile.resolve_platforms()
        == resolve_platforms.map(SupportedPlatform::sorted_names).as_deref()
}

/// Record that the config dependencies were resolved for the platforms
/// `opts` names.
pub(crate) fn record_resolve_platforms(
    env_lockfile: &mut EnvLockfile,
    opts: &ConfigDepsInstallOptions<'_>,
) {
    env_lockfile.set_resolve_platforms(opts.lockfile.resolve_platforms.map(
        SupportedPlatform::sorted_names,
    ));
}

/// The optional subdependencies of config dependencies the env lockfile
/// records.
pub(crate) struct OptionalPackageFilter(Option<SupportedArchitectures>);

impl OptionalPackageFilter {
    pub(crate) fn new(opts: &ConfigDepsInstallOptions<'_>) -> Self {
        Self(
            opts.lockfile.resolve_platforms
                .map(<[_]>::to_vec)
                .map(SupportedArchitectures::Platforms),
        )
    }

    /// Whether the optional package `name` with `manifest` runs on one of
    /// the `resolve` platforms.
    pub(crate) fn admits(
        &self,
        name: &str,
        manifest: Option<&Value>,
        opts: &ConfigDepsInstallOptions<'_>,
    ) -> bool {
        self.0
            .as_ref()
            .is_none_or(|platforms| runs_on_any(name, manifest, platforms, &opts.platform))
    }
}
