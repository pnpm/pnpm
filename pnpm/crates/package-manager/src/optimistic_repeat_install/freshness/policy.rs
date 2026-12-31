//! [`GatePolicy`] and the choices it holds.

use crate::install_state::settings::ComparedRegistryRoutes;

/// What a gate does differently in [`super::decide`].
pub(in crate::optimistic_repeat_install) struct GatePolicy<'a> {
    /// The gate a failed state write is logged under.
    pub(in crate::optimistic_repeat_install) gate: Gate,
    /// Workspace-state setting keys the gate ignores when comparing settings.
    pub(in crate::optimistic_repeat_install) ignored_settings: &'a [&'static str],
    pub(in crate::optimistic_repeat_install) registry_routes: ComparedRegistryRoutes,
    /// Whether local file dependencies (`file:` specs, overrides, package
    /// extensions) force a reinstall.
    pub(in crate::optimistic_repeat_install) check_local_file_deps: bool,
    /// Whether dangling direct dependency symlinks force a reinstall.
    pub(in crate::optimistic_repeat_install) check_dangling_direct_links: bool,
    pub(in crate::optimistic_repeat_install) missing_wanted_lockfile: MissingWantedLockfile,
    pub(in crate::optimistic_repeat_install) newer_patch: NewerPatch,
    pub(in crate::optimistic_repeat_install) recorded_groups: RecordedGroups,
}

impl GatePolicy<'_> {
    pub(super) fn carried_settings<'a>(
        &self,
        config: &pnpm_config::Config,
        state: &'a pnpm_workspace_state::WorkspaceState,
    ) -> crate::install::CarriedSettings<'a> {
        crate::install::CarriedSettings {
            trust_lockfile: config.trust_lockfile,
            established_auto_dedupe: state.settings.auto_dedupe,
            // A gate that ignores `registryPrefixes` passes on a recorded
            // verification of other prefixes, which proves nothing about these.
            registry_keys_verified: crate::install_state::records_registry_keys_of(
                &state.settings,
                config,
            ),
            // Nothing resolved, so the lockfile's plain keys still come from
            // where the state says.
            registry_routes: state.settings.registry_routes.clone(),
            selected_registry_routes_resolved: state.settings.selected_registry_routes_resolved,
            kept_settings: matches!(self.recorded_groups, RecordedGroups::Kept).then_some(
                &state.settings,
            ),
            side_effects_cache_key: None,
        }
    }
}

pub(in crate::optimistic_repeat_install) enum Gate {
    Install,
    Run,
}

/// What a gate does when `pnpm-lock.yaml` is missing.
pub(in crate::optimistic_repeat_install) enum MissingWantedLockfile {
    /// Write `pnpm-lock.yaml` from the current lockfile, as a full install
    /// would.
    Restore,
    /// Refuse the check without writing the lockfile.
    RequireWantedLockfile,
}

/// What a gate does with a patch file whose content changed since the last
/// validation. An edit in place keeps the `patchedDependencies` entry, so the
/// settings comparison cannot see it, but it changes the patched output.
pub(in crate::optimistic_repeat_install) enum NewerPatch {
    /// Report the tree stale.
    Refuse,
    /// Report it current when every patch still hashes to what the lockfile
    /// records.
    CompareHash,
}

/// The dependency groups a refreshed state records.
pub(in crate::optimistic_repeat_install) enum RecordedGroups {
    /// The groups this run uses, which the gate compared with the recorded
    /// ones.
    Current,
    /// The recorded groups, for a gate that ignores group drift and must not
    /// overwrite what the last install recorded.
    Kept,
}
