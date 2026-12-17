//! What the recorded scope routes prove about the held projects.

use super::{
    ManifestStat,
    ProjectStatus,
    Stale,
};
use crate::{
    install_state::settings::ComparedRegistryRoutes,
    optimistic_repeat_install::freshness::GatePolicy,
};
use pnpm_workspace_state::WorkspaceState;

pub(super) fn require_recorded_registry_routes(
    state: &WorkspaceState,
    held: &[&ManifestStat<'_>],
    policy: &GatePolicy<'_>,
) -> Result<(), Stale> {
    if policy.registry_routes != ComparedRegistryRoutes::Skipped
        && held.iter().any(|stat| registry_routes_unproven(state, stat))
    {
        return Err(Stale::SettingChanged("registryRoutes"));
    }
    Ok(())
}

/// A plain lockfile key cannot prove which registry an unrecorded project
/// used.
fn registry_routes_unproven(state: &WorkspaceState, stat: &ManifestStat<'_>) -> bool {
    state.settings.installed_registry_routes.is_some()
        && stat.status == ProjectStatus::Unrecorded
        && crate::install_state::manifest_has_runtime_deps(stat.manifest)
}

/// The `held` projects a passing check may record as installed. A gate that
/// skips the route comparison passes on a project whose routes are unproven,
/// and leaves it unrecorded for the install gate.
pub(in crate::optimistic_repeat_install) fn recordable_projects<'a>(
    state: &WorkspaceState,
    held: &[&'a ManifestStat<'a>],
) -> Vec<&'a ManifestStat<'a>> {
    held.iter()
        .copied()
        .filter(|stat| !registry_routes_unproven(state, stat))
        .collect()
}
