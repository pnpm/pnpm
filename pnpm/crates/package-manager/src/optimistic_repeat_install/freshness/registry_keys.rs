//! Whether the recorded format and registry keys still cover the lockfile.

use super::{
    Gate,
    GatePolicy,
    InputDrift,
    Stale,
};
use crate::install_state::OptimisticRepeatInstallCheck;
use pnpm_workspace_state::WorkspaceState;

/// A script can use the installed tree when the next install has to convert
/// the lockfile or update its registry keys. Keep that work pending on refresh.
pub(super) fn state_unverified_by_changed_lockfile(
    check: &OptimisticRepeatInstallCheck<'_>,
    state: &WorkspaceState,
    drift: &InputDrift<'_>,
    policy: &GatePolicy<'_>,
) -> Result<Option<WorkspaceState>, Stale> {
    if !drift.lockfile_changed {
        return Ok(None);
    }
    let lockfile = check.lockfile
        .get()
        .map_err(|_| Stale::Content("the wanted lockfile cannot be read or parsed"))?;
    let Some(lockfile) = lockfile else { return Ok(None) };
    let keys_stale = state.settings.registry_prefixes.is_some()
        && !crate::install::registry_keys_current(check.config, Some(lockfile));
    let needs_conversion = !lockfile.is_next_format();
    match policy.gate {
        Gate::Install if keys_stale => {
            return Err(Stale::Content("the changed lockfile records outdated registry keys"));
        }
        Gate::Install if needs_conversion => return Err(Stale::SettingChanged("lockfile.format")),
        Gate::Run if keys_stale || needs_conversion => {}
        Gate::Install | Gate::Run => return Ok(None),
    }
    let mut unverified = state.clone();
    if keys_stale {
        unverified.settings.registry_prefixes = None;
        unverified.settings.default_registry = None;
    }
    if needs_conversion {
        unverified.settings.lockfile_format = None;
    }
    Ok(Some(unverified))
}
