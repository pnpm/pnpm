//! Drift of the `ghReleaseTools` hashes the lockfile records.

use super::{
    lockfile,
    manifest,
    try_fast_update_settings,
};
use crate::fast_update_settings::{
    changed_release_tools,
    lockfile_settings_from_config,
    release_tools_drift,
};
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    StalenessReason,
};
use pretty_assertions::assert_eq;
use serde_json::json;
use std::{
    collections::BTreeSet,
    path::PathBuf,
};

const TOOL_LOCKFILE: &str = r"
lockfileVersion: '9.0'
settings:
  autoInstallPeers: true
  excludeLinksFromLockfile: false
importers:
  .:
    devDependencies:
      kit:
        specifier: gh-release:acme/kit@^2
        version: gh-release:acme/kit@2.0.0
packages:
  kit@gh-release:acme/kit@2.0.0:
    resolution:
      type: variations
      variants: []
    version: 2.0.0
    hasBin: true
snapshots:
  kit@gh-release:acme/kit@2.0.0: {}
";

fn config(tools: serde_json::Value) -> Config {
    let mut config = Config::new();
    config.gh_release_tools = serde_json::from_value(tools).expect("ghReleaseTools");
    config
}

/// The lockfile an install under `config` would have written for the tool.
fn locked_under(config: &Config) -> Lockfile {
    let mut locked = lockfile(TOOL_LOCKFILE);
    locked.settings = Some(lockfile_settings_from_config(config));
    locked
}

fn repositories(names: &[&str]) -> BTreeSet<String> {
    names
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

#[test]
fn a_locked_tool_is_unchanged_while_its_entry_is() {
    let config = config(json!({"acme/kit": {"asset": "kit-{{.OS}}"}}));
    let locked = locked_under(&config);
    assert_eq!(changed_release_tools(&locked, &config), BTreeSet::new());
    assert_eq!(release_tools_drift(&locked, &config), None);
}

#[test]
fn an_entry_that_is_edited_added_or_removed_changes_the_locked_tool() {
    let edited = config(json!({"acme/kit": {"asset": "kit-{{.OS}}-static"}}));
    let original = config(json!({"acme/kit": {"asset": "kit-{{.OS}}"}}));
    let none = config(json!(null));
    for (recorded, current) in [(&original, &edited), (&none, &original), (&original, &none)] {
        let locked = locked_under(recorded);
        assert_eq!(changed_release_tools(&locked, current), repositories(&["acme/kit"]));
        let drift = release_tools_drift(&locked, current);
        assert_eq!(
            drift,
            Some(StalenessReason::GhReleaseToolsChanged {
                repositories: vec!["acme/kit".to_string()],
            }),
        );
        assert_eq!(drift.unwrap().setting_name(), Some("ghReleaseTools"));
    }
}

#[test]
fn an_entry_of_a_repository_without_a_locked_tool_changes_nothing() {
    let recorded = config(json!({"acme/kit": {"asset": "kit-{{.OS}}"}}));
    let current = config(json!({
        "acme/kit": {"asset": "kit-{{.OS}}"},
        "acme/other": {"asset": "other-{{.OS}}"},
    }));
    let locked = locked_under(&recorded);
    assert_eq!(release_tools_drift(&locked, &current), None);
}

#[test]
fn a_lockfile_without_release_tools_records_the_entries_without_a_resolution() {
    let manifest = manifest(json!({ "dependencies": { "foo": "^1.0.0" } }));
    let manifests = [(PathBuf::from("/project"), &manifest)];
    let config = config(json!({"acme/kit": {"asset": "kit-{{.OS}}"}}));
    let settings = lockfile_settings_from_config(&config);

    let updated =
        try_fast_update_settings(&lockfile(super::PEERLESS_LOCKFILE), &settings, &manifests)
            .expect("no locked tool reads the entry");
    assert_eq!(updated.settings.as_ref(), Some(&settings));

    let with_tool = try_fast_update_settings(&lockfile(TOOL_LOCKFILE), &settings, &manifests);
    assert_eq!(with_tool, None);
}
