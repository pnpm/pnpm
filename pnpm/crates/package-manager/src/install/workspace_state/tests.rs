use super::{
    Config,
    patch_allow_builds,
};
use pnpm_workspace_manifest_writer::PrunedAllowBuilds;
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
        &Config::new(),
    );
    assert_eq!(setting, Some(decisions(&[("foo", true)])));
}

#[test]
fn a_fully_pruned_block_clears_the_recorded_decisions() {
    let mut setting = Some(decisions(&[("foo", true)]));
    patch_allow_builds(&mut setting, Some(&prune(&[("foo", true)], None)), &Config::new());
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
        &Config::new(),
    );
    assert_eq!(setting, Some(decisions(&[("foo", false), ("obsolete", false)])));
}
