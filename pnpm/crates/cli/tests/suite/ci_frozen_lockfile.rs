use crate::_utils::{
    ndjson_records,
    pnpm_in,
};
use command_extra::CommandExtra;

use assert_cmd::prelude::*;
use std::{
    fs,
    path::Path,
    process::Command,
};
use tempfile::{
    TempDir,
    tempdir,
};

const OUTDATED_LOCKFILE: &str = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      old-dependency:\n        specifier: file:dependency\n        version: link:dependency\n";
const EMPTY_LOCKFILE: &str = "lockfileVersion: '9.0'\nimporters:\n  .: {}\n";

fn pnpm_in_ci(workspace: &Path) -> Command {
    pacquet_without_ci(workspace).with_env("CI", "true")
}

fn pnpm_in_github_actions(workspace: &Path) -> Command {
    pacquet_without_ci(workspace).with_env("GITHUB_ACTIONS", "true")
}

fn pnpm_in_aws_codebuild(workspace: &Path) -> Command {
    pacquet_without_ci(workspace)
        .with_env("CODEBUILD_BUILD_ARN", "arn:aws:codebuild:us-east-1:000000000000:build/project:1")
}

fn pacquet_without_ci(workspace: &Path) -> Command {
    let mut command = pnpm_in(workspace).without_env("PNPM_CONFIG_CI").without_env("NODE");
    for name in pnpm_config::CI_ENV_VARS {
        command = command.without_env(name);
    }
    command
}

fn outdated_lockfile_project() -> TempDir {
    let root = tempdir().expect("create temp directory");
    let workspace = root.path();
    let dependency_dir = workspace.join("dependency");
    fs::create_dir(&dependency_dir).expect("create local dependency directory");
    fs::write(
        dependency_dir.join("package.json"),
        serde_json::json!({ "name": "local-dependency", "version": "1.0.0" }).to_string(),
    )
    .expect("write local dependency manifest");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "local-dependency": "file:dependency" } }).to_string(
        ),
    )
    .expect("write project manifest");
    fs::write(workspace.join("pnpm-lock.yaml"), OUTDATED_LOCKFILE).expect("write stale lockfile");
    root
}

fn assert_lockfile_was_updated(workspace: &Path) {
    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile after install");
    assert_ne!(lockfile, OUTDATED_LOCKFILE);
    assert!(
        lockfile.contains("local-dependency"),
        "updated lockfile must contain the local dependency; got:\n{lockfile}",
    );
}

#[test]
fn ndjson_suggests_updating_a_stale_lockfile_without_changing_it() {
    let root = outdated_lockfile_project();
    let workspace = root.path();
    let output = pnpm_in_ci(workspace)
        .with_args(["install", "--reporter=ndjson"])
        .assert()
        .failure();
    let records = ndjson_records(output.get_output());
    let error = records
        .iter()
        .find(|record| record["level"] == "error")
        .unwrap();
    assert_eq!(error["code"], "ERR_PNPM_OUTDATED_LOCKFILE");
    assert_eq!(error["hint"]["action"], "updateLockfile");
    assert!(
        error["hint"]["message"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
    );
    assert_eq!(fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap(), OUTDATED_LOCKFILE);
}

#[test]
fn ci_rejects_an_outdated_lockfile_by_default() {
    for command_in_ci in [pnpm_in_ci, pnpm_in_github_actions, pnpm_in_aws_codebuild] {
        let root = outdated_lockfile_project();
        let workspace = root.path();
        let lockfile_path = workspace.join("pnpm-lock.yaml");

        let assert = command_in_ci(workspace)
            .with_arg("install")
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
        assert!(
            stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"),
            "CI install must report the outdated lockfile; got:\n{stderr}",
        );
        assert_eq!(
            fs::read_to_string(lockfile_path).expect("read lockfile after failed install"),
            OUTDATED_LOCKFILE,
        );
    }

    let root = outdated_lockfile_project();
    let workspace = root.path();
    pnpm_in(workspace)
        .with_env("CI", "true")
        .with_env("PNPM_CONFIG_CI", "false")
        .with_arg("install")
        .assert()
        .success();
}

#[test]
fn ci_values_enable_the_default_in_github_actions() {
    for ci_value in ["1", "true"] {
        let root = outdated_lockfile_project();
        let workspace = root.path();

        let assert = pacquet_without_ci(workspace)
            .with_env("CI", ci_value)
            .with_env("GITHUB_ACTIONS", "true")
            .with_arg("install")
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
        assert!(
            stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"),
            "CI={ci_value} in GitHub Actions must report the outdated lockfile; got:\n{stderr}",
        );
    }
}

#[test]
fn ci_false_disables_the_default_in_github_actions() {
    let root = outdated_lockfile_project();
    let workspace = root.path();

    pacquet_without_ci(workspace)
        .with_env("CI", "false")
        .with_env("GITHUB_ACTIONS", "true")
        .with_arg("install")
        .assert()
        .success();

    assert_lockfile_was_updated(workspace);
}

#[test]
fn workspace_manifest_cannot_disable_ci_detection() {
    let root = outdated_lockfile_project();
    let workspace = root.path();
    fs::write(workspace.join("pnpm-workspace.yaml"), "ci: false\n")
        .expect("write workspace manifest");

    let assert = pnpm_in_ci(workspace)
        .with_arg("install")
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(
        stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"),
        "workspace ci:false must not disable CI detection; got:\n{stderr}",
    );
    assert_eq!(
        fs::read_to_string(workspace.join("pnpm-lock.yaml"))
            .expect("read lockfile after failed install"),
        OUTDATED_LOCKFILE,
    );
}

#[test]
fn ci_honors_explicit_prefer_frozen_lockfile_values() {
    let frozen_root = outdated_lockfile_project();
    let frozen_workspace = frozen_root.path();
    let assert = pnpm_in_ci(frozen_workspace)
        .with_args(["install", "--prefer-frozen-lockfile"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(
        stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"),
        "CI install with --prefer-frozen-lockfile must report outdated lockfile; got:\n{stderr}",
    );
    assert_eq!(
        fs::read_to_string(frozen_workspace.join("pnpm-lock.yaml"))
            .expect("read lockfile after failed install"),
        OUTDATED_LOCKFILE,
    );

    let mutable_root = outdated_lockfile_project();
    let mutable_workspace = mutable_root.path();
    pnpm_in_ci(mutable_workspace)
        .with_args(["install", "--no-prefer-frozen-lockfile"])
        .assert()
        .success();
    assert_lockfile_was_updated(mutable_workspace);
}

#[test]
fn ci_honors_configured_prefer_frozen_lockfile_values() {
    let frozen_root = outdated_lockfile_project();
    let frozen_workspace = frozen_root.path();
    let assert = pnpm_in_ci(frozen_workspace)
        .with_env("PNPM_CONFIG_PREFER_FROZEN_LOCKFILE", "true")
        .with_arg("install")
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(
        stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"),
        "CI install with prefer-frozen-lockfile=true must report outdated lockfile; got:\n{stderr}",
    );
    assert_eq!(
        fs::read_to_string(frozen_workspace.join("pnpm-lock.yaml"))
            .expect("read lockfile after failed install"),
        OUTDATED_LOCKFILE,
    );

    let mutable_root = outdated_lockfile_project();
    let mutable_workspace = mutable_root.path();
    pnpm_in_ci(mutable_workspace)
        .with_env("PNPM_CONFIG_PREFER_FROZEN_LOCKFILE", "false")
        .with_arg("install")
        .assert()
        .success();
    assert_lockfile_was_updated(mutable_workspace);
}

#[test]
fn ci_honors_pnpmfile_prefer_frozen_lockfile_values() {
    let frozen_root = outdated_lockfile_project();
    let frozen_workspace = frozen_root.path();
    fs::write(
        frozen_workspace.join(".pnpmfile.cjs"),
        "module.exports = { hooks: { updateConfig (config) { config.preferFrozenLockfile = true; return config } } }",
    )
    .expect("write updateConfig hook");
    let assert = pnpm_in_ci(frozen_workspace)
        .with_arg("install")
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(
        stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE")
            || stderr.contains("ERR_PNPM_LOCKFILE_CONFIG_MISMATCH"),
        "got:\n{stderr}",
    );
    assert_eq!(
        fs::read_to_string(frozen_workspace.join("pnpm-lock.yaml"))
            .expect("read lockfile after failed install"),
        OUTDATED_LOCKFILE,
    );

    let mutable_root = outdated_lockfile_project();
    let mutable_workspace = mutable_root.path();
    fs::write(
        mutable_workspace.join(".pnpmfile.cjs"),
        "module.exports = { hooks: { updateConfig (config) { config.preferFrozenLockfile = false; return config } } }",
    )
    .expect("write updateConfig hook");
    pnpm_in_ci(mutable_workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_lockfile_was_updated(mutable_workspace);
}

#[test]
fn ci_honors_workspace_manifest_prefer_frozen_lockfile_values() {
    let frozen_root = outdated_lockfile_project();
    let frozen_workspace = frozen_root.path();
    fs::write(frozen_workspace.join("pnpm-workspace.yaml"), "preferFrozenLockfile: true\n")
        .expect("write pnpm-workspace.yaml");
    let assert = pnpm_in_ci(frozen_workspace)
        .with_arg("install")
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"), "got:\n{stderr}");
    assert_eq!(
        fs::read_to_string(frozen_workspace.join("pnpm-lock.yaml"))
            .expect("read lockfile after failed install"),
        OUTDATED_LOCKFILE,
    );

    let mutable_root = outdated_lockfile_project();
    let mutable_workspace = mutable_root.path();
    fs::write(mutable_workspace.join("pnpm-workspace.yaml"), "preferFrozenLockfile: false\n")
        .expect("write pnpm-workspace.yaml");
    pnpm_in_ci(mutable_workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_lockfile_was_updated(mutable_workspace);
}

#[test]
fn explicit_frozen_lockfile_values_take_priority_over_prefer_flags() {
    for prefer_arg in ["--prefer-frozen-lockfile", "--no-prefer-frozen-lockfile"] {
        let frozen_root = outdated_lockfile_project();
        let frozen_workspace = frozen_root.path();
        let assert = pnpm_in_ci(frozen_workspace)
            .with_args(["install", prefer_arg, "--frozen-lockfile"])
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
        assert!(stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"), "got:\n{stderr}");
        assert_eq!(
            fs::read_to_string(frozen_workspace.join("pnpm-lock.yaml"))
                .expect("read lockfile after failed install"),
            OUTDATED_LOCKFILE,
        );

        let mutable_root = outdated_lockfile_project();
        let mutable_workspace = mutable_root.path();
        pnpm_in_ci(mutable_workspace)
            .with_args(["install", prefer_arg, "--no-frozen-lockfile"])
            .assert()
            .success();
        assert_lockfile_was_updated(mutable_workspace);
    }
}

#[test]
fn configured_frozen_lockfile_values_take_priority_over_prefer_flags() {
    for prefer_arg in ["--prefer-frozen-lockfile", "--no-prefer-frozen-lockfile"] {
        let frozen_root = outdated_lockfile_project();
        let frozen_workspace = frozen_root.path();
        let assert = pnpm_in_ci(frozen_workspace)
            .with_env("PNPM_CONFIG_FROZEN_LOCKFILE", "true")
            .with_args(["install", prefer_arg])
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
        assert!(stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"), "got:\n{stderr}");
        assert_eq!(
            fs::read_to_string(frozen_workspace.join("pnpm-lock.yaml"))
                .expect("read lockfile after failed install"),
            OUTDATED_LOCKFILE,
        );

        let mutable_root = outdated_lockfile_project();
        let mutable_workspace = mutable_root.path();
        pnpm_in_ci(mutable_workspace)
            .with_env("PNPM_CONFIG_FROZEN_LOCKFILE", "false")
            .with_args(["install", prefer_arg])
            .assert()
            .success();
        assert_lockfile_was_updated(mutable_workspace);
    }
}

/// `--config.<setting>=<value>` reaches settings the command has no flag
/// table entry for.
#[test]
fn dotted_frozen_lockfile_setting_rejects_an_outdated_lockfile() {
    for token in ["--config.frozen-lockfile=true", "--config.frozenLockfile=true"] {
        let root = outdated_lockfile_project();
        let workspace = root.path();
        let assert = pacquet_without_ci(workspace)
            .with_args(["install", token])
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
        assert!(stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"), "{token}; got:\n{stderr}");
        assert_eq!(
            fs::read_to_string(workspace.join("pnpm-lock.yaml"))
                .expect("read lockfile after failed install"),
            OUTDATED_LOCKFILE,
        );
    }
}

#[test]
fn ci_install_without_a_nonempty_lockfile_generates_one() {
    for create_empty_lockfile in [false, true] {
        let root = tempdir().expect("create temp directory");
        let workspace = root.path();
        fs::write(workspace.join("package.json"), "{}").expect("write project manifest");
        if create_empty_lockfile {
            fs::write(workspace.join("pnpm-lock.yaml"), "").expect("write empty lockfile");
        }

        pnpm_in_ci(workspace)
            .with_arg("install")
            .assert()
            .success();

        let lockfile =
            fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read generated lockfile");
        assert!(!lockfile.is_empty(), "CI install must create a non-empty lockfile");
    }
}

#[test]
fn ci_install_with_a_semantically_empty_lockfile_updates_it() {
    let root = outdated_lockfile_project();
    let workspace = root.path();
    fs::write(workspace.join("pnpm-lock.yaml"), EMPTY_LOCKFILE)
        .expect("write semantically empty lockfile");

    pnpm_in_ci(workspace)
        .with_arg("install")
        .assert()
        .success();

    assert_lockfile_was_updated(workspace);
}
