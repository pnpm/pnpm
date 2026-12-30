use crate::_utils;

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
    diagnostics::assert_diagnostic_contains,
};
use serde_json::Value;
use std::{
    fs,
    process::Command,
};

fn write_project(workspace: &std::path::Path, relative_dir: &str, name: &str) {
    let project_dir = workspace.join(relative_dir);
    fs::create_dir_all(&project_dir).expect("create project directory");
    fs::write(
        project_dir.join("package.json"),
        serde_json::json!({ "name": name, "version": "1.0.0" }).to_string(),
    )
    .expect("write project manifest");
}

fn run_peers(workspace: &std::path::Path, args: &[&str]) -> Value {
    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .with_args(args)
        .output()
        .expect("run pnpm peers");
    assert!(output.status.success(), "peers should succeed: {output:?}");
    serde_json::from_slice(&output.stdout).expect("parse peers JSON")
}

#[test]
fn peers_is_recursive_by_default_and_honors_filters() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "version": "1.0.0" }"#)
        .expect("write root manifest");
    write_project(&workspace, "packages/app-a", "app-a");
    write_project(&workspace, "packages/app-b", "app-b");
    fs::write(
        workspace.join("pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\nimporters:\n  .: {}\n  packages/app-a: {}\n  packages/app-b: {}\n",
    )
    .expect("write lockfile");

    let all = run_peers(&workspace, &["peers", "--lockfile-only", "--json"]);
    assert_eq!(all.as_object().map(serde_json::Map::len), Some(3));

    let filtered =
        run_peers(&workspace, &["--filter", "app-a", "peers", "--lockfile-only", "--json"]);
    let filtered = filtered.as_object().expect("filtered peer issues object");
    assert_eq!(filtered.len(), 1);
    assert!(filtered.contains_key("packages/app-a"));

    drop(root);
}

#[test]
fn recursive_peers_uses_the_active_dedicated_lockfile() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nsharedWorkspaceLockfile: false\n",
    )
    .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "version": "1.0.0" }"#)
        .expect("write root manifest");
    write_project(&workspace, "packages/app", "app");
    let app = workspace.join("packages/app");
    fs::write(app.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\nimporters:\n  .: {}\n")
        .expect("write dedicated lockfile");

    let issues = run_peers(&app, &["peers", "--lockfile-only", "--json"]);
    let issues = issues.as_object().expect("peer issues object");
    assert_eq!(issues.len(), 1);
    assert!(issues.contains_key("."));

    drop(root);
}

/// `pnpm peers check` is the documented spelling (pnpm's own dedupe output
/// tells users to run it) so it must behave like the bare command.
#[test]
fn peers_accepts_the_check_subcommand() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "version": "1.0.0" }"#)
        .expect("write root manifest");
    fs::write(workspace.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\nimporters:\n  .: {}\n")
        .expect("write lockfile");

    let bare = run_peers(&workspace, &["peers", "--lockfile-only", "--json"]);
    let checked = run_peers(&workspace, &["peers", "check", "--lockfile-only", "--json"]);
    assert_eq!(bare, checked);

    drop(root);
}

#[test]
fn peers_rejects_an_unknown_subcommand() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "version": "1.0.0" }"#)
        .expect("write root manifest");

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["peers", "list"])
        .output()
        .expect("run pnpm peers list");

    assert_eq!(output.status.code(), Some(1), "an unknown subcommand must exit 1: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(stdout.contains("Usage: pnpm peers"), "the help must be printed; got:\n{stdout}");

    drop(root);
}

/// A resolving install reports what its resolution turned up, matching
/// pnpm: one line naming `pnpm peers check`, and the install still
/// succeeds.
#[test]
fn a_resolving_install_warns_about_peer_dependency_issues() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_conflict_manifest(&workspace, "peer-conflict");

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(output.status.success(), "install must succeed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(
        stdout.contains(
            r#"✗ 1 peer dependency has issues: @pnpm.e2e/foo (see "pnpm peers check")"#
        ),
        "stdout:\n{stdout}",
    );

    drop((root, mock_instance));
}

/// `--lockfile-only` finishes through its own completion path, which
/// has to carry the resolver's peer-issue candidates just like the
/// materializing one.
#[test]
fn a_lockfile_only_install_warns_about_peer_dependency_issues() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_conflict_manifest(&workspace, "peer-conflict");

    let output = pacquet
        .with_args(["install", "--lockfile-only"])
        .output()
        .expect("run pnpm install --lockfile-only");
    assert!(output.status.success(), "lockfile-only install must succeed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(stdout.contains(PEERS_CHECK_HINT), "stdout:\n{stdout}");
    assert!(workspace.join("pnpm-lock.yaml").exists(), "the lockfile must be written");
    assert!(
        !workspace.join("node_modules").exists(),
        "lockfile-only install must not materialize node_modules",
    );

    drop((root, mock_instance));
}

fn installed_foo_version(workspace: &std::path::Path) -> String {
    let manifest = fs::read_to_string(workspace.join("node_modules/@pnpm.e2e/foo/package.json"))
        .expect("read the installed foo manifest");
    let manifest: serde_json::Value = serde_json::from_str(&manifest).expect("parse it");
    manifest["version"]
        .as_str()
        .expect("foo has a version")
        .to_string()
}

/// `strictPeerDependencies` turns the same verdict into
/// `ERR_PNPM_PEER_DEP_ISSUES`. pnpm fails after `node_modules` is linked,
/// so the user can inspect it, but records nothing. A retry resolves and
/// fails again.
#[test]
fn strict_peer_dependencies_fails_a_resolving_install() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_conflict_manifest(&workspace, "peer-conflict");
    fs::write(workspace.join("pnpm-workspace.yaml"), "strictPeerDependencies: true\n")
        .expect("write workspace manifest");

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(!output.status.success(), "install must fail: {output:?}");
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(
        stderr.contains("[ERR_PNPM_PEER_DEP_ISSUES] Unmet peer dependencies"),
        "stderr:\n{stderr}",
    );
    assert!(stderr.contains("unmet peer @pnpm.e2e/foo"), "stderr:\n{stderr}");
    assert!(stderr.contains("strictPeerDependencies: false"), "stderr:\n{stderr}");
    assert!(!stderr.contains("autoInstallPeers: true"), "stderr:\n{stderr}");
    assert!(workspace.join("node_modules").exists(), "the install must still have materialized");
    assert!(!workspace.join("pnpm-lock.yaml").exists(), "the rejected graph must not be saved");
    let modules_yaml = fs::read_to_string(workspace.join("node_modules/.modules.yaml"))
        .expect("read .modules.yaml");
    let modules: Value = serde_json::from_str(&modules_yaml).expect("parse .modules.yaml");
    assert_eq!(
        modules["rejectedByStrictPeers"],
        Value::Bool(true),
        "the linked tree must be marked as rejected:\n{modules_yaml}",
    );

    let retry = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .without_ambient_pnpm_config()
        .with_arg("install")
        .output()
        .expect("re-run pnpm install");
    assert!(!retry.status.success(), "the retry must fail too: {retry:?}");
    assert!(!workspace.join("pnpm-lock.yaml").exists(), "the retry must not save it either");

    drop((root, mock_instance));
}

/// A strict install that fails over peers links `node_modules` but leaves
/// the lockfile as it was. Saving the rejected graph would let every later
/// install, frozen or not, pass on it. The current lockfile records the
/// linked tree, and the workspace state that vouched for the previous tree
/// is dropped, so a later install relinks.
#[test]
fn strict_peer_dependencies_saves_no_lockfile_for_a_rejected_graph() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("pnpm-workspace.yaml"), "strictPeerDependencies: true\n")
        .expect("write workspace manifest");
    let write_manifest = |foo_version: &str| {
        fs::write(
            workspace.join("package.json"),
            serde_json::json!({
                "name": "peer-conflict",
                "version": "1.0.0",
                "dependencies": {
                    "@pnpm.e2e/has-foo100-peer": "1.0.0",
                    "@pnpm.e2e/foo": foo_version,
                },
            })
            .to_string(),
        )
        .expect("write package.json");
    };
    let install = |args: &[&str]| {
        Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&workspace)
            .without_ambient_pnpm_config()
            .with_args(args)
            .output()
            .expect("run pnpm install")
    };

    write_manifest("100.0.0");
    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(output.status.success(), "a satisfied install must succeed: {output:?}");
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let satisfied_lockfile = fs::read_to_string(&lockfile_path).expect("read the lockfile");

    write_manifest("2.0.0");
    for args in [&["install"][..], &["install"], &["install", "--lockfile-only"]] {
        let output = install(args);
        assert!(!output.status.success(), "`pnpm {args:?}` must fail: {output:?}");
        let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
        assert!(stderr.contains("[ERR_PNPM_PEER_DEP_ISSUES]"), "stderr:\n{stderr}");
        assert_eq!(
            fs::read_to_string(&lockfile_path).expect("read the lockfile"),
            satisfied_lockfile,
            "`pnpm {args:?}` must leave the lockfile as it was",
        );
        assert!(
            !workspace.join("node_modules/.pnpm-workspace-state-v1.json").exists(),
            "`pnpm {args:?}` must drop the workspace state",
        );
    }
    assert_eq!(installed_foo_version(&workspace), "2.0.0", "the rejected graph is still linked");
    let current_lockfile = fs::read_to_string(workspace.join("node_modules/.pnpm/lock.yaml"))
        .expect("the current lockfile records the linked tree");
    assert!(current_lockfile.contains("foo@2.0.0"), "current lockfile:\n{current_lockfile}");
    let output = install(&["install", "--frozen-lockfile"]);
    assert!(!output.status.success(), "a frozen install must fail: {output:?}");

    // Without `pnpm-lock.yaml`, the rejected tree must not stand in for it,
    // even once `.modules.yaml`, which marks it rejected, is gone too.
    fs::remove_file(&lockfile_path).expect("delete the lockfile");
    let output = install(&["install"]);
    assert!(!output.status.success(), "an install without a lockfile must fail: {output:?}");
    assert!(!lockfile_path.exists(), "it must not save the rejected graph either");
    fs::remove_file(workspace.join("node_modules/.modules.yaml")).expect("delete .modules.yaml");
    let output = install(&["install"]);
    assert!(!output.status.success(), "an install without `.modules.yaml` must fail: {output:?}");
    assert!(!lockfile_path.exists(), "it must not save the rejected graph either");

    write_manifest("100.0.0");
    let output = install(&["install"]);
    assert!(output.status.success(), "the satisfied manifest must install again: {output:?}");
    assert_eq!(
        installed_foo_version(&workspace),
        "100.0.0",
        "the next install must relink what the rejected one left",
    );

    drop((root, mock_instance));
}

/// The gap tracked as pnpm/pnpm#14098, kept deliberately: peer issues
/// are a byproduct of resolution, so an install that skips resolution
/// reports nothing and `pnpm peers check` is what answers for the tree.
/// Both stacks behave this way.
#[test]
fn an_up_to_date_install_does_not_recheck_peers() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_conflict_manifest(&workspace, "peer-conflict");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .without_ambient_pnpm_config()
        .with_arg("install")
        .output()
        .expect("re-run pnpm install");
    assert!(output.status.success(), "the repeat install must succeed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(!stdout.contains(PEERS_CHECK_HINT), "stdout:\n{stdout}");

    let peers = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .without_ambient_pnpm_config()
        .with_args(["peers", "check"])
        .output()
        .expect("run pnpm peers check");
    assert_eq!(peers.status.code(), Some(1), "peers check still reports them: {peers:?}");

    drop((root, mock_instance));
}

/// `peerDependencyRules` are applied before the verdict, so a rule that
/// covers every issue leaves the install with nothing to report, and
/// nothing to fail over under `strictPeerDependencies`.
#[test]
fn peer_dependency_rules_settle_the_install_verdict() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_conflict_manifest(&workspace, "peer-conflict");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "strictPeerDependencies: true\npeerDependencyRules:\n  allowAny:\n    - '@pnpm.e2e/foo'\n",
    )
    .expect("write workspace manifest");

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(output.status.success(), "install must succeed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(!stdout.contains(PEERS_CHECK_HINT), "stdout:\n{stdout}");

    drop((root, mock_instance));
}

/// How the checks footer's peer issues line ends, whichever peers it names.
const PEERS_CHECK_HINT: &str = r#"(see "pnpm peers check")"#;

/// `@pnpm.e2e/has-foo100-peer` wants `@pnpm.e2e/foo@100.0.0`; pinning
/// `2.0.0` alongside it makes that peer resolvable but unsatisfying, a
/// bad peer rather than a missing one.
fn write_peer_conflict_manifest(project_dir: &std::path::Path, name: &str) {
    fs::create_dir_all(project_dir).expect("create the project directory");
    fs::write(
        project_dir.join("package.json"),
        serde_json::json!({
            "name": name,
            "version": "1.0.0",
            "dependencies": {
                "@pnpm.e2e/has-foo100-peer": "1.0.0",
                "@pnpm.e2e/foo": "2.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
}

/// A workspace project's own `peerDependencies` are checked against the
/// dependencies of the projects that link to it. Peer resolution never
/// sees them, a `link:` node's peers belong to the linked importer,
/// so the consuming importer reaches the report by a route of its own.
fn write_linked_peer_workspace(workspace: &std::path::Path) {
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "version": "1.0.0" }"#)
        .expect("write root manifest");
    let lib = workspace.join("packages/lib");
    fs::create_dir_all(&lib).expect("create the linked project");
    fs::write(
        lib.join("package.json"),
        serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "peerDependencies": { "@pnpm.e2e/foo": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write the linked manifest");
    let app = workspace.join("packages/app");
    fs::create_dir_all(&app).expect("create the consuming project");
    fs::write(
        app.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "lib": "workspace:*", "@pnpm.e2e/foo": "2.0.0" },
        })
        .to_string(),
    )
    .expect("write the consuming manifest");
}

#[test]
fn a_linked_workspace_packages_unmet_peer_is_warned_about() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_linked_peer_workspace(&workspace);

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(output.status.success(), "install must succeed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(stdout.contains(PEERS_CHECK_HINT), "stdout:\n{stdout}");

    drop((root, mock_instance));
}

#[test]
fn strict_peer_dependencies_fails_on_a_linked_workspace_packages_unmet_peer() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_linked_peer_workspace(&workspace);
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nstrictPeerDependencies: true\n",
    )
    .expect("rewrite workspace manifest");

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(!output.status.success(), "install must fail: {output:?}");
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(
        stderr.contains("[ERR_PNPM_PEER_DEP_ISSUES] Unmet peer dependencies"),
        "stderr:\n{stderr}",
    );
    assert!(stderr.contains("unmet peer @pnpm.e2e/foo"), "stderr:\n{stderr}");

    drop((root, mock_instance));
}

/// A project with its own lockfile checks its peers against the linked
/// project's install, so it waits for that install before saving anything.
#[test]
fn strict_peer_dependencies_saves_no_dedicated_lockfile_for_a_rejected_graph() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_linked_peer_workspace(&workspace);
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nstrictPeerDependencies: true\nsharedWorkspaceLockfile: false\n",
    )
    .expect("rewrite workspace manifest");

    for attempt in ["install", "retry"] {
        let output = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&workspace)
            .without_ambient_pnpm_config()
            .with_args(["install", "--recursive"])
            .output()
            .expect("run pnpm install");
        assert!(!output.status.success(), "the {attempt} must fail: {output:?}");
        let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
        assert!(stderr.contains("[ERR_PNPM_PEER_DEP_ISSUES]"), "stderr:\n{stderr}");
        assert!(
            !workspace.join("packages/app/pnpm-lock.yaml").exists(),
            "the {attempt} must not save the rejected graph",
        );
    }

    drop((root, mock_instance));
}

/// A project script that fails after a rejected install has linked must
/// not leave the workspace state that vouches for the previous tree.
#[test]
fn strict_peer_dependencies_drops_the_workspace_state_when_a_script_fails() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("pnpm-workspace.yaml"), "strictPeerDependencies: true\n")
        .expect("write workspace manifest");
    let write_manifest = |foo_version: &str, scripts: serde_json::Value| {
        fs::write(
            workspace.join("package.json"),
            serde_json::json!({
                "name": "peer-conflict",
                "version": "1.0.0",
                "scripts": scripts,
                "dependencies": {
                    "@pnpm.e2e/has-foo100-peer": "1.0.0",
                    "@pnpm.e2e/foo": foo_version,
                },
            })
            .to_string(),
        )
        .expect("write package.json");
    };
    write_manifest("100.0.0", serde_json::json!({}));
    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(output.status.success(), "a satisfied install must succeed: {output:?}");
    let state_path = workspace.join("node_modules/.pnpm-workspace-state-v1.json");
    assert!(state_path.exists(), "the satisfied install records the workspace state");

    write_manifest("2.0.0", serde_json::json!({ "postinstall": "exit 1" }));
    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .without_ambient_pnpm_config()
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(!output.status.success(), "the install must fail: {output:?}");
    assert!(!state_path.exists(), "the failing script must not keep the old workspace state");

    write_manifest("100.0.0", serde_json::json!({}));
    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .without_ambient_pnpm_config()
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(output.status.success(), "the satisfied manifest must install again: {output:?}");
    assert_eq!(installed_foo_version(&workspace), "100.0.0", "the retry must relink foo");

    drop((root, mock_instance));
}

/// A linked project whose install fails leaves the dependent project's
/// peers unchecked, so the dependent saves no lockfile either.
#[test]
fn strict_peer_dependencies_saves_no_unchecked_dedicated_lockfile() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_linked_peer_workspace(&workspace);
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nstrictPeerDependencies: true\nsharedWorkspaceLockfile: false\n",
    )
    .expect("rewrite workspace manifest");
    fs::write(
        workspace.join("packages/lib/package.json"),
        serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "scripts": { "postinstall": "exit 1" },
            "peerDependencies": { "@pnpm.e2e/foo": "100.0.0" },
        })
        .to_string(),
    )
    .expect("give the linked project a failing script");

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .without_ambient_pnpm_config()
        .with_args(["install", "--recursive"])
        .output()
        .expect("run pnpm install");
    assert!(!output.status.success(), "the install must fail: {output:?}");
    assert!(
        !workspace.join("packages/app/pnpm-lock.yaml").exists(),
        "the unchecked graph must not be saved",
    );

    drop((root, mock_instance));
}

/// A filtered install that leaves a rejected project alone keeps it marked
/// as rejected, so a later full install still checks its peers.
#[test]
fn strict_peer_dependencies_keeps_the_rejection_through_a_filtered_install() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nstrictPeerDependencies: true\nlockfile: false\n",
    )
    .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "version": "1.0.0" }"#)
        .expect("write root manifest");
    for (name, dependencies) in [
        (
            "app",
            serde_json::json!({ "@pnpm.e2e/has-foo100-peer": "1.0.0", "@pnpm.e2e/foo": "2.0.0" }),
        ),
        ("other", serde_json::json!({ "@pnpm.e2e/foo": "100.0.0" })),
    ] {
        let dir = workspace.join("packages").join(name);
        fs::create_dir_all(&dir).expect("create project");
        fs::write(
            dir.join("package.json"),
            serde_json::json!({ "name": name, "version": "1.0.0", "dependencies": dependencies })
                .to_string(),
        )
        .expect("write project manifest");
    }
    let install = |args: &[&str]| {
        Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&workspace)
            .without_ambient_pnpm_config()
            .with_args(args)
            .output()
            .expect("run pnpm install")
    };

    let output = install(&["install"]);
    assert!(!output.status.success(), "the full install must fail: {output:?}");
    let output = install(&["install", "--filter", "other"]);
    assert!(output.status.success(), "the filtered install must succeed: {output:?}");
    assert!(
        !workspace.join("node_modules/.pnpm-workspace-state-v1.json").exists(),
        "the filtered install must not vouch for the rejected tree",
    );
    let output = install(&["install"]);
    assert!(!output.status.success(), "the next full install must fail too: {output:?}");

    drop((root, mock_instance));
}

/// pnpm/pnpm#15351
#[test]
fn peers_check_names_the_project_of_each_issue() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nautoInstallPeers: false\n",
    )
    .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "version": "1.0.0" }"#)
        .expect("write root manifest");
    write_linked_chain_project(
        &workspace,
        "lib",
        serde_json::json!({ "peerDependencies": { "@pnpm.e2e/foo": "100.0.0" } }),
    );
    for app in ["app-a", "app-b"] {
        write_linked_chain_project(
            &workspace,
            app,
            serde_json::json!({ "dependencies": { "lib": "workspace:*" } }),
        );
    }

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["peers", "check", "--lockfile-only"])
        .output()
        .expect("run pnpm peers check");
    assert_eq!(output.status.code(), Some(1), "the lib's peer is missing: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    let project_report = |project: &str| {
        format!(
            "{project}\n  ✕ missing peer @pnpm.e2e/foo\n    Wanted:\n      100.0.0:\n        lib@1.0.0\n",
        )
    };
    for project in ["packages/app-a", "packages/app-b"] {
        assert!(stdout.contains(&project_report(project)), "stdout:\n{stdout}");
    }

    drop((root, mock_instance));
}

/// The walk stops at each `link:` edge. A linked workspace package's own
/// linked dependencies are its obligation, and it is an importer of the same
/// lockfile, so its own report covers them. Following the edge instead would
/// re-traverse every shared workspace package once per importer that reaches
/// it, which is quadratic in a workspace whose projects depend on each other.
#[test]
fn a_transitively_linked_packages_peer_is_reported_only_under_its_own_consumer() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "version": "1.0.0" }"#)
        .expect("write root manifest");
    write_linked_chain_project(
        &workspace,
        "leaf",
        serde_json::json!({ "peerDependencies": { "@pnpm.e2e/foo": "100.0.0" } }),
    );
    write_linked_chain_project(
        &workspace,
        "mid",
        serde_json::json!({ "dependencies": { "leaf": "workspace:*", "@pnpm.e2e/foo": "2.0.0" } }),
    );
    write_linked_chain_project(
        &workspace,
        "app",
        serde_json::json!({ "dependencies": { "mid": "workspace:*" } }),
    );

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["peers", "check", "--lockfile-only", "--json"])
        .output()
        .expect("inspect the linked chain's peers");
    assert_eq!(output.status.code(), Some(1), "the leaf's peer is unmet: {output:?}");
    let issues: Value = serde_json::from_slice(&output.stdout).expect("parse peers JSON");

    dbg!(&issues);
    assert_eq!(issues["packages/mid"]["bad"]["@pnpm.e2e/foo"][0]["foundVersion"], "2.0.0");
    assert_eq!(issues["packages/app"]["bad"], serde_json::json!({}));
    assert_eq!(issues["packages/app"]["missing"], serde_json::json!({}));

    drop((root, mock_instance));
}

/// One project of the `app` -> `mid` -> `leaf` chain, named after its
/// directory, with `extra` merged over the shared name and version.
pub(super) fn write_linked_chain_project(workspace: &std::path::Path, name: &str, extra: Value) {
    let project_dir = workspace.join("packages").join(name);
    fs::create_dir_all(&project_dir).expect("create the chained project directory");
    let mut manifest = serde_json::json!({ "name": name, "version": "1.0.0" });
    let extra = match extra {
        Value::Object(extra) => extra,
        other => panic!("the extra manifest fields must be an object, got {other}"),
    };
    manifest
        .as_object_mut()
        .expect("package manifest is an object")
        .extend(extra);
    fs::write(project_dir.join("package.json"), manifest.to_string())
        .expect("write the chained project manifest");
}

#[test]
fn a_partial_upper_bound_peer_range_covers_the_omitted_component() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nstrictPeerDependencies: true\n",
    )
    .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "private": true }"#)
        .expect("write root manifest");

    let lib = workspace.join("packages/lib");
    fs::create_dir_all(&lib).expect("create the linked project");
    fs::write(
        lib.join("package.json"),
        serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "peerDependencies": { "@pnpm.e2e/foo": ">=1 <=2" },
        })
        .to_string(),
    )
    .expect("write the linked manifest");

    let app = workspace.join("packages/app");
    fs::create_dir_all(&app).expect("create the consuming project");
    fs::write(
        app.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "lib": "workspace:*", "@pnpm.e2e/foo": "2.0.0" },
        })
        .to_string(),
    )
    .expect("write the consuming manifest");

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    drop((root, mock_instance));
}

#[test]
fn auto_installed_peer_of_linked_workspace_package_is_not_reported_missing() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nstrictPeerDependencies: true\nautoInstallPeers: true\n",
    )
    .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "private": true }"#)
        .expect("write root manifest");

    let lib = workspace.join("packages/lib");
    fs::create_dir_all(&lib).expect("create the linked project");
    fs::write(
        lib.join("package.json"),
        serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "peerDependencies": { "@pnpm.e2e/foo": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write the linked manifest");

    let app = workspace.join("packages/app");
    fs::create_dir_all(&app).expect("create the consuming project");
    fs::write(
        app.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "lib": "workspace:*" },
        })
        .to_string(),
    )
    .expect("write the consuming manifest");

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile = _utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(_utils::importer_version(&lockfile, "packages/lib", "@pnpm.e2e/foo"), "1.0.0");
    let _ = run_peers(&workspace, &["peers", "check", "--lockfile-only", "--json"]);

    drop((root, mock_instance));
}

#[test]
fn auto_installed_workspace_peer_is_resolved_from_the_linked_importer() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/**\nstrictPeerDependencies: true\nautoInstallPeers: true\nlinkWorkspacePackages: true\n",
    )
    .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "private": true }"#)
        .expect("write root manifest");

    let peer = workspace.join("packages/peers/foo");
    fs::create_dir_all(&peer).expect("create the peer project");
    fs::write(peer.join("package.json"), r#"{ "name": "@pnpm.e2e/foo", "version": "1.0.0" }"#)
        .expect("write the peer manifest");

    let lib = workspace.join("packages/lib");
    fs::create_dir_all(&lib).expect("create the linked project");
    fs::write(
        lib.join("package.json"),
        serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "peerDependencies": { "@pnpm.e2e/foo": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write the linked manifest");

    let app = workspace.join("packages/apps/app");
    fs::create_dir_all(&app).expect("create the consuming project");
    fs::write(
        app.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "lib": "workspace:*" },
        })
        .to_string(),
    )
    .expect("write the consuming manifest");

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile = _utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(
        _utils::importer_version(&lockfile, "packages/lib", "@pnpm.e2e/foo"),
        "link:../peers/foo",
    );
    let _ = run_peers(&workspace, &["peers", "check", "--lockfile-only", "--json"]);

    drop((root, mock_instance));
}

#[test]
fn a_bare_workspace_shorthand_peer_range_is_met_by_the_linked_project() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nstrictPeerDependencies: true\n",
    )
    .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "version": "1.0.0" }"#)
        .expect("write root manifest");

    let peer = workspace.join("packages/peer");
    fs::create_dir_all(&peer).expect("create the peer project");
    fs::write(peer.join("package.json"), r#"{ "name": "peer", "version": "2.0.0" }"#)
        .expect("write the peer manifest");

    let lib = workspace.join("packages/lib");
    fs::create_dir_all(&lib).expect("create the linked project");
    fs::write(
        lib.join("package.json"),
        serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "peerDependencies": { "peer": "workspace:^" },
        })
        .to_string(),
    )
    .expect("write the linked manifest");

    let app = workspace.join("packages/app");
    fs::create_dir_all(&app).expect("create the consuming project");
    fs::write(
        app.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "lib": "workspace:*", "peer": "workspace:*" },
        })
        .to_string(),
    )
    .expect("write the consuming manifest");

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let issues = run_peers(&workspace, &["peers", "check", "--lockfile-only", "--json"]);
    for (project, project_issues) in issues.as_object().expect("peer issues by project") {
        assert_eq!(project_issues["bad"], serde_json::json!({}), "{project}: {project_issues:#}");
        assert_eq!(
            project_issues["missing"],
            serde_json::json!({}),
            "{project}: {project_issues:#}",
        );
    }

    drop((root, mock_instance));
}

#[test]
fn incompatible_injected_auto_installed_peer_is_reported() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/**\nautoInstallPeers: true\ninjectWorkspacePackages: true\ndedupeInjectedDeps: false\n",
    )
    .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "private": true }"#)
        .expect("write root manifest");

    let peer = workspace.join("packages/peers/foo");
    fs::create_dir_all(&peer).expect("create the peer project");
    fs::write(peer.join("package.json"), r#"{ "name": "@pnpm.e2e/foo", "version": "1.0.0" }"#)
        .expect("write the peer manifest");

    let lib = workspace.join("packages/lib");
    fs::create_dir_all(&lib).expect("create the linked project");
    fs::write(
        lib.join("package.json"),
        serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "peerDependencies": { "@pnpm.e2e/foo": "workspace:*" },
        })
        .to_string(),
    )
    .expect("write the linked manifest");

    let app = workspace.join("packages/apps/app");
    fs::create_dir_all(&app).expect("create the consuming project");
    fs::write(
        app.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "lib": "link:../../lib" },
        })
        .to_string(),
    )
    .expect("write the consuming manifest");

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile = _utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let peer_version = _utils::importer_version(&lockfile, "packages/lib", "@pnpm.e2e/foo");
    assert!(
        peer_version.starts_with("file:"),
        "the auto-installed peer should be injected, got {peer_version}",
    );
    fs::write(
        lib.join("package.json"),
        serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "peerDependencies": { "@pnpm.e2e/foo": "2.0.0" },
        })
        .to_string(),
    )
    .expect("make the injected peer incompatible");

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["peers", "check", "--lockfile-only", "--json"])
        .output()
        .expect("inspect injected peers");
    assert_eq!(output.status.code(), Some(1), "the injected peer is incompatible: {output:?}");
    let issues: Value = serde_json::from_slice(&output.stdout).expect("parse peers JSON");
    assert_eq!(issues["packages/apps/app"]["bad"]["@pnpm.e2e/foo"][0]["foundVersion"], "1.0.0");

    drop((root, mock_instance));
}

#[test]
fn strict_peer_dependencies_rejects_a_shared_mismatch_in_both_projects() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nautoInstallPeers: false\nstrictPeerDependencies: true\n",
    )
    .expect("write workspace manifest");
    write_project(&workspace, ".", "root");
    for name in ["app-a", "app-b"] {
        write_peer_conflict_manifest(&workspace.join("packages").join(name), name);
    }

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run install");
    assert!(!output.status.success(), "the install must fail: {output:?}");
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(stderr.contains("ERR_PNPM_PEER_DEP_ISSUES"), "{stderr}");
    assert!(stderr.contains("packages/app-b"), "{stderr}");
    assert!(stderr.contains("packages/app-a"), "{stderr}");
    drop((root, mock_instance));
}

/// A `--filter`ed install acts only on the projects it selected, so its
/// verdict covers only those. The lockfile still holds the unselected
/// importers, and an unrelated project's unmet peer must not fail a run
/// that never touched it.
#[test]
fn a_filtered_install_only_reports_the_projects_it_installed() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "version": "1.0.0" }"#)
        .expect("write root manifest");
    write_peer_conflict_manifest(&workspace.join("packages/dirty"), "dirty");
    let clean = workspace.join("packages/clean");
    fs::create_dir_all(&clean).expect("create the clean project");
    let write_clean = |dependencies: Value| {
        fs::write(
            clean.join("package.json"),
            serde_json::json!({ "name": "clean", "version": "1.0.0", "dependencies": dependencies })
                .to_string(),
        )
        .expect("write the clean manifest");
    };
    write_clean(serde_json::json!({ "@pnpm.e2e/foo": "2.0.0" }));

    pacquet
        .with_arg("install")
        .assert()
        .success();

    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nstrictPeerDependencies: true\n",
    )
    .expect("rewrite workspace manifest");

    // Each run below has to actually resolve (an up-to-date lockfile
    // skips the report, which would pass both assertions for the wrong
    // reason) so every one is preceded by an edit to `clean`.
    let install_and_resolve = |args: &[&str], dependencies: Value| {
        write_clean(dependencies);
        Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&workspace)
            .without_ambient_pnpm_config()
            .with_args(args)
            .output()
            .expect("run pnpm install")
    };

    // The workspace really does hold a strict-failing peer issue: the
    // control that makes the filtered run below say something about
    // filtering rather than about peer reporting being broken.
    let unfiltered = install_and_resolve(
        &["install"],
        serde_json::json!({ "@pnpm.e2e/foo": "2.0.0", "@pnpm.e2e/bar": "100.0.0" }),
    );
    assert!(!unfiltered.status.success(), "the unfiltered install must fail: {unfiltered:?}");
    let stderr = String::from_utf8(unfiltered.stderr).expect("stderr is UTF-8");
    assert!(stderr.contains("[ERR_PNPM_PEER_DEP_ISSUES]"), "stderr:\n{stderr}");

    let filtered = install_and_resolve(
        &["--filter", "clean", "install"],
        serde_json::json!({
            "@pnpm.e2e/foo": "2.0.0",
            "@pnpm.e2e/bar": "100.0.0",
            "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
        }),
    );
    assert!(filtered.status.success(), "the filtered install must succeed: {filtered:?}");

    drop((root, mock_instance));
}

/// The peer name has to be scoped: the resolver only reads a value as a
/// directory path when it contains a separator, and it is that reading which
/// produces the dangling symlink this test guards against. An unscoped
/// `foo@1.0.0` fails the install through a different error and would pass
/// here whether or not the validation runs.
#[test]
fn invalid_peer_dependency_specification_fails_install() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "proj",
            "version": "1.0.0",
            "peerDependencies": { "@scope/foo": "@scope/foo@1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");

    assert!(
        !output.status.success(),
        "install should fail on an invalid peer specification: {output:?}",
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(
        stderr.contains("ERR_PNPM_INVALID_PEER_DEPENDENCY_SPECIFICATION"),
        "stderr should carry the error code:\n{stderr}",
    );
    assert_diagnostic_contains(
        &stderr,
        "The peerDependencies field named '@scope/foo' of package 'proj' has an invalid value: '@scope/foo@1.0.0'",
    );
    assert!(!workspace.join("node_modules").exists(), "nothing should have been linked");

    drop(root);
}

mod catalogs;
mod dedicated_lockfiles;
mod hooked_manifests;

mod named_registry;
mod workspace_root;

mod global;

/// `@pnpm.e2e/circular-iterator` and `@pnpm.e2e/circular-ext` depend on each
/// other, and the project reaches `circular-ext` only through that cycle.
/// `packageExtensions` gives it a peer.
fn write_peer_behind_cycle(workspace: &std::path::Path, settings: &str, dependencies: &Value) {
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "peer-behind-cycle",
            "version": "1.0.0",
            "dependencies": dependencies,
        })
        .to_string(),
    )
    .expect("write package.json");
    let workspace_manifest = workspace.join("pnpm-workspace.yaml");
    let registry_settings = fs::read_to_string(&workspace_manifest).unwrap_or_default();
    fs::write(
        workspace_manifest,
        format!(
            "{registry_settings}\nstrictPeerDependencies: true\n{settings}packageExtensions:\n  '@pnpm.e2e/circular-ext':\n    peerDependencies:\n      '@pnpm.e2e/foo': 100.0.0\n",
        ),
    )
    .expect("write workspace manifest");
}

#[test]
fn install_auto_installs_a_peer_reached_only_through_a_cycle() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_behind_cycle(
        &workspace,
        "",
        &serde_json::json!({ "@pnpm.e2e/circular-iterator": "2.0.1" }),
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).expect("read the lockfile");
    assert!(
        lockfile.contains("'@pnpm.e2e/circular-ext@0.10.31(@pnpm.e2e/foo@100.0.0)'"),
        "lockfile:\n{lockfile}",
    );

    let pnpm = |args: &[&str]| {
        Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&workspace)
            .without_ambient_pnpm_config()
            .with_args(args)
            .assert()
            .success();
    };
    pnpm(&["peers", "check"]);
    pnpm(&["add", "@pnpm.e2e/bar@100.0.0"]);
    pnpm(&["remove", "@pnpm.e2e/bar"]);
    assert_eq!(
        fs::read_to_string(&lockfile_path).expect("read the lockfile"),
        lockfile,
        "resolving again must keep the peer",
    );

    drop((root, mock_instance));
}

#[test]
fn strict_peer_dependencies_fails_over_a_peer_reached_only_through_a_cycle() {
    for (settings, dependencies, issue) in [
        (
            "autoInstallPeers: false\n",
            serde_json::json!({ "@pnpm.e2e/circular-iterator": "2.0.1" }),
            "missing peer @pnpm.e2e/foo",
        ),
        (
            "",
            serde_json::json!({
                "@pnpm.e2e/circular-iterator": "2.0.1",
                "@pnpm.e2e/foo": "2.0.0",
            }),
            "unmet peer @pnpm.e2e/foo",
        ),
    ] {
        let CommandTempCwd {
            pacquet,
            root,
            workspace,
            npmrc_info,
            ..
        } = CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;
        write_peer_behind_cycle(&workspace, settings, &dependencies);

        let output = pacquet
            .with_arg("install")
            .output()
            .expect("run pnpm install");
        assert!(!output.status.success(), "install must fail: {output:?}");
        let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
        assert!(stderr.contains(issue), "stderr:\n{stderr}");

        drop((root, mock_instance));
    }
}
