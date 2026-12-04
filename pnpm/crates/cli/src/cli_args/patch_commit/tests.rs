use super::{
    cleanup_after_diff,
    normalize_patches_dir_name,
    patch_target_from_state,
    path_from_forward_slash,
    remove_dir_if_exists,
};
use crate::cli_args::patch_state::EditDirState;
use pnpm_lockfile::{
    ComVer,
    Lockfile,
    LockfileVersion,
    PackageKey,
    PackageMetadata,
};
use pnpm_package_manager::PkgFilesForDiff;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::{
    collections::HashMap,
    path::PathBuf,
};
use tempfile::tempdir;

fn empty_lockfile() -> Lockfile {
    Lockfile {
        lockfile_version: LockfileVersion::<9>::try_from(ComVer { major: 9, minor: 0 }).unwrap(),
        settings: None,
        catalogs: None,
        overrides: None,
        package_extensions_checksum: None,
        pnpmfile_checksum: None,
        ignored_optional_dependencies: None,
        patched_dependencies: None,
        importers: HashMap::new(),
        packages: None,
        snapshots: None,
        time: None,
        extra: pnpm_lockfile::LockfileExtra::default(),
    }
}

fn lockfile_with_packages(keys: &[&str]) -> Lockfile {
    let packages = keys
        .iter()
        .map(|key| (key.parse::<PackageKey>().unwrap(), registry_metadata()))
        .collect();
    Lockfile { packages: Some(packages), ..empty_lockfile() }
}

fn lockfile_with_package_entries(entries: Vec<(PackageKey, PackageMetadata)>) -> Lockfile {
    Lockfile { packages: Some(entries.into_iter().collect()), ..empty_lockfile() }
}

fn registry_metadata() -> PackageMetadata {
    serde_json::from_value(json!({
        "resolution": {
            "integrity": "sha512-aGVsbG8=",
        },
    }))
    .unwrap()
}

fn git_tarball_metadata(version: &str, tarball: &str) -> PackageMetadata {
    serde_json::from_value(json!({
        "resolution": {
            "tarball": tarball,
            "gitHosted": true,
        },
        "version": version,
    }))
    .unwrap()
}

#[test]
fn patch_target_from_state_falls_back_to_manifest_name_and_version() {
    let lockfile = lockfile_with_packages(&["foo@1.0.0"]);
    let state = EditDirState {
        patched_pkg: "old-name@9.9.9".to_string(),
        apply_to_all: true,
        package_key: None,
    };

    let target =
        patch_target_from_state(&state, "foo", "1.0.0", &lockfile).expect("target from fallback");

    assert_eq!(target.alias, "foo");
    assert_eq!(target.version, "1.0.0");
    assert_eq!(target.bare_specifier, "1.0.0");
    assert!(target.apply_to_all);
}

#[test]
fn patch_target_from_state_reports_missing_manifest_version() {
    let lockfile = lockfile_with_packages(&["foo@1.0.0"]);
    let state = EditDirState {
        patched_pkg: "old-name@9.9.9".to_string(),
        apply_to_all: false,
        package_key: None,
    };

    let err = patch_target_from_state(&state, "foo", "2.0.0", &lockfile)
        .expect_err("missing fallback version");

    assert!(err.to_string().contains("foo@2.0.0"), "error names fallback target: {err}");
}

#[test]
fn patch_target_from_state_reports_installed_name_version_mismatch() {
    let lockfile = lockfile_with_packages(&["foo@1.0.0"]);
    let state =
        EditDirState { patched_pkg: "foo".to_string(), apply_to_all: false, package_key: None };

    let err = patch_target_from_state(&state, "foo", "2.0.0", &lockfile)
        .expect_err("missing selected version");

    assert!(err.to_string().contains("did you forget to install foo@2.0.0"), "{err}");
}

#[test]
fn patch_target_from_state_uses_persisted_package_key_for_same_version_candidates() {
    let git_tarball_url = "https://codeload.github.com/foo/foo/tar.gz/0123456789abcdef";
    let git_package_key = format!("foo@{git_tarball_url}").parse::<PackageKey>().unwrap();
    let lockfile = lockfile_with_package_entries(vec![
        ("foo@1.0.0".parse::<PackageKey>().unwrap(), registry_metadata()),
        (git_package_key.clone(), git_tarball_metadata("1.0.0", git_tarball_url)),
    ]);
    let state = EditDirState {
        patched_pkg: "foo".to_string(),
        apply_to_all: false,
        package_key: Some(git_package_key.clone()),
    };

    let target =
        patch_target_from_state(&state, "foo", "1.0.0", &lockfile).expect("target from state");

    assert_eq!(target.package_key, git_package_key);
    assert_eq!(target.git_tarball_url, Some(git_tarball_url.to_string()));
}

#[test]
fn normalize_patches_dir_name_removes_dot_and_parent_components() {
    assert_eq!(normalize_patches_dir_name("./patches").as_deref(), Some("patches"));
    assert_eq!(
        normalize_patches_dir_name("patches/nested/../final").as_deref(),
        Some("patches/final"),
    );
    assert_eq!(normalize_patches_dir_name(".").as_deref(), Some("."));
}

#[test]
fn normalize_patches_dir_name_rejects_a_dir_outside_the_project() {
    assert_eq!(normalize_patches_dir_name("../outside"), None);
    assert_eq!(normalize_patches_dir_name("patches/../../outside"), None);
}

#[cfg(windows)]
#[test]
fn normalize_patches_dir_name_rejects_a_dir_outside_the_project_with_backslashes() {
    assert_eq!(normalize_patches_dir_name(r"..\outside"), None);
    assert_eq!(normalize_patches_dir_name(r"patches\..\..\outside"), None);
}

#[cfg(unix)]
#[test]
fn normalize_patches_dir_name_ignores_root_component() {
    assert_eq!(normalize_patches_dir_name("/tmp/patches").as_deref(), Some("tmp/patches"));
}

#[test]
fn remove_dir_if_exists_removes_existing_dir() {
    let tmp = tempdir().expect("temp dir");
    let dir = tmp.path().join("patch-commit-temp");
    std::fs::create_dir(&dir).expect("create temp dir");

    remove_dir_if_exists(&dir).expect("remove temp dir");

    assert!(!dir.exists(), "temp dir should be removed");
}

#[test]
fn remove_dir_if_exists_reports_non_directory_cleanup_error() {
    let tmp = tempdir().expect("temp dir");
    let path = tmp.path().join("patch-commit-temp");
    std::fs::write(&path, "").expect("create file");

    let err = remove_dir_if_exists(&path).expect_err("file cleanup should fail");

    assert!(path.is_file(), "cleanup errors are ignored but not fatal");
    assert_eq!(err.kind(), std::io::ErrorKind::NotADirectory);
}

#[test]
fn cleanup_after_diff_removes_temporary_filtered_dir() {
    let tmp = tempdir().expect("temp dir");
    let clean_dir = tmp.path().join("clean");
    let filtered_dir = tmp.path().join("filtered");
    std::fs::create_dir(&clean_dir).expect("create clean dir");
    std::fs::create_dir(&filtered_dir).expect("create filtered dir");

    cleanup_after_diff(&clean_dir, &PkgFilesForDiff::Temporary(filtered_dir.clone()))
        .expect("cleanup temp dirs");

    assert!(!clean_dir.exists(), "clean dir should be removed");
    assert!(!filtered_dir.exists(), "filtered dir should be removed");
}

#[test]
fn cleanup_after_diff_keeps_original_patch_dir() {
    let tmp = tempdir().expect("temp dir");
    let clean_dir = tmp.path().join("clean");
    let patch_dir = tmp.path().join("patch");
    std::fs::create_dir(&clean_dir).expect("create clean dir");
    std::fs::create_dir(&patch_dir).expect("create patch dir");

    cleanup_after_diff(&clean_dir, &PkgFilesForDiff::Original(patch_dir.clone()))
        .expect("cleanup clean dir");

    assert!(!clean_dir.exists(), "clean dir should be removed");
    assert!(patch_dir.exists(), "original patch dir should remain");
}

#[test]
fn path_from_forward_slash_builds_platform_path() {
    assert_eq!(
        path_from_forward_slash("patches/@scope__pkg.patch"),
        PathBuf::from("patches").join("@scope__pkg.patch"),
    );
}

#[test]
fn update_single_lockfile_snapshots_v9_without_settings_passes_frozen_check() {
    let tmp = tempdir().expect("temp dir");
    let lockfile_path = tmp.path().join("pnpm-lock.yaml");
    std::fs::write(
        &lockfile_path,
        "\
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      foo:
        specifier: 1.0.0
        version: 1.0.0
packages:
  foo@1.0.0:
    resolution: {integrity: sha512-foo}
  bar@1.0.0:
    resolution: {integrity: sha512-bar}
snapshots:
  foo@1.0.0:
    dependencies:
      bar: 1.0.0
  bar@1.0.0: {}
",
    )
    .expect("write v9 lockfile");

    let mut config = pnpm_config::Config::new();
    config.lockfile_format = pnpm_lockfile::LockfileFormat::V13;
    let patched_manifest = pnpm_package_manifest::PackageManifest::from_value(
        tmp.path().join("package.json"),
        json!({ "name": "foo", "version": "1.0.0" }),
    );
    let declared = super::lockfile_update::DeclaredDeps::from_manifest(&patched_manifest);

    super::lockfile_update::update_single_lockfile_snapshots(
        tmp.path(),
        &lockfile_path,
        &config,
        "foo",
        "1.0.0",
        false,
        &declared,
    )
    .expect("update lockfile snapshots");

    let saved = Lockfile::load_wanted_from_dir(tmp.path())
        .expect("load saved lockfile")
        .expect("saved lockfile exists");
    assert_eq!(saved.lockfile_version, pnpm_lockfile::LockfileFormat::V13.version());
    assert!(
        !saved.snapshots
            .as_ref()
            .expect("snapshots")
            .contains_key(&"bar@1.0.0".parse().unwrap()),
        "removed dependency snapshot should be pruned",
    );

    let catalogs = pnpm_catalogs_types::Catalogs::new();
    let resolution_settings = pnpm_package_manager::resolution_settings_from_config(&config);
    pnpm_lockfile::check_lockfile_settings(
        &saved,
        pnpm_lockfile::LockfileSettingsCheck {
            catalogs: &catalogs,
            overrides: None,
            package_extensions_checksum: None,
            ignored_optional_dependencies: None,
            patched_dependencies: None,
            integrity_target: config.lockfile_integrity_target,
            resolution: pnpm_lockfile::ResolutionSettingsCheck {
                auto_install_peers: config.auto_install_peers,
                dedupe_peers: config.dedupe_peers,
                exclude_links_from_lockfile: config.exclude_links_from_lockfile,
                add_missing_peer_types: config.add_missing_peer_types,
                inject_workspace_packages: config.inject_workspace_packages,
                peers_suffix_max_length: config.peers_suffix_max_length,
                pnpmfile_checksum: pnpm_lockfile::PnpmfileChecksumCheck::Skip,
                resolution_settings: Some(&resolution_settings),
            },
        },
    )
    .expect("saved v13 lockfile must pass frozen settings check");
}
