use super::{
    patch_allow_builds,
    patch_allow_skills,
};
use pnpm_config::Config;
use pnpm_workspace_manifest_writer::{
    PrunedAllowBuilds,
    PrunedPermissions,
};
use std::collections::{
    BTreeMap,
    HashMap,
};

fn decisions(entries: &[(&str, bool)]) -> BTreeMap<String, serde_json::Value> {
    entries
        .iter()
        .map(|(name, allowed)| ((*name).to_string(), serde_json::Value::Bool(*allowed)))
        .collect()
}

fn prune(before: &[(&str, bool)], after: Option<&[(&str, bool)]>) -> PrunedAllowBuilds {
    let decided = |entries: &[(&str, bool)]| {
        entries
            .iter()
            .map(|(name, allowed)| ((*name).to_string(), *allowed))
            .collect()
    };
    PrunedAllowBuilds { before: decided(before), after: after.map(decided) }
}

#[test]
fn pruned_entries_are_dropped_from_the_recorded_decisions() {
    let mut setting = Some(decisions(&[("foo", true), ("obsolete", false)]));
    patch_allow_builds(
        &mut setting,
        Some(&prune(&[("foo", true), ("obsolete", false)], Some(&[("foo", true)]))),
        None,
        &Config::new(),
    );
    assert_eq!(setting, Some(decisions(&[("foo", true)])));
}

#[test]
fn a_fully_pruned_block_clears_the_recorded_decisions() {
    let mut setting = Some(decisions(&[("foo", true)]));
    patch_allow_builds(&mut setting, Some(&prune(&[("foo", true)], None)), None, &Config::new());
    assert_eq!(setting, None);
}

#[test]
fn a_permissions_decision_survives_the_prune_of_its_allow_builds_entry() {
    let mut config = Config::new();
    config.allow_builds_from_permissions = HashMap::from([("obsolete".to_string(), false)]);
    let mut setting = Some(decisions(&[("foo", true), ("obsolete", false)]));
    patch_allow_builds(
        &mut setting,
        Some(&prune(&[("foo", true), ("obsolete", false)], Some(&[("foo", true)]))),
        None,
        &config,
    );
    assert_eq!(setting, Some(decisions(&[("foo", true), ("obsolete", false)])));
}

#[test]
fn permissions_decisions_absent_from_the_file_do_not_block_the_patch() {
    let mut config = Config::new();
    config.allow_builds_from_permissions = HashMap::from([("external".to_string(), true)]);
    let mut setting = Some(decisions(&[("foo", true), ("obsolete", false), ("external", true)]));
    patch_allow_builds(
        &mut setting,
        Some(&prune(&[("foo", true), ("obsolete", false)], Some(&[("foo", true)]))),
        None,
        &config,
    );
    assert_eq!(setting, Some(decisions(&[("foo", true), ("external", true)])));
}

#[test]
fn an_environment_allow_builds_override_keeps_the_recorded_decisions() {
    let mut config = Config::new();
    config.allow_builds_override = true;
    let mut setting = Some(decisions(&[("foo", true), ("obsolete", false)]));
    patch_allow_builds(
        &mut setting,
        Some(&prune(&[("foo", true), ("obsolete", false)], Some(&[("foo", true)]))),
        None,
        &config,
    );
    assert_eq!(setting, Some(decisions(&[("foo", true), ("obsolete", false)])));
}

#[test]
fn the_patch_is_refused_when_the_files_decisions_changed_since_the_record() {
    let mut setting = Some(decisions(&[("foo", false), ("obsolete", false)]));
    patch_allow_builds(
        &mut setting,
        Some(&prune(&[("foo", true), ("obsolete", false)], Some(&[("foo", true)]))),
        None,
        &Config::new(),
    );
    assert_eq!(setting, Some(decisions(&[("foo", false), ("obsolete", false)])));
}

#[test]
fn pruned_permissions_decisions_are_dropped_from_the_recorded_decisions() {
    let mut config = Config::new();
    config.allow_builds_from_permissions = HashMap::from([("obsolete".to_string(), false)]);
    let pruned = PrunedPermissions {
        build: BTreeMap::from([("obsolete".to_string(), false)]),
        skills: BTreeMap::new(),
    };
    let mut setting = Some(decisions(&[("foo", true), ("obsolete", false)]));
    patch_allow_builds(
        &mut setting,
        Some(&prune(&[("foo", true)], Some(&[("foo", true)]))),
        Some(&pruned),
        &config,
    );
    assert_eq!(setting, Some(decisions(&[("foo", true)])));
}

#[test]
fn a_pruned_permission_shadowing_a_block_entry_leaves_the_block_decision() {
    let mut config = Config::new();
    config.allow_builds_from_permissions = HashMap::from([("foo".to_string(), true)]);
    let pruned = PrunedPermissions {
        build: BTreeMap::from([("foo".to_string(), true)]),
        skills: BTreeMap::new(),
    };
    let mut setting = Some(decisions(&[("foo", true)]));
    patch_allow_builds(
        &mut setting,
        Some(&prune(&[("foo", false)], Some(&[("foo", false)]))),
        Some(&pruned),
        &config,
    );
    assert_eq!(setting, Some(decisions(&[("foo", false)])));
}

#[test]
fn pruned_skills_decisions_are_dropped_from_the_recorded_decisions() {
    let mut config = Config::new();
    config.allow_skills = HashMap::from([
        ("foo".to_string(), pnpm_config::SkillsPermission::All(true)),
        ("obsolete".to_string(), pnpm_config::SkillsPermission::All(false)),
    ]);
    let pruned = PrunedPermissions {
        build: BTreeMap::new(),
        skills: BTreeMap::from([(
            "obsolete".to_string(),
            pnpm_config::SkillsPermission::All(false),
        )]),
    };
    let mut setting = Some(
        config.allow_skills
            .iter()
            .map(|(name, decision)| {
                (name.clone(), serde_json::to_value(decision).expect("serialize"))
            })
            .collect(),
    );
    patch_allow_skills(&mut setting, Some(&pruned), &config);
    assert_eq!(setting, Some(BTreeMap::from([("foo".to_string(), serde_json::Value::Bool(true))])));
}

#[test]
fn the_skills_patch_is_refused_when_the_recorded_decisions_changed() {
    let mut config = Config::new();
    config.allow_skills =
        HashMap::from([("obsolete".to_string(), pnpm_config::SkillsPermission::All(true))]);
    let pruned = PrunedPermissions {
        build: BTreeMap::new(),
        skills: BTreeMap::from([(
            "obsolete".to_string(),
            pnpm_config::SkillsPermission::All(true),
        )]),
    };
    let mut setting =
        Some(BTreeMap::from([("obsolete".to_string(), serde_json::Value::Bool(false))]));
    patch_allow_skills(&mut setting, Some(&pruned), &config);
    assert_eq!(
        setting,
        Some(BTreeMap::from([("obsolete".to_string(), serde_json::Value::Bool(false))])),
    );
}
