use super::{
    super::PublishArgs,
    set_projects_version,
};
use crate::cli_args::{
    publish::tests::{
        publish_args,
        publish_args_with,
        publish_flags,
    },
    recursive::{
        AutoExcludeRoot,
        discover_workspace_projects,
        select_recursive_projects,
    },
};
use pnpm_config::Config;
use serde_json::{
    Value,
    json,
};
use std::collections::HashSet;

fn args_with_new_version(new_version: &str) -> PublishArgs {
    publish_args_with(crate::cli_args::publish::PublishFlags {
        manifest: crate::cli_args::publish::PublishManifestArgs {
            new_version: Some(new_version.to_owned()),
            ..publish_flags().manifest
        },
        ..publish_flags()
    })
}

fn error_code(error: &miette::Report) -> Option<String> {
    error.code().map(|code| code.to_string())
}

#[test]
fn validate_new_version_rejects_an_invalid_semver() {
    let error = args_with_new_version("not-a-version")
        .validate_new_version()
        .expect_err("an invalid semver must be rejected");
    assert_eq!(error_code(&error).as_deref(), Some("ERR_PNPM_INVALID_VERSION_BUMP"));
}

#[test]
fn validate_new_version_rejects_a_tarball_argument() {
    let mut args = args_with_new_version("1.2.3");
    args.package = Some("pkg-1.0.0.tgz".to_owned());
    let error =
        args.validate_new_version().expect_err("--new-version with a tarball must be rejected");
    assert_eq!(error_code(&error).as_deref(), Some("ERR_PNPM_NEW_VERSION_WITH_TARBALL"));
}

#[test]
fn validate_new_version_accepts_a_directory_argument() {
    let mut args = args_with_new_version("1.2.3");
    args.package = Some("subpkg".to_owned());
    args.validate_new_version().expect("a directory argument is fine");
}

#[test]
fn new_version_strips_a_leading_v() {
    let new_version =
        args_with_new_version("v1.2.3").new_version().expect("v-prefixed semver parses");
    assert_eq!(new_version.as_deref(), Some("1.2.3"));
}

/// Build metadata may keep leading zeros, which `Version` drops when it
/// prints them.
#[test]
fn new_version_keeps_build_metadata_as_given() {
    let new_version = args_with_new_version("1.2.3+01")
        .new_version()
        .expect("build metadata with a leading zero is valid");
    assert_eq!(new_version.as_deref(), Some("1.2.3+01"));
}

/// `Version::parse` would publish `1.2.3foo` as `1.2.3-foo` and `01.2.3` as
/// `1.2.3`.
#[test]
fn validate_new_version_rejects_a_loose_version() {
    for raw in ["1.2.3foo", "01.2.3"] {
        let error = args_with_new_version(raw)
            .validate_new_version()
            .expect_err("a loose version must be rejected");
        assert_eq!(error_code(&error).as_deref(), Some("ERR_PNPM_INVALID_VERSION_BUMP"), "{raw}");
    }
}

#[test]
fn no_new_version_flag_validates_and_applies_as_a_noop() {
    let args = publish_args();
    args.validate_new_version().expect("no flag validates");
    let dir = tempfile::tempdir().expect("a project dir");
    args.apply_new_version(dir.path(), None).expect("no flag applies as a no-op");
    assert!(!dir.path().join("package.json").exists());
}

#[test]
fn apply_new_version_rewrites_the_project_manifest() {
    let dir = tempfile::tempdir().expect("a project dir");
    let manifest_path = dir.path().join("package.json");
    std::fs::write(&manifest_path, r#"{"name":"pkg","version":"1.0.0"}"#)
        .expect("write package.json");

    let bumped = args_with_new_version("2.0.0-alpha.1")
        .apply_new_version(dir.path(), None)
        .expect("the version is applied");
    assert_eq!(bumped.as_deref(), Some(&HashSet::from(["pkg".to_string()])));

    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).expect("read package.json"))
            .expect("parse package.json");
    assert_eq!(written["version"], "2.0.0-alpha.1");
    assert_eq!(written["name"], "pkg");
}

#[test]
fn apply_new_version_resolves_a_relative_package_argument() {
    let dir = tempfile::tempdir().expect("a command dir");
    let package_dir = dir.path().join("subpkg");
    std::fs::create_dir(&package_dir).expect("create the package dir");
    std::fs::write(package_dir.join("package.json"), r#"{"name":"pkg","version":"1.0.0"}"#)
        .expect("write package.json");
    let mut args = args_with_new_version("3.0.0");
    args.package = Some("subpkg".to_owned());

    args.apply_new_version(dir.path(), None)
        .expect("the version is applied to the argument directory");

    let written: Value = serde_json::from_str(
        &std::fs::read_to_string(package_dir.join("package.json")).expect("read package.json"),
    )
    .expect("parse package.json");
    assert_eq!(written["version"], "3.0.0");
}

fn read_json(path: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("read the manifest"))
        .expect("parse the manifest")
}

#[test]
fn apply_new_version_skips_a_nameless_manifest() {
    let dir = tempfile::tempdir().expect("a project dir");
    let manifest_path = dir.path().join("package.json");
    std::fs::write(&manifest_path, r#"{"version":"1.0.0"}"#).expect("write package.json");

    let bumped = args_with_new_version("2.0.0")
        .apply_new_version(dir.path(), None)
        .expect("a nameless manifest is skipped");

    assert_eq!(bumped.as_deref(), Some(&HashSet::new()));
    assert_eq!(read_json(&manifest_path)["version"], "1.0.0");
}

#[test]
fn apply_new_version_ignores_a_missing_manifest() {
    let dir = tempfile::tempdir().expect("an empty dir");
    args_with_new_version("2.0.0")
        .apply_new_version(dir.path(), None)
        .expect("a missing manifest is left to the pack");
    assert!(!dir.path().join("package.json").exists());
}

/// The pack reads the published version from the `publishConfig.directory`
/// manifest.
#[test]
fn apply_new_version_rewrites_the_publish_directory_manifest() {
    let dir = tempfile::tempdir().expect("a project dir");
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name":"pkg","version":"1.0.0","publishConfig":{"directory":"dist"}}"#,
    )
    .expect("write package.json");
    std::fs::create_dir(dir.path().join("dist")).expect("create dist");
    std::fs::write(dir.path().join("dist/package.json"), r#"{"name":"pkg","version":"1.0.0"}"#)
        .expect("write dist/package.json");

    args_with_new_version("2.0.0")
        .apply_new_version(dir.path(), None)
        .expect("the version is applied");

    assert_eq!(read_json(&dir.path().join("package.json"))["version"], "2.0.0");
    assert_eq!(read_json(&dir.path().join("dist/package.json"))["version"], "2.0.0");
}

#[test]
fn apply_new_version_rejects_an_escaping_publish_directory() {
    let dir = tempfile::tempdir().expect("a parent dir");
    let project_dir = dir.path().join("pkg");
    let other_dir = dir.path().join("other");
    std::fs::create_dir(&project_dir).expect("create pkg");
    std::fs::create_dir(&other_dir).expect("create other");
    std::fs::write(other_dir.join("package.json"), r#"{"name":"other","version":"1.0.0"}"#)
        .expect("write other/package.json");
    let absolute = other_dir
        .to_str()
        .expect("a UTF-8 path")
        .to_owned();

    for directory in ["../other", absolute.as_str()] {
        std::fs::write(
            project_dir.join("package.json"),
            json!({ "name": "pkg", "version": "1.0.0", "publishConfig": { "directory": directory } })
                .to_string(),
        )
        .expect("write package.json");

        let error = args_with_new_version("2.0.0")
            .apply_new_version(&project_dir, None)
            .expect_err("an escaping publish directory must be rejected");

        assert_eq!(
            error_code(&error).as_deref(),
            Some("ERR_PNPM_INVALID_PUBLISH_DIRECTORY"),
            "{directory}",
        );
        assert_eq!(read_json(&project_dir.join("package.json"))["version"], "1.0.0", "{directory}");
        assert_eq!(read_json(&other_dir.join("package.json"))["version"], "1.0.0", "{directory}");
    }
}

#[test]
fn set_projects_version_rejects_an_escaping_publish_directory() {
    let dir = tempfile::tempdir().expect("a parent dir");
    let workspace_dir = dir.path().join("workspace");
    std::fs::create_dir(&workspace_dir).expect("create the workspace");
    let outside_dir = dir.path().join("outside");
    std::fs::create_dir(&outside_dir).expect("create outside");
    std::fs::write(outside_dir.join("package.json"), r#"{"name":"outside","version":"1.0.0"}"#)
        .expect("write outside/package.json");
    write_workspace(
        &workspace_dir,
        &[
            ("pkg-a", json!({ "name": "pkg-a", "version": "1.0.0" })),
            (
                "pkg-b",
                json!({
                    "name": "pkg-b",
                    "version": "1.0.0",
                    "publishConfig": { "directory": "../../../outside" },
                }),
            ),
        ],
    );
    let config = Config::default();
    let (mut projects, _) =
        discover_workspace_projects(&workspace_dir, &config).expect("discover the workspace");
    let selected =
        select_recursive_projects(&projects, &config, &workspace_dir, AutoExcludeRoot::Disabled)
            .expect("select the workspace")
            .selected_dirs();

    let error = set_projects_version(&mut projects, &selected, Some(&workspace_dir), "2.0.0")
        .expect_err("an escaping publish directory must be rejected");

    assert_eq!(error_code(&error).as_deref(), Some("ERR_PNPM_INVALID_PUBLISH_DIRECTORY"));
    for manifest in ["packages/pkg-a/package.json", "packages/pkg-b/package.json"] {
        assert_eq!(read_json(&workspace_dir.join(manifest))["version"], "1.0.0", "{manifest}");
    }
    assert_eq!(read_json(&outside_dir.join("package.json"))["version"], "1.0.0");
}

#[test]
fn set_projects_version_rewrites_a_publish_directory_inside_the_workspace() {
    let dir = tempfile::tempdir().expect("a workspace dir");
    write_workspace(
        dir.path(),
        &[(
            "pkg",
            json!({ "name": "pkg", "version": "1.0.0", "publishConfig": { "directory": "../../dist/pkg" } }),
        )],
    );
    std::fs::create_dir_all(dir.path().join("dist/pkg")).expect("create dist/pkg");
    std::fs::write(dir.path().join("dist/pkg/package.json"), r#"{"name":"pkg","version":"1.0.0"}"#)
        .expect("write dist/pkg/package.json");

    bump_workspace(dir.path(), "2.0.0");

    assert_eq!(read_json(&dir.path().join("dist/pkg/package.json"))["version"], "2.0.0");
}

#[test]
fn apply_new_version_ignores_the_publish_directory_of_a_nameless_manifest() {
    let dir = tempfile::tempdir().expect("a project dir");
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"version":"1.0.0","publishConfig":{"directory":"../other"}}"#,
    )
    .expect("write package.json");

    let bumped = args_with_new_version("2.0.0")
        .apply_new_version(dir.path(), None)
        .expect("a nameless manifest is skipped");

    assert_eq!(bumped.as_deref(), Some(&HashSet::new()));
}

fn write_workspace(dir: &std::path::Path, packages: &[(&str, Value)]) {
    std::fs::write(dir.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    for (dir_name, manifest) in packages {
        let package_dir = dir.join("packages").join(dir_name);
        std::fs::create_dir_all(&package_dir).expect("create the package dir");
        std::fs::write(package_dir.join("package.json"), manifest.to_string())
            .expect("write package.json");
    }
}

fn bump_workspace(
    dir: &std::path::Path,
    new_version: &str,
) -> (Vec<pnpm_workspace::Project>, HashSet<String>) {
    bump_filtered_workspace(dir, &[], new_version)
}

fn bump_filtered_workspace(
    dir: &std::path::Path,
    filter: &[&str],
    new_version: &str,
) -> (Vec<pnpm_workspace::Project>, HashSet<String>) {
    let config = Config {
        filter: filter
            .iter()
            .map(|selector| (*selector).to_owned())
            .collect(),
        ..Config::default()
    };
    let (mut projects, _) =
        discover_workspace_projects(dir, &config).expect("discover the workspace");
    let selected = select_recursive_projects(&projects, &config, dir, AutoExcludeRoot::Disabled)
        .expect("select the workspace")
        .selected_dirs();
    let bumped = set_projects_version(&mut projects, &selected, Some(dir), new_version)
        .expect("the version is applied recursively");
    (projects, HashSet::clone(&bumped))
}

#[test]
fn set_projects_version_bumps_every_selected_package() {
    let dir = tempfile::tempdir().expect("a workspace dir");
    write_workspace(
        dir.path(),
        &[
            ("pkg-a", json!({ "name": "pkg-a", "version": "1.0.0" })),
            ("pkg-b", json!({ "name": "pkg-b", "version": "2.0.0", "private": true })),
        ],
    );

    let (projects, bumped) = bump_workspace(dir.path(), "3.0.0");

    assert_eq!(bumped, HashSet::from(["pkg-a".to_string(), "pkg-b".to_string()]));
    for name in ["pkg-a", "pkg-b"] {
        let manifest_path = dir
            .path()
            .join("packages")
            .join(name)
            .join("package.json");
        assert_eq!(read_json(&manifest_path)["version"], "3.0.0", "{name} must be bumped on disk");
    }
    for project in &projects {
        assert_eq!(
            project.manifest.value()["version"],
            "3.0.0",
            "the in-memory manifest is bumped",
        );
    }
}

fn write_shared_name_workspace(dir: &std::path::Path) {
    write_workspace(
        dir,
        &[
            ("one", json!({ "name": "dup", "version": "1.0.0" })),
            ("two", json!({ "name": "dup", "version": "1.0.0" })),
            ("other", json!({ "name": "other", "version": "1.0.0" })),
        ],
    );
}

#[test]
fn set_projects_version_leaves_out_a_partly_bumped_shared_name() {
    let dir = tempfile::tempdir().expect("a workspace dir");
    write_shared_name_workspace(dir.path());

    let (_, bumped) = bump_filtered_workspace(dir.path(), &["./packages/one", "other"], "2.0.0");

    assert_eq!(bumped, HashSet::from(["other".to_string()]));
}

/// Every project named `dup` carries the new version, so the name-keyed
/// lookup cannot pick a stale one.
#[test]
fn set_projects_version_keeps_a_shared_name_bumped_everywhere() {
    let dir = tempfile::tempdir().expect("a workspace dir");
    write_shared_name_workspace(dir.path());

    let (_, bumped) = bump_workspace(dir.path(), "2.0.0");

    assert_eq!(bumped, HashSet::from(["dup".to_string(), "other".to_string()]));
}
