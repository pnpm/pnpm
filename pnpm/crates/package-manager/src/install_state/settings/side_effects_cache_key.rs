use super::{
    Config,
    SettingsComparison,
    WorkspaceState,
    WorkspaceStateSettings,
};

/// `sideEffectsCache.key`, recorded only when set. The linked builds were
/// made for the target it names, which neither the lockfile nor
/// `.modules.yaml` records.
pub(super) fn side_effects_cache_key_settings(
    config: &Config,
    rest: WorkspaceStateSettings,
) -> WorkspaceStateSettings {
    WorkspaceStateSettings {
        side_effects_cache_exclude_node_version: config
            .side_effects_cache_exclude_node_version()
            .then_some(true),
        side_effects_cache_env_hash: pnpm_deps_restorer::SideEffectsCacheKey::from_config(config)
            .env_hash,
        ..rest
    }
}

/// Whether the `sideEffectsCache.key` the last install recorded is today's.
/// A missing state matches only while neither field is set.
pub(crate) fn recorded_side_effects_cache_key_matches(
    recorded: Option<&WorkspaceState>,
    config: &Config,
) -> bool {
    let live = side_effects_cache_key_settings(config, WorkspaceStateSettings::default());
    let recorded = recorded.map(|state| &state.settings);
    recorded.and_then(|settings| settings.side_effects_cache_exclude_node_version)
        == live.side_effects_cache_exclude_node_version
        && recorded.and_then(|settings| settings.side_effects_cache_env_hash.as_ref())
            == live.side_effects_cache_env_hash.as_ref()
}

impl SettingsComparison<'_> {
    pub(super) fn side_effects_cache_key_drift(&self) -> Option<&'static str> {
        let (recorded, live) = (self.recorded, self.live);
        [
            (
                "sideEffectsCache.key.excludeNodeVersion",
                recorded.side_effects_cache_exclude_node_version
                    != live.side_effects_cache_exclude_node_version,
            ),
            (
                "sideEffectsCache.key.env",
                recorded.side_effects_cache_env_hash != live.side_effects_cache_env_hash,
            ),
        ]
        .into_iter()
        .find(|(key, differs)| *differs && !self.ignored.contains(key))
        .map(|(key, _)| key)
    }
}
