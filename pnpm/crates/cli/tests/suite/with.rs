//! Ports [`pnpm11/pnpm/test/withCommand.test.ts`](https://github.com/pnpm/pnpm/blob/664d81d95b84d7fca2f91f737c5ab56e3784a81e/pnpm11/pnpm/test/withCommand.test.ts).

use crate::_utils::{
    append_workspace_yaml_key,
    set_minimum_release_age,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
};
use std::{
    fs,
    path::Path,
    process::{
        Command,
        Output,
    },
};

const PINNED_PNPM_VERSION: &str = "9.3.0";

#[test]
fn with_current_runs_the_currently_active_pnpm_even_when_project_pins_a_different_version() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &serde_json::json!({ "packageManager": "pnpm@9.3.0" }));

    let output = test_command(pacquet, root.path())
        .with_args(["with", "current", "--version"])
        .output()
        .expect("run pacquet with current --version");
    dbg!(&output);
    assert_success(&output);
    assert_current_version(&output);
    assert!(!stdout(&output).contains("9.3.0"));

    drop(root);
}

#[test]
fn with_current_bypasses_the_package_manager_check_when_an_unrelated_manager_is_pinned() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &serde_json::json!({ "packageManager": "yarn@4.0.0" }));

    let output = test_command(pacquet, root.path())
        .with_args(["with", "current", "--version"])
        .output()
        .expect("run pacquet with current --version");
    dbg!(&output);
    assert_success(&output);
    assert!(!stderr(&output).contains("This project is configured to use yarn"));

    drop(root);
}

#[test]
fn with_current_bypasses_dev_engines_package_manager_with_on_fail_download() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "devEngines": {
                "packageManager": {
                    "name": "pnpm",
                    "version": "9.3.0",
                    "onFail": "download",
                },
            },
        }),
    );

    let output = test_command(pacquet, root.path())
        .with_args(["with", "current", "--version"])
        .output()
        .expect("run pacquet with current --version");
    dbg!(&output);
    assert_success(&output);
    assert_current_version(&output);
    assert!(!stdout(&output).contains("9.3.0"));

    drop(root);
}

#[test]
fn with_forwards_subsequent_args_to_the_child_pnpm() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &serde_json::json!({ "name": "project", "version": "1.0.0" }));

    let output = test_command(pacquet, root.path())
        .with_args(["with", "current", "--version"])
        .output()
        .expect("run pacquet with current --version");
    dbg!(&output);
    assert_success(&output);
    assert_semver_like(stdout(&output).trim());

    drop(root);
}

#[test]
fn with_current_dispatches_the_inner_command_after_global_options() {
    for global in [vec!["--color"], vec!["--yes"], vec!["--workspace-root"], vec!["-yC", "."]] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        write_manifest(&workspace, &serde_json::json!({ "name": "project", "version": "1.0.0" }));

        let args: Vec<&str> = global
            .iter()
            .copied()
            .chain(["with", "current", "--version"])
            .collect();
        let output = test_command(pacquet, root.path())
            .with_args(args)
            .output()
            .expect("run pacquet with current --version after a global option");
        dbg!(&global, &output);
        assert_success(&output);
        assert_semver_like(stdout(&output).trim());

        drop(root);
    }
}

#[test]
fn with_fails_when_no_spec_is_provided() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();

    let output = test_command(pacquet, root.path())
        .with_args(["with"])
        .output()
        .expect("run pacquet with");
    dbg!(&output);
    assert!(!output.status.success(), "pacquet with (no spec) should fail");

    let stderr = stderr(&output);
    assert!(stderr.contains("Missing version argument"), "stderr should explain the gap: {stderr}");

    drop(root);
}

#[test]
fn with_version_downloads_and_runs_the_specified_pnpm_version() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_manifest(&workspace, &serde_json::json!({ "name": "project", "version": "1.0.0" }));

    let registry_arg = format!("--config.registry={}", mock_instance.url());
    let output = test_command(pacquet, root.path())
        .with_args([registry_arg.as_str(), "with", PINNED_PNPM_VERSION, "help"])
        .output()
        .expect("run pacquet with a specified pnpm version");
    dbg!(&output);
    assert_success(&output);
    assert!(
        stdout(&output).contains("Version 9.3.0"),
        "downloaded pnpm help should show the requested version; stdout:\n{}",
        stdout(&output),
    );

    drop((root, mock_instance));
}

#[test]
fn with_version_ignores_the_package_manager_pin_and_uses_the_requested_version() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_manifest(&workspace, &serde_json::json!({ "packageManager": "pnpm@9.1.0" }));

    let registry_arg = format!("--config.registry={}", mock_instance.url());
    let output = test_command(pacquet, root.path())
        .with_args([registry_arg.as_str(), "with", PINNED_PNPM_VERSION, "help"])
        .output()
        .expect("run pacquet with a specified pnpm version");
    dbg!(&output);
    assert_success(&output);
    let stdout = stdout(&output);
    assert!(
        stdout.contains("Version 9.3.0"),
        "downloaded pnpm help should show the requested version; stdout:\n{stdout}",
    );
    assert!(!stdout.contains("Version 9.1.0"), "the packageManager pin must be ignored");

    drop((root, mock_instance));
}

#[test]
fn with_version_does_not_record_minimum_release_age_excludes_in_the_project() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_manifest(&workspace, &serde_json::json!({ "name": "project", "version": "1.0.0" }));
    set_minimum_release_age(&workspace, 60 * 24 * 365 * 100);
    append_workspace_yaml_key(&workspace, "minimumReleaseAgeStrict", false);
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");

    let registry_arg = format!("--config.registry={}", mock_instance.url());
    let output = test_command(pacquet, root.path())
        .with_args([registry_arg.as_str(), "with", PINNED_PNPM_VERSION, "help"])
        .output()
        .expect("run pacquet with a specified pnpm version");
    dbg!(&output);
    assert_success(&output);
    assert!(stdout(&output).contains("Version 9.3.0"), "stdout:\n{}", stdout(&output));
    assert_eq!(fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml"), yaml);

    drop((root, mock_instance));
}

#[test]
fn with_current_requires_a_command() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();

    let output = test_command(pacquet, root.path())
        .with_args(["with", "current"])
        .output()
        .expect("run pacquet with current");
    dbg!(&output);
    assert!(!output.status.success(), "pacquet with current (no command) should fail");

    let stderr = stderr(&output);
    assert!(
        stderr.contains(r#"Missing command after "current""#),
        "stderr should explain the gap: {stderr}",
    );

    drop(root);
}

fn test_command(command: Command, root: &Path) -> Command {
    let mut command = command
        .without_ambient_pnpm_config()
        .with_env("PNPM_HOME", root.join("pnpm-home"));
    command = command
        .with_env("HOME", root)
        .with_env("XDG_CONFIG_HOME", root.join("xdg-config"))
        .without_env("COREPACK_ROOT");
    command
}

fn write_manifest(workspace: &Path, manifest: &serde_json::Value) {
    fs::write(workspace.join("package.json"), manifest.to_string()).expect("write package.json");
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command should succeed\nstdout:\n{}\nstderr:\n{}",
        stdout(output),
        stderr(output),
    );
}

fn assert_current_version(output: &Output) {
    assert_eq!(stdout(output).trim(), pnpm_config::PNPM_VERSION);
}

fn assert_semver_like(value: &str) {
    let mut parts = value.split('.');
    assert!(
        parts
            .next()
            .filter(|part| !part.is_empty())
            .map(str::chars)
            .is_some_and(|mut chars| chars.all(|c| c.is_ascii_digit()))
            && parts
                .next()
                .filter(|part| !part.is_empty())
                .map(str::chars)
                .is_some_and(|mut chars| chars.all(|c| c.is_ascii_digit()))
            && parts
                .next()
                .map(str::chars)
                .map(|mut chars| chars.next())
                .is_some_and(|chars| chars.is_some_and(|c| c.is_ascii_digit())),
        "expected a semver-looking version, got {value:?}",
    );
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_held_engine_lock_installs_the_engine_privately() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_manifest(&workspace, &serde_json::json!({ "name": "project", "version": "1.0.0" }));
    let engine_store = root.path().join("pnpm-home/package-manager-store/v11");
    // A lock directory with no liveness record is one an older pnpm
    // holds, and counts as held until it ages out.
    fs::create_dir_all(engine_store.join(format!(
        "tmp/engine-locks/@pnpm+exe@{PINNED_PNPM_VERSION}.lock",
    )))
    .expect("hold the engine slot lock");

    let registry_arg = format!("--config.registry={}", mock_instance.url());
    let output = test_command(pacquet, root.path())
        .with_args([registry_arg.as_str(), "with", PINNED_PNPM_VERSION, "help"])
        .output()
        .expect("run pacquet with a specified pnpm version");
    dbg!(&output);
    assert_success(&output);
    assert!(stdout(&output).contains("Version 9.3.0"), "stdout:\n{}", stdout(&output));
    // Entering the slot links the engine's bins into it, at
    // `links/<scope>/<name>/<version>/<hash>/bin`.
    let linked_slots: Vec<_> = walkdir::WalkDir::new(engine_store.join("links"))
        .into_iter()
        .flatten()
        .filter(|entry| entry.depth() == 5)
        .filter(|entry| entry.file_name() == "bin")
        .map(|entry| entry.path().to_path_buf())
        .collect();
    assert!(linked_slots.is_empty(), "the held slot must not be entered: {linked_slots:?}");
    let private_installs = engine_store.join("tmp/private");
    let left_behind: Vec<_> = fs::read_dir(&private_installs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert!(
        left_behind.is_empty(),
        "the private install is removed once the engine has run: {left_behind:?}",
    );

    drop((root, mock_instance));
}

/// `pnpm store prune` keeps a pnpm version that ran since the previous prune,
/// and removes it once a prune finds it unused.
#[test]
fn store_prune_removes_the_pnpm_versions_unused_since_the_previous_prune() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_manifest(&workspace, &serde_json::json!({ "name": "project", "version": "1.0.0" }));
    let registry_arg = format!("--config.registry={}", mock_instance.url());
    let pnpm = |args: &[&str]| {
        let pacquet = Command::cargo_bin("pnpm").expect("find the pnpm binary");
        let output = test_command(pacquet, root.path())
            .with_current_dir(&workspace)
            .with_arg(&registry_arg)
            .with_args(args)
            .output()
            .expect("run pacquet");
        dbg!(&output);
        assert_success(&output);
    };
    let engine_slots = || -> Vec<_> {
        let links = root.path().join("pnpm-home/package-manager-store/v11/links/@pnpm/exe");
        walkdir::WalkDir::new(links)
            .min_depth(2)
            .max_depth(2)
            .into_iter()
            .flatten()
            .map(|entry| entry.path().to_path_buf())
            .collect()
    };

    pnpm(&["with", PINNED_PNPM_VERSION, "help"]);
    let installed = engine_slots();
    assert_eq!(installed.len(), 1, "the engine is installed into one slot: {installed:?}");

    pnpm(&["store", "prune"]);
    assert_eq!(engine_slots(), installed, "the prune keeps the pnpm that ran since the last one");

    pnpm(&["store", "prune"]);
    assert!(engine_slots().is_empty(), "the prune removes the pnpm unused since the last one");

    pnpm(&["with", PINNED_PNPM_VERSION, "help"]);
    assert_eq!(engine_slots().len(), 1, "a removed pnpm is installed again on its next use");

    drop((root, mock_instance));
}

/// A task runner that pins `packageManager` spawns many `pnpm run`
/// children at once, and on a cold cache every one of them installs the
/// same engine into the same host-wide store slot. They must not clobber
/// each other's slot mid-install.
#[test]
fn concurrent_engine_installs_all_succeed_on_a_cold_cache() {
    const CONCURRENCY: usize = 7;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_manifest(&workspace, &serde_json::json!({ "name": "project", "version": "1.0.0" }));

    // Every child is spawned before any of them is waited on, that
    // overlap is the whole point, since a serial run never races.
    let registry_arg = format!("--config.registry={}", mock_instance.url());
    let mut children = Vec::with_capacity(CONCURRENCY);
    for _ in 0..CONCURRENCY {
        let pacquet = Command::cargo_bin("pnpm").expect("find the pnpm binary");
        children.push(
            test_command(pacquet, root.path())
                .with_current_dir(&workspace)
                .with_args([registry_arg.as_str(), "with", PINNED_PNPM_VERSION, "help"])
                .with_stdout(std::process::Stdio::piped())
                .with_stderr(std::process::Stdio::piped())
                .spawn()
                .expect("spawn a concurrent engine install"),
        );
    }

    let mut outputs = Vec::with_capacity(CONCURRENCY);
    for child in children {
        outputs.push(child.wait_with_output().expect("wait for a concurrent engine install"));
    }
    for output in &outputs {
        assert_success(output);
        assert!(stdout(output).contains("Version 9.3.0"), "stdout:\n{}", stdout(output));
    }

    drop((root, mock_instance));
}

#[test]
fn with_current_composes_with_pm_prefix_and_subcommand_boolean_flags() {
    let CommandTempCwd { pacquet: _, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "name": "demo-argv",
            "version": "1.0.0",
            "packageManager": "yarn@4.0.0",
            "scripts": {
                "clean": "echo script-clean-ran",
            },
        }),
    );
    let node_modules = workspace.join("node_modules/pkg");
    fs::create_dir_all(&node_modules).expect("seed node_modules");
    fs::write(node_modules.join("package.json"), "{}").expect("seed package.json");

    let list_out = test_command(Command::cargo_bin("pnpm").expect("pnpm bin"), root.path())
        .with_args([
            "--dir",
            workspace.to_str().expect("UTF-8 path"),
            "with",
            "current",
            "pm",
            "list",
        ])
        .output()
        .expect("run with current pm list");
    assert_success(&list_out);

    #[cfg(unix)]
    {
        let clean_out = test_command(Command::cargo_bin("pnpm").expect("pnpm bin"), root.path())
            .with_args([
                "--dir",
                workspace.to_str().expect("UTF-8 path"),
                "with",
                "current",
                "pm",
                "clean",
            ])
            .output()
            .expect("run with current pm clean");
        assert_success(&clean_out);
        assert!(!stdout(&clean_out).contains("script-clean-ran"));
        assert!(!workspace.join("node_modules/pkg").exists());
    }

    let new_pkg = workspace.join("new-pkg");
    fs::create_dir_all(&new_pkg).expect("create new-pkg");
    let init_out = test_command(Command::cargo_bin("pnpm").expect("pnpm bin"), root.path())
        .with_env("PNPM_CONFIG_OFFLINE", "true")
        .with_args([
            "--dir",
            new_pkg.to_str().expect("UTF-8 path"),
            "--bare",
            "with",
            "current",
            "init",
        ])
        .output()
        .expect("run --bare with current init");
    assert_success(&init_out);
    let created: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(new_pkg.join("package.json")).expect("read init manifest"),
    )
    .expect("parse init manifest");
    assert_eq!(created.get("name"), None);
    assert_eq!(created.get("version"), None);
    assert_eq!(created["type"], serde_json::json!("module"));

    drop(root);
}
