//! `supportedArchitectures.resolve` in the env lockfile: which optional
//! subdependencies of config dependencies it records, and whether they were
//! resolved for the platforms the setting names. `packageManagerDependencies`
//! records every platform, since the pinned pnpm runs on every machine.

use crate::{
    manifest_lockfile::runs_on_any,
    options::ConfigDepsInstallOptions,
};
use pnpm_lockfile::{
    EnvLockfile,
    PackageKey,
    package_manager_closure,
};
use pnpm_package_is_installable::{
    SupportedArchitectures,
    SupportedPlatform,
};
use pnpm_workspace_state::ConfigDependency;
use serde_json::Value;
use std::collections::BTreeMap;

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
/// `opts` names. A config dependency the env lockfile keeps without a
/// declaration, as a bootstrap pass does, is not resolved again. While one
/// is there, a record that differs from `opts` becomes an empty list, which
/// matches no setting, so that the next pass resolves them all again, as
/// a merge of two coverages does.
pub(crate) fn record_resolve_platforms(
    env_lockfile: &mut EnvLockfile,
    config_deps: &BTreeMap<String, ConfigDependency>,
    opts: &ConfigDepsInstallOptions<'_>,
) {
    let recorded = &env_lockfile.root_importer_mut().config_dependencies;
    let keeps_undeclared = recorded
        .keys()
        .any(|name| !config_deps.contains_key(name));
    let resolve_platforms = if keeps_undeclared {
        if covers_resolve_platforms(env_lockfile, opts.lockfile.resolve_platforms) {
            return;
        }
        Some(Vec::new())
    } else {
        (!recorded.is_empty())
            .then(|| opts.lockfile.resolve_platforms.map(SupportedPlatform::sorted_names))
            .flatten()
    };
    env_lockfile.set_resolve_platforms(resolve_platforms);
}

/// The optional subdependencies of config dependencies the env lockfile
/// records.
pub(crate) struct OptionalPackageFilter(Option<SupportedArchitectures>);

impl OptionalPackageFilter {
    /// The filter for the optional subdependencies of `parent` with
    /// `manifest`. A parent that `packageManagerDependencies` reaches as
    /// well keeps every platform, since the pinned pnpm runs on every
    /// machine.
    pub(crate) fn new(
        env_lockfile: &EnvLockfile,
        parent: &str,
        manifest: &Value,
        opts: &ConfigDepsInstallOptions<'_>,
    ) -> Self {
        let shared = manifest
            .get("version")
            .and_then(Value::as_str)
            .and_then(|version| format!("{parent}@{version}").parse::<PackageKey>().ok())
            .is_some_and(|key| package_manager_closure(env_lockfile).contains(&key));
        Self(
            opts.lockfile.resolve_platforms
                .filter(|_| !shared)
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
