use super::super::WorkspaceSettings;
use crate::{
    Config,
    ResolutionMode,
};
use pnpm_store_dir::StoreIndexFormat;
use pretty_assertions::assert_eq;
use std::path::Path;

/// `resolutionMode` accepts the three upstream string values; an
/// absent key leaves the [`ResolutionMode::Highest`] default in place.
#[test]
fn resolution_mode_yaml_values_round_trip() {
    for (yaml, expected) in [
        ("resolutionMode: highest\n", ResolutionMode::Highest),
        ("resolutionMode: time-based\n", ResolutionMode::TimeBased),
        ("resolutionMode: lowest-direct\n", ResolutionMode::LowestDirect),
    ] {
        let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
        assert_eq!(settings.resolution_mode, Some(expected));
        let mut config = Config::new();
        settings.apply_to(&mut config, Path::new("/irrelevant"));
        assert_eq!(config.resolution_mode, expected);
    }

    let settings: WorkspaceSettings =
        serde_saphyr::from_str::<Option<WorkspaceSettings>>("").unwrap().unwrap_or_default();
    assert!(settings.resolution_mode.is_none());
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(
        config.resolution_mode,
        ResolutionMode::Highest,
        "default stays highest when the key is absent",
    );
}

/// `frozenStore` parses from `pnpm-workspace.yaml` as a camelCase
/// boolean and `apply_to` pushes it onto the `Config`. Defaults to
/// `false` when the key is absent, matching pnpm's `frozen-store`
/// default. Drives the read-only-store open path (`immutable=1`) and
/// the disabled `index.db` writer.
#[test]
fn parses_frozen_store_from_yaml_and_applies() {
    let absent: WorkspaceSettings = serde_saphyr::from_str("hoist: true").unwrap();
    assert_eq!(absent.frozen_store, None);
    let mut config = Config::new();
    assert!(!config.frozen_store, "frozen_store must default to false");
    absent.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(!config.frozen_store, "absent frozenStore must leave the default in place");

    let enabled: WorkspaceSettings = serde_saphyr::from_str("frozenStore: true").unwrap();
    assert_eq!(enabled.frozen_store, Some(true));
    let mut config = Config::new();
    enabled.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(config.frozen_store, "frozenStore: true must apply onto the config");
}

/// `frozenLockfile` parses from `pnpm-workspace.yaml` as a camelCase
/// boolean and `apply_to` pushes it onto the `Config` as an explicit
/// `Some`, which the CLI layers `--frozen-lockfile` /
/// `--no-frozen-lockfile` over. It is excluded from the global
/// `config.yaml`, matching pnpm's `excludedPnpmKeys`.
#[test]
fn parses_frozen_lockfile_from_yaml_and_applies() {
    let absent: WorkspaceSettings = serde_saphyr::from_str("hoist: true").unwrap();
    assert_eq!(absent.frozen_lockfile, None);
    let mut config = Config::new();
    assert_eq!(config.frozen_lockfile, None, "frozen_lockfile must default to unset");
    absent.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.frozen_lockfile, None, "absent frozenLockfile must leave the default");

    let enabled: WorkspaceSettings = serde_saphyr::from_str("frozenLockfile: true").unwrap();
    assert_eq!(enabled.frozen_lockfile, Some(true));
    let mut config = Config::new();
    enabled.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.frozen_lockfile, Some(true));

    let mut global: WorkspaceSettings = serde_saphyr::from_str("frozenLockfile: true").unwrap();
    global.clear_workspace_only_fields();
    assert_eq!(global.frozen_lockfile, None);
}

#[test]
fn parses_store_index_format_from_yaml_and_applies() {
    let absent: WorkspaceSettings = serde_saphyr::from_str("hoist: true").unwrap();
    let mut config = Config::new();
    absent.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.store_index_format, StoreIndexFormat::Sqlite);

    let files: WorkspaceSettings = serde_saphyr::from_str("storeIndexFormat: files").unwrap();
    assert_eq!(files.store_index_format, Some(StoreIndexFormat::Files));
    let mut config = Config::new();
    files.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.store_index_format, StoreIndexFormat::Files);
}

#[test]
fn parses_lockfile_section_and_applies_its_fields() {
    let yaml = r"
lockfile:
  dir: /tmp/lock
  includeTarballUrl: true
  excludeLinks: true
  shared: false
  format: v13
  gitBranch:
    enabled: true
    merge: true
    mergeBranchPattern:
      - main
      - release/*
";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/workspace"));
    assert!(config.lockfile);
    assert_eq!(config.configured_lockfile_dir.as_deref(), Some(Path::new("/tmp/lock")));
    assert!(config.lockfile_include_tarball_url);
    assert!(config.exclude_links_from_lockfile);
    assert!(!config.shared_workspace_lockfile);
    assert_eq!(config.lockfile_format, pnpm_lockfile::LockfileFormat::V13);
    assert!(config.use_git_branch_lockfile);
    assert!(config.merge_git_branch_lockfiles);
    assert_eq!(
        config.merge_git_branch_lockfiles_branch_pattern,
        vec!["main".to_string(), "release/*".to_string()],
    );
}

#[test]
fn lockfile_section_fields_win_over_their_flat_counterparts() {
    let yaml = r"
lockfile:
  includeTarballUrl: true
  excludeLinks: true
  shared: false
  gitBranch:
    enabled: true
    merge: true
lockfileIncludeTarballUrl: false
excludeLinksFromLockfile: false
sharedWorkspaceLockfile: true
gitBranchLockfile: false
mergeGitBranchLockfiles: false
";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/workspace"));
    assert!(config.lockfile_include_tarball_url);
    assert!(config.exclude_links_from_lockfile);
    assert!(!config.shared_workspace_lockfile);
    assert!(config.use_git_branch_lockfile);
    assert!(config.merge_git_branch_lockfiles);
}

#[test]
fn scalar_git_branch_sets_only_the_branch_lockfile() {
    let settings: WorkspaceSettings =
        serde_saphyr::from_str("lockfile:\n  gitBranch: true\nmergeGitBranchLockfiles: true\n")
            .unwrap();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/workspace"));
    assert!(config.use_git_branch_lockfile);
    assert!(config.merge_git_branch_lockfiles);
}

#[test]
fn lockfile_section_rejects_unknown_fields() {
    for yaml in [
        "lockfile: {unknown: true}",
        "lockfile: {gitBranch: {when: main}}",
        "lockfile: {dir: 1}",
        "lockfile: {includeTarballUrl: 1}",
        "lockfile: {gitBranch: {mergeBranchPattern: main}}",
    ] {
        assert!(serde_saphyr::from_str::<WorkspaceSettings>(yaml).is_err(), "{yaml}");
    }
}

#[test]
fn global_config_keeps_only_the_allowed_lockfile_section_field() {
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(
        "lockfile:\n  dir: /tmp/lock\n  shared: false\n  excludeLinks: true\n",
    )
    .unwrap();
    settings.clear_workspace_only_fields();
    assert_eq!(settings.lockfile, None);
    assert_eq!(settings.lockfile_dir, None);
    assert_eq!(settings.shared_workspace_lockfile, None);
    assert_eq!(settings.exclude_links_from_lockfile, Some(true));
}
