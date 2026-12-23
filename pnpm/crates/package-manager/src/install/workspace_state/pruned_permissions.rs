use pnpm_config::Config;
use pnpm_workspace_manifest_writer::{
    PrunedAllowBuilds,
    PrunedPermissions,
};
use std::collections::{
    BTreeMap,
    HashMap,
};

#[cfg(test)]
mod tests;

/// Record the decided entries a `permissions.unused: prune` pass removed.
/// The recorded map holds the effective decisions the run was configured
/// with: the file's `allowBuilds` block with the `permissions` decisions
/// laid over it, so an entry `permissions` keeps supplying after the
/// prune stays, and an environment or command-line `allowBuilds`, which
/// replaces the block wholesale, leaves the recorded map untouched. The
/// recorded map holds decisions only, so the placeholder entries the same
/// write may have pruned are no change here. Unlike the exclude lists,
/// `allowBuilds` is not a boot setting, so there is no boot override to
/// preserve.
pub(super) fn patch_allow_builds(
    setting: &mut Option<BTreeMap<String, serde_json::Value>>,
    change: Option<&PrunedAllowBuilds>,
    permissions: Option<&PrunedPermissions>,
    config: &Config,
) {
    // The writer reports the block even when a permissions-only prune
    // left it untouched, so a `None` change means nothing was pruned.
    let Some(change) = change else { return };
    if config.allow_builds_override {
        return;
    }
    let surviving_permissions: HashMap<String, bool> = config
        .allow_builds_from_permissions
        .iter()
        .filter(|(name, _)| !permissions.is_some_and(|pruned| pruned.build.contains_key(*name)))
        .map(|(name, allowed)| (name.clone(), *allowed))
        .collect();
    let recorded: BTreeMap<String, bool> = setting
        .iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), value.as_bool()?)))
        .collect();
    if recorded != effective_allow_builds(&change.before, &config.allow_builds_from_permissions) {
        return;
    }
    let after =
        effective_allow_builds(&change.after.clone().unwrap_or_default(), &surviving_permissions);
    *setting = (!after.is_empty()).then_some(
        after
            .into_iter()
            .map(|(name, allowed)| (name, serde_json::Value::Bool(allowed)))
            .collect(),
    );
}

/// Record the `skills` decisions a `permissions.unused: prune` pass
/// removed, the `allowSkills` counterpart of [`patch_allow_builds`]. The
/// update is refused when the recorded map is not the one the run was
/// configured with.
pub(super) fn patch_allow_skills(
    setting: &mut Option<BTreeMap<String, serde_json::Value>>,
    permissions: Option<&PrunedPermissions>,
    config: &Config,
) {
    let Some(permissions) = permissions else { return };
    if permissions.skills.is_empty() {
        return;
    }
    let before: BTreeMap<String, serde_json::Value> = config.allow_skills
        .iter()
        .filter_map(|(name, decision)| {
            serde_json::to_value(decision)
                .ok()
                .map(|value| (name.clone(), value))
        })
        .collect();
    if setting.as_ref() != Some(&before) {
        return;
    }
    let mut after = before;
    for name in permissions.skills.keys() {
        after.remove(name);
    }
    *setting = (!after.is_empty()).then_some(after);
}

/// The decisions a run records for a file holding `allow_builds`: the
/// `permissions` decisions laid over the `allowBuilds` block, the same
/// merge the config loader applies.
fn effective_allow_builds(
    allow_builds: &BTreeMap<String, bool>,
    permissions: &HashMap<String, bool>,
) -> BTreeMap<String, bool> {
    let mut effective = allow_builds.clone();
    effective.extend(
        permissions
            .iter()
            .map(|(name, allowed)| (name.clone(), *allowed)),
    );
    effective
}
