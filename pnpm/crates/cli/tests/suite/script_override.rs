//! The built-in commands documented to prefer a same-named `package.json`
//! script, and `pnpm pm <name>` as the way to force the built-in anyway
//! (<https://pnpm.io/scripts#built-in-command-and-script-name-conflicts>).
//! `clean` has its own coverage in `clean.rs`.
use command_extra::CommandExtra;

use assert_cmd::cargo::CommandCargoExt;
use pnpm_testing_utils_registry::{
    bin::CommandTempCwd,
    command_env::CommandTestExt,
};
use std::{
    fs,
    path::Path,
    process::Command,
};

fn write_manifest(dir: &Path, name: &str, scripts: &serde_json::Value) {
    let manifest = serde_json::json!({
        "name": name,
        "version": "1.0.0",
        "scripts": scripts,
    });
    fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
}

/// `verifyDepsBeforeRun` is off so that the redirected run prints the
/// script and nothing else: the dependency check ahead of a `pnpm run`
/// reports on the install in a workspace it has not seen before, which
/// would drown out what these tests read the output for.
fn write_workspace_yaml(workspace: &Path) {
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nverifyDepsBeforeRun: false\n",
    )
    .expect("write pnpm-workspace.yaml");
}

/// A workspace whose root declares no scripts and whose `packages/a`
/// member declares the given ones.
fn workspace_with_member_scripts(workspace: &Path, scripts: &serde_json::Value) {
    write_manifest(workspace, "root-pkg", &serde_json::json!({}));
    write_workspace_yaml(workspace);
    let member = workspace.join("packages").join("a");
    fs::create_dir_all(&member).expect("create the workspace member");
    write_manifest(&member, "a", scripts);
}

fn run(workspace: &Path, args: &[&str]) -> std::process::Output {
    let mut command = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .without_ambient_pnpm_config()
        .with_current_dir(workspace)
        .with_args(args);
    command.output().expect("spawn pnpm")
}

#[test]
fn tasks_script_overrides_the_builtin_and_receives_arguments() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, "tasks-project", &serde_json::json!({ "tasks": "node tasks.cjs" }));
    write_workspace_yaml(&workspace);
    fs::write(
        workspace.join("tasks.cjs"),
        "require('fs').writeFileSync('args.json', JSON.stringify(process.argv.slice(2)))",
    )
    .unwrap();

    for args in [
        vec!["tasks"],
        vec!["tasks", "status", "cargo"],
        vec!["tasks", "status", "--custom-flag"],
        vec!["tasks", "custom", "--flag"],
        vec!["tasks", "custom", "--filter", "a"],
        vec!["tasks", "--custom-flag"],
    ] {
        let output = run(&workspace, &args);
        assert!(output.status.success(), "{output:?}");
        let forwarded: Vec<String> =
            serde_json::from_str(&fs::read_to_string(workspace.join("args.json")).unwrap())
                .unwrap();
        assert_eq!(forwarded, args[1..]);
    }

    let output = run(&workspace, &["pm", "tasks", "status", "unused-test-group"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout.contains("unused-test-group"), "{stdout}");
    let forwarded: Vec<String> =
        serde_json::from_str(&fs::read_to_string(workspace.join("args.json")).unwrap()).unwrap();
    assert_eq!(forwarded, ["--custom-flag"]);

    drop(root);
}

/// [pnpm/pnpm#18827](https://github.com/pnpm/pnpm/issues/18827)
#[test]
fn overriding_scripts_receive_the_options_the_builtin_declares() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(
        &workspace,
        "override-project",
        &serde_json::json!({ "deploy": "node args.cjs", "rebuild": "node args.cjs" }),
    );
    write_workspace_yaml(&workspace);
    fs::write(
        workspace.join("args.cjs"),
        "require('fs').writeFileSync('args.json', JSON.stringify(process.argv.slice(2)))",
    )
    .unwrap();

    for args in [
        vec!["deploy", "--dry-run"],
        vec!["deploy", "--prod", "out"],
        vec!["rebuild", "--pending", "some-pkg"],
    ] {
        let output = run(&workspace, &args);
        assert!(output.status.success(), "{output:?}");
        let forwarded: Vec<String> =
            serde_json::from_str(&fs::read_to_string(workspace.join("args.json")).unwrap())
                .unwrap();
        assert_eq!(forwarded, args[1..]);
    }

    drop(root);
}

#[test]
fn overriding_scripts_receive_options_the_builtin_does_not_declare() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(
        &workspace,
        "override-project",
        &serde_json::json!({ "deploy": "node args.cjs", "setup": "node args.cjs" }),
    );
    write_workspace_yaml(&workspace);
    fs::write(
        workspace.join("args.cjs"),
        "require('fs').writeFileSync('args.json', JSON.stringify(process.argv.slice(2)))",
    )
    .unwrap();

    for (args, forwarded) in [
        (vec!["deploy", "--custom", "value"], vec!["--custom", "value"]),
        (vec!["deploy", "--custom", "--dry-run", "out"], vec!["--custom", "--dry-run", "out"]),
        (vec!["deploy", "--custom", "--registry=http://registry.test/"], vec!["--custom"]),
        (vec!["setup", "extra", "-fC", ".", "--custom"], vec!["extra", "-f", "--custom"]),
    ] {
        let output = run(&workspace, &args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let received: Vec<String> =
            serde_json::from_str(&fs::read_to_string(workspace.join("args.json")).unwrap())
                .unwrap();
        assert_eq!(received, forwarded, "{args:?}");
    }

    drop(root);
}

#[test]
fn a_rejected_command_line_runs_no_script() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(
        &workspace,
        "override-project",
        &serde_json::json!({ "deploy": "node args.cjs" }),
    );
    write_workspace_yaml(&workspace);
    fs::write(
        workspace.join("args.cjs"),
        "require('fs').writeFileSync('args.json', JSON.stringify(process.argv.slice(2)))",
    )
    .unwrap();

    for args in [
        vec!["setup", "--custom"],
        vec!["pm", "deploy", "--custom"],
        // pnpm's `-C` in a cluster with an undeclared short.
        vec!["deploy", "-ZC", "."],
        // A setting with a value it does not take stays an error, script or not.
        vec!["deploy", "--custom", "--config.trust-policy=bogus"],
        vec!["deploy", "--custom", "--trust-policy=bogus"],
    ] {
        let output = run(&workspace, &args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("unexpected argument")
                || stderr.contains("Invalid value for --config.trust-policy"),
            "{args:?}: {stderr}",
        );
        assert!(!workspace.join("args.json").exists(), "{args:?}: the script ran");
    }

    drop(root);
}

/// A `--config.<key>=<value>` or a proxy URL may carry credentials, and the
/// script's command line is echoed to the output.
#[test]
fn overriding_scripts_do_not_receive_pnpm_settings() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(
        &workspace,
        "override-project",
        &serde_json::json!({
            "deploy": "node args.cjs",
            "clean": "node args.cjs",
            "tasks": "node args.cjs",
        }),
    );
    write_workspace_yaml(&workspace);
    fs::write(
        workspace.join("args.cjs"),
        "require('fs').writeFileSync('args.json', JSON.stringify(process.argv.slice(2)))",
    )
    .unwrap();

    let setting = "--config.//registry.example.test/:_authToken=placeholder-token";
    for (args, expected) in [
        (vec!["clean", "sentinel", setting], vec!["sentinel"]),
        (vec!["tasks", "sentinel", setting], vec!["sentinel"]),
        (
            vec![
                "deploy",
                setting,
                "--https-proxy=http://user:placeholder-token@proxy.example.test",
                "--dry-run",
            ],
            vec!["--dry-run"],
        ),
        // clap reads an option-shaped token as an option, not as a value.
        (
            vec![
                "deploy",
                "--node-linker",
                "--https-proxy=http://user:placeholder-token@proxy.example.test",
            ],
            vec!["--node-linker"],
        ),
    ] {
        let output = run(&workspace, &args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let forwarded: Vec<String> =
            serde_json::from_str(&fs::read_to_string(workspace.join("args.json")).unwrap())
                .unwrap();
        fs::remove_file(workspace.join("args.json")).unwrap();
        assert_eq!(forwarded, expected);
        let printed = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(!printed.contains("placeholder-token"), "{printed}");
    }

    drop(root);
}

#[test]
fn tasks_from_a_workspace_subdirectory_refuses_when_the_root_declares_the_script() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, "root-pkg", &serde_json::json!({ "tasks": "echo tasks-script" }));
    write_workspace_yaml(&workspace);
    let member = workspace.join("packages/a");
    fs::create_dir_all(&member).unwrap();
    write_manifest(&member, "a", &serde_json::json!({}));

    let output = run(&member, &["tasks", "status"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{output:?}");
    assert!(stderr.contains("ERR_PNPM_SCRIPT_OVERRIDE_IN_WORKSPACE_ROOT"), "{stderr}");

    drop(root);
}

#[test]
fn tasks_without_a_script_requires_a_known_subcommand() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, "tasks-project", &serde_json::json!({}));
    for (args, expected) in [
        (vec!["tasks"], "a tasks subcommand is required"),
        (vec!["tasks", "unknown"], "unrecognized tasks subcommand"),
    ] {
        let output = run(&workspace, &args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{output:?}");
        assert!(stderr.contains(expected), "{stderr}");
    }
    drop(root);
}

#[test]
fn pm_deploy_runs_the_builtin_when_a_deploy_script_exists() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    workspace_with_member_scripts(
        &workspace,
        &serde_json::json!({ "deploy": "echo deploy-script-executed" }),
    );

    let output = run(&workspace, &["pm", "deploy", "--filter", "a", "--dir", "packages/a"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "the built-in needs a target: {stdout}");
    assert!(!stdout.contains("deploy-script-executed"), "the script must not run: {stdout}");
    assert!(
        stderr.contains("ERR_PNPM_INVALID_DEPLOY_TARGET"),
        "the built-in must run and demand its target: {stderr}",
    );

    drop(root);
}

#[test]
fn deploy_from_a_workspace_subdirectory_refuses_when_the_root_declares_the_script() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(
        &workspace,
        "root-pkg",
        &serde_json::json!({ "deploy": "echo deploy-script-executed" }),
    );
    write_workspace_yaml(&workspace);
    let member = workspace.join("packages").join("a");
    fs::create_dir_all(&member).expect("create the workspace member");
    write_manifest(&member, "a", &serde_json::json!({}));

    let output = run(&workspace, &["--dir", "packages/a", "deploy"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "pnpm deploy should fail: {stderr}");
    assert!(stderr.contains("ERR_PNPM_SCRIPT_OVERRIDE_IN_WORKSPACE_ROOT"), "stderr={stderr}");

    drop(root);
}

/// `ci` is not one of the overridable commands, so the `clean` step it runs
/// before installing empties `node_modules` even in a project that declares
/// a `clean` script of its own.
#[test]
fn ci_cleans_node_modules_when_the_project_declares_a_clean_script() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, "ci-pkg", &serde_json::json!({ "clean": "echo clean-script-ran" }));
    let installed = workspace.join("node_modules").join("left-over");
    fs::create_dir_all(&installed).expect("seed node_modules");

    let output = run(&workspace, &["ci", "--offline"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!installed.exists(), "the built-in clean must empty node_modules: {stdout}");
    assert!(!stdout.contains("clean-script-ran"), "the clean script must not run: {stdout}");

    drop(root);
}

/// These tests drive `/bin/sh` scripts, so they are Unix-only. The rest of
/// the module covers the resolver on every platform.
#[cfg(unix)]
mod scripts {
    use super::{
        run,
        workspace_with_member_scripts,
    };
    use assert_cmd::cargo::CommandCargoExt;
    use command_extra::CommandExtra;
    use pnpm_testing_utils_registry::{
        bin::CommandTempCwd,
        command_env::CommandTestExt,
    };
    use std::process::Command;

    /// [pnpm/pnpm#14976](https://github.com/pnpm/pnpm/issues/14976)
    #[test]
    fn deploy_runs_the_deploy_script_when_present() {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        workspace_with_member_scripts(
            &workspace,
            &serde_json::json!({ "deploy": "echo deploy-script-executed" }),
        );

        let output = run(&workspace, &["--dir", "packages/a", "deploy"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "pnpm deploy should succeed:\n{stdout}\n{stderr}");
        assert!(
            stdout.contains("deploy-script-executed"),
            "the deploy script should replace the built-in: {stdout}",
        );
        // The run prints what `pnpm run deploy` prints, footer included.
        assert!(
            !stdout.contains("Done in") && !stderr.contains("Done in"),
            "the install-family footer belongs to the built-in:\n{stdout}\n{stderr}",
        );

        drop(root);
    }

    /// Each spelling looks up the script of its own name, like pnpm 11's
    /// redirect of the typed command.
    #[test]
    fn rebuild_and_rb_each_run_their_own_script() {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        workspace_with_member_scripts(
            &workspace,
            &serde_json::json!({
                "rebuild": "echo rebuild-script-ran",
                "rb": "echo rb-script-ran",
            }),
        );

        let output = run(&workspace, &["--dir", "packages/a", "rebuild"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "pnpm rebuild should succeed:\n{stdout}\n{stderr}");
        assert!(
            stdout.contains("rebuild-script-ran") && !stdout.contains("rb-script-ran"),
            "pnpm rebuild must run the rebuild script only: {stdout}",
        );

        let output = run(&workspace, &["--dir", "packages/a", "rb"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "pnpm rb should succeed:\n{stdout}\n{stderr}");
        assert!(
            stdout.contains("rb-script-ran") && !stdout.contains("rebuild-script-ran"),
            "pnpm rb must run the rb script only: {stdout}",
        );

        drop(root);
    }

    /// `HOME` and `PNPM_HOME` point into the temp dir, so a regression that
    /// reaches the built-in cannot self-install pnpm or edit the developer's
    /// shell rc files.
    #[test]
    fn setup_runs_the_setup_script_when_present() {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        workspace_with_member_scripts(
            &workspace,
            &serde_json::json!({ "setup": "echo setup-script-executed" }),
        );
        let mut command = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .without_ambient_pnpm_config()
            .with_current_dir(&workspace)
            .with_env("HOME", root.path())
            .with_env("PNPM_HOME", root.path().join("pnpm-home"))
            .with_args(["--dir", "packages/a", "setup"]);

        let output = command.output().expect("spawn pnpm");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "pnpm setup should succeed:\n{stdout}\n{stderr}");
        assert!(
            stdout.contains("setup-script-executed"),
            "the setup script should replace the built-in: {stdout}",
        );

        drop(root);
    }

    #[test]
    fn ci_with_ignore_scripts_skips_lifecycle_scripts_when_clean_script_is_present() {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        super::write_manifest(
            &workspace,
            "ci-pkg",
            &serde_json::json!({
                "clean": "echo clean-script-ran",
                "install": "echo project-install-script-ran",
            }),
        );
        std::fs::write(
            workspace.join("pnpm-lock.yaml"),
            "lockfileVersion: '13.0'\nsettings:\n  addMissingPeerTypes: true\n  autoDedupe: true\n  autoInstallPeers: true\n  dedupeInjectedDeps: true\n  excludeLinksFromLockfile: false\n  linkWorkspacePackages: false\nimporters:\n  .: {}\n",
        )
        .expect("write lockfile");

        for flag in ["--ignore-scripts", "--config.ignore-scripts=true"] {
            let output = run(&workspace, &["ci", flag]);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "pnpm ci {flag} should succeed:\n{stdout}\n{stderr}");
            assert!(
                !stdout.contains("clean-script-ran"),
                "the clean script must not run with {flag}: {stdout}",
            );
            assert!(
                !stdout.contains("project-install-script-ran"),
                "the install lifecycle script must not run with {flag}: {stdout}",
            );
        }

        let output = run(&workspace, &["ci"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "pnpm ci should succeed:\n{stdout}\n{stderr}");
        assert!(
            !stdout.contains("clean-script-ran"),
            "the clean script must not run without ignore-scripts: {stdout}",
        );
        assert!(
            stdout.contains("project-install-script-ran"),
            "the install lifecycle script should run without ignore-scripts: {stdout}",
        );

        drop(root);
    }
}
