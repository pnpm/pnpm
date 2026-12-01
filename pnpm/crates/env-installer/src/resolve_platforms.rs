//! `supportedArchitectures.resolve` in the env lockfile: which optional
//! packages a group records, and whether the group was resolved for the
//! platforms the setting names.

use crate::{
    manifest_lockfile::runs_on_any,
    options::ConfigDepsInstallOptions,
};
use pnpm_lockfile::{
    EnvDependencyGroup,
    EnvLockfile,
};
use pnpm_package_is_installable::{
    SupportedArchitectures,
    SupportedPlatform,
};
use serde_json::Value;

/// Whether `group` of `env_lockfile` was resolved for `resolve_platforms`,
/// or for every platform when it is `None`.
pub(crate) fn covers_resolve_platforms(
    env_lockfile: &EnvLockfile,
    group: EnvDependencyGroup,
    resolve_platforms: Option<&[SupportedPlatform]>,
) -> bool {
    env_lockfile.resolve_platforms(group)
        == resolve_platforms.map(SupportedPlatform::sorted_names).as_deref()
}

/// Record that `group` was resolved for the platforms `opts` names.
pub(crate) fn record_resolve_platforms(
    env_lockfile: &mut EnvLockfile,
    group: EnvDependencyGroup,
    opts: &ConfigDepsInstallOptions<'_>,
) {
    env_lockfile.set_resolve_platforms(
        group,
        opts.lockfile.resolve_platforms.map(SupportedPlatform::sorted_names),
    );
}

/// The optional packages an env lockfile group records.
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
