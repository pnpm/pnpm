use super::SettingsComparison;
use pnpm_config::Config;
use pnpm_workspace_state::{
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

/// The env hash recorded for a tree whose builds were made under different
/// keys. No env hash equals it, so the next install that runs builds sees a
/// change and replaces them all.
const MIXED_ENV_HASH: &str = "mixed";

/// The `sideEffectsCache.key` to record after an install that did not
/// rebuild every project under today's key: a filtered install, or one that
/// runs no builds. `None` when today's key holds for the whole tree.
///
/// An install that runs no builds left every build as `previous` recorded
/// it. A filtered one rebuilt some of them, so the tree holds builds of two
/// keys.
pub(crate) fn partly_applied_side_effects_cache_key(
    config: &Config,
    previous: Option<&WorkspaceStateSettings>,
    builds_run: bool,
) -> Option<WorkspaceStateSettings> {
    let live = side_effects_cache_key_settings(config, WorkspaceStateSettings::default());
    let previous = previous.map(|previous| {
        side_effects_cache_key_settings_of(previous, WorkspaceStateSettings::default())
    });
    if previous.as_ref() == Some(&live)
        || (previous.is_none() && live == WorkspaceStateSettings::default())
    {
        return None;
    }
    if !builds_run {
        return Some(previous.unwrap_or_default());
    }
    Some(WorkspaceStateSettings {
        side_effects_cache_env_hash: Some(MIXED_ENV_HASH.to_string()),
        ..live
    })
}

/// The `sideEffectsCache.key` fields of `recorded`, over `rest`.
pub(crate) fn side_effects_cache_key_settings_of(
    recorded: &WorkspaceStateSettings,
    rest: WorkspaceStateSettings,
) -> WorkspaceStateSettings {
    WorkspaceStateSettings {
        side_effects_cache_exclude_node_version: recorded.side_effects_cache_exclude_node_version,
        side_effects_cache_env_hash: recorded.side_effects_cache_env_hash.clone(),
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
