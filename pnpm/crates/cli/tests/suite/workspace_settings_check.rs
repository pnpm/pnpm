//! Reporting of `pnpm-workspace.yaml` keys that set nothing, the `tasks`
//! entries' own fields included: unrecognized settings warn, harden into an
//! error when the running pnpm is the version the project pins, and stay off
//! `pnpm config get <key>` entirely.

use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
    diagnostics::assert_diagnostic_contains as assert_contains,
};
use std::{
    fs,
    path::Path,
    process::{
        Command,
        Output,
    },
};

#[test]
fn an_unrecognized_workspace_setting_warns_without_a_pin() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_plain_manifest(&workspace);
    write_workspace_yaml(&workspace, "minimumReleaseAg: 100\npackages:\n  - .\n");

    let output = run(pacquet, root.path(), &["install", "--lockfile-only"]);

    assert_success(&output);
    assert_contains(
        &stderr(&output),
        r#"[WARN] The following settings in pnpm-workspace.yaml are not recognized by this version of pnpm and were ignored: "minimumReleaseAg" (did you mean "minimumReleaseAge"?)."#,
    );
}

/// A deprecated setting still applies, so it warns even when the running
/// pnpm is the version the project pins, which makes an unrecognized key fail.
#[test]
fn a_deprecated_setting_warns_when_the_running_pnpm_is_the_pinned_version() {
    let CommandTempCwd { pacquet, root, workspace, .. } = init_with_running_pin();
    write_workspace_yaml(&workspace, "shamefullyHoist: true\npackages:\n  - .\n");

    let output =
        run(pacquet, root.path(), &["install", "--lockfile-only", "--config.pm-on-fail=error"]);

    assert_success(&output);
    assert_contains(
        &stderr(&output),
        r#"[WARN] The following settings in pnpm-workspace.yaml are deprecated: "shamefullyHoist" (set "hoist.public" in the "nodeLinker" object to ['*'] for true or [] for false)."#,
    );
}

#[test]
fn hoisted_linker_warns_to_remove_shamefully_hoist() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_plain_manifest(&workspace);
    write_workspace_yaml(
        &workspace,
        "nodeLinker: hoisted\nshamefullyHoist: true\npackages:\n  - .\n",
    );

    let output = run(pacquet, root.path(), &["install", "--lockfile-only"]);

    assert_success(&output);
    assert_contains(
        &stderr(&output),
        r#""shamefullyHoist" (remove it if you only use the current linker)"#,
    );
}

#[test]
fn a_removed_pnpm_v12_setting_warns_without_a_pin() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_plain_manifest(&workspace);
    write_workspace_yaml(&workspace, "projectScopedOptionalPeers: true\npackages:\n  - .\n");

    let output = run(pacquet, root.path(), &["install", "--lockfile-only"]);

    assert_success(&output);
    assert_contains(
        &stderr(&output),
        r#"[WARN] The following settings in pnpm-workspace.yaml are not recognized by this version of pnpm and were ignored: "projectScopedOptionalPeers" (a pnpm v12 setting)."#,
    );
}

#[test]
fn an_unrecognized_workspace_setting_fails_when_the_running_pnpm_is_the_pinned_version() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info: _registry,
        ..
    } = init_with_running_pin();
    write_workspace_yaml(&workspace, "minimumReleaseAg: 100\npackages:\n  - .\n");

    let output =
        run(pacquet, root.path(), &["install", "--lockfile-only", "--config.pm-on-fail=error"]);

    assert_failure(&output);
    let stderr = stderr(&output);
    assert_contains(&stderr, "ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS");
    assert_contains(
        &stderr,
        r#"The following settings in pnpm-workspace.yaml are not recognized by this version of pnpm: "minimumReleaseAg" (did you mean "minimumReleaseAge"?)."#,
    );
}

#[test]
fn scripts_prepend_node_path_is_rejected_under_a_satisfied_pin() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info: _registry,
        ..
    } = init_with_running_pin();
    write_workspace_yaml(&workspace, "scriptsPrependNodePath: true\npackages:\n  - .\n");

    let output =
        run(pacquet, root.path(), &["install", "--lockfile-only", "--config.pm-on-fail=error"]);

    assert_failure(&output);
    let stderr = stderr(&output);
    assert_contains(&stderr, "ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS");
    assert_contains(&stderr, r#""scriptsPrependNodePath""#);
}

/// A setting pnpm 13 no longer recognizes is rejected under a satisfied pin,
/// and the error names what to use instead.
#[test]
fn a_removed_setting_is_rejected_with_its_replacement_under_a_satisfied_pin() {
    for (yaml, reported) in [
        ("auditLevel: high\n", r#""auditLevel" (a pnpm v12 setting, use "audit.level")"#),
        (
            "dedupePeerDependents: true\n",
            r#""dedupePeerDependents" (a pnpm v12 setting, remove it)"#,
        ),
        (
            "catalogPrune: true\n",
            r#""catalogPrune" (a pnpm v12 setting, set "unused: prune" in each catalog to prune, with the catalog's packages under "entries")"#,
        ),
        (
            "enableGlobalVirtualStore: false\n",
            r#""enableGlobalVirtualStore" (a pnpm v12 setting, use "virtualStoreType")"#,
        ),
        (
            "nodePackageMapType: loose\n",
            r#""nodePackageMapType" (a pnpm v12 setting, use "nodePackageMap.type")"#,
        ),
        (
            "peerDependencyRules:\n  ignoreMissing:\n    - react\n",
            r#""peerDependencyRules" (a pnpm v12 setting, use "overrides" with ":peer")"#,
        ),
        (
            "recursiveInstall: false\n",
            r#""recursiveInstall" (a pnpm v12 setting, remove it, and pass --filter "{.}..." or --no-recursive if it was false)"#,
        ),
        (
            "registrySupportsTimeField: true\n",
            r#""registrySupportsTimeField" (a pnpm v12 setting, use "supportsTimeField" in "registries")"#,
        ),
        (
            "sideEffectsCacheReadonly: true\n",
            r#""sideEffectsCacheReadonly" (a pnpm v12 setting, remove it, and set "sideEffectsCache.write: false" if it is true)"#,
        ),
        (
            "onlyBuiltDependencies:\n  - esbuild\n",
            r#""onlyBuiltDependencies" (a pnpm v10 setting, use "allowBuilds")"#,
        ),
        ("unsafePerm: true\n", r#""unsafePerm" (a pnpm v12 setting, remove it)"#),
        ("useBetaCli: true\n", r#""useBetaCli" (a pnpm v12 setting, remove it)"#),
        (
            "warnUnusedOverrides: false\n",
            r#""warnUnusedOverrides" (a pnpm v12 setting, use "overrides.unused" ("warn" for true, "ignore" for false) and move the selectors under "overrides.rules")"#,
        ),
    ] {
        let CommandTempCwd {
            pacquet,
            root,
            workspace,
            npmrc_info: _registry,
            ..
        } = init_with_running_pin();
        write_workspace_yaml(&workspace, &format!("{yaml}packages:\n  - .\n"));

        let output =
            run(pacquet, root.path(), &["install", "--lockfile-only", "--config.pm-on-fail=error"]);

        assert_failure(&output);
        let stderr = stderr(&output);
        assert_contains(&stderr, "ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS");
        assert_contains(&stderr, reported);
    }
}

#[test]
fn an_unrecognized_task_setting_warns_without_a_pin() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_plain_manifest(&workspace);
    write_workspace_yaml(&workspace, "packages:\n  - .\ntasks:\n  build:\n    laterSetting: 1\n");

    let output = run(pacquet, root.path(), &["install", "--lockfile-only"]);

    assert_success(&output);
    assert_contains(
        &stderr(&output),
        r#"[WARN] The following task settings in pnpm-workspace.yaml are not recognized by this version of pnpm and were ignored: "tasks['build'].laterSetting"."#,
    );
}

/// The pin is resolved after the configuration loads, so a task setting only
/// the pinned pnpm reads must not stop this pnpm from switching to it: the
/// version that answers is the pinned one, not this one.
#[test]
fn an_unrecognized_task_setting_does_not_stop_the_switch_to_the_pinned_version() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"packageManager":"pnpm@9.3.0"}"#)
        .expect("write package.json");
    write_workspace_yaml(&workspace, "packages:\n  - .\ntasks:\n  build:\n    laterSetting: 1\n");
    let pacquet = pacquet.with_env("PNPM_CONFIG_REGISTRY", mock_instance.url());

    let output = run(pacquet, root.path(), &["--version"]);

    assert_success(&output);
    assert_eq!(stdout(&output), "9.3.0\n");
    // The pinned pnpm reads the file for itself, so the one handing over says
    // nothing about a setting it does not understand.
    let stderr = stderr(&output);
    assert!(!stderr.contains("not recognized"), "the switching pnpm should stay quiet: {stderr}");

    drop((root, mock_instance));
}

/// No setting may keep a project from the pnpm it pins: the pinned version
/// reads the configuration itself, and may understand what this one rejects.
/// Here every source this pnpm reads is unusable to it.
#[test]
fn unreadable_configuration_does_not_stop_the_switch_to_the_pinned_version() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"packageManager":"pnpm@9.3.0"}"#)
        .expect("write package.json");
    write_workspace_yaml(&workspace, "packages: [\n");
    let global_config = root.path().join("xdg-config/pnpm");
    fs::create_dir_all(&global_config).expect("create the global config dir");
    fs::write(global_config.join("config.yaml"), "registry: [not, a, url\n")
        .expect("write the global config");
    let pacquet = pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_env(
            "pnpm_config__auth",
            r#"{"https://registry.example":{"laterField":"x"},"not a url":1}"#,
        );

    let output = run(pacquet, root.path(), &["--version"]);

    assert_success(&output);
    assert_eq!(stdout(&output), "9.3.0\n");

    drop((root, mock_instance));
}

/// A repository that breaks its own `pnpm-workspace.yaml` loses only that
/// file: the machine's own settings still apply, so its opt-out from version
/// switching holds. Printing the version reads no other setting, so the
/// broken file does not fail it.
#[test]
fn a_broken_workspace_file_does_not_override_the_machines_opt_out() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"packageManager":"pnpm@9.3.0"}"#)
        .expect("write package.json");
    write_workspace_yaml(&workspace, "packages: [\n");
    let global_config = root.path().join("xdg-config/pnpm");
    fs::create_dir_all(&global_config).expect("create the global config dir");
    // A section this pnpm rejects leaves the rest of the file in force.
    fs::write(
        global_config.join("config.yaml"),
        "pmOnFail: ignore\ntasks:\n  build:\n    concurrency: 0\n",
    )
    .expect("write the global config");
    let pacquet = pacquet.with_env("PNPM_CONFIG_REGISTRY", mock_instance.url());

    let output = run(pacquet, root.path(), &["--version"]);

    assert_success(&output);
    assert_eq!(
        stdout(&output),
        format!("{}\n", pnpm_config::PNPM_VERSION),
        "the machine opted out of switching",
    );

    drop((root, mock_instance));
}

/// A setting outside the pin decision is not read to decide, so one that
/// fails to apply cannot drop the `pmOnFail` beside it.
#[test]
fn a_setting_outside_the_pin_decision_does_not_drop_pm_on_fail() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"packageManager":"pnpm@9.3.0"}"#)
        .expect("write package.json");
    write_workspace_yaml(&workspace, "pmOnFail: ignore\noverrides:\n  foo: $missing\n");
    let pacquet = pacquet.with_env("PNPM_CONFIG_REGISTRY", mock_instance.url());

    let output = run(pacquet, root.path(), &["--version"]);

    assert_success(&output);
    assert_eq!(stdout(&output), format!("{}\n", pnpm_config::PNPM_VERSION));

    drop((root, mock_instance));
}

#[test]
fn an_unrecognized_task_setting_fails_when_the_running_pnpm_is_the_pinned_version() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info: _registry,
        ..
    } = init_with_running_pin();
    write_workspace_yaml(
        &workspace,
        "packages:\n  - .\ntasks:\n  build:\n    dependson: ['^build']\n",
    );

    let output =
        run(pacquet, root.path(), &["install", "--lockfile-only", "--config.pm-on-fail=error"]);

    assert_failure(&output);
    let stderr = stderr(&output);
    assert_contains(&stderr, "ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS");
    assert_contains(
        &stderr,
        r#"The following task settings in pnpm-workspace.yaml are not recognized by this version of pnpm: "tasks['build'].dependson"."#,
    );
}

/// Both reports have to come out of the same run: the key is what fails the
/// command, so a task setting left for the run that fixes the key would not
/// be seen until then.
#[test]
fn a_task_setting_is_reported_when_an_unrecognized_key_takes_the_error() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info: _registry,
        ..
    } = init_with_running_pin();
    write_workspace_yaml(
        &workspace,
        "minimumReleaseAg: 100\npackages:\n  - .\ntasks:\n  build:\n    laterSetting: 1\n",
    );

    let output =
        run(pacquet, root.path(), &["install", "--lockfile-only", "--config.pm-on-fail=error"]);

    assert_failure(&output);
    let stderr = stderr(&output);
    assert_contains(
        &stderr,
        r#"[WARN] The following task settings in pnpm-workspace.yaml are not recognized by this version of pnpm and were ignored: "tasks['build'].laterSetting"."#,
    );
    assert_contains(&stderr, "ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS");
    assert_contains(&stderr, r#""minimumReleaseAg""#);
}

#[test]
fn a_kebab_case_spelling_of_a_known_setting_warns() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_plain_manifest(&workspace);
    write_workspace_yaml(&workspace, "store-dir: some-store\npackages:\n  - .\n");

    let output = run(pacquet, root.path(), &["install", "--lockfile-only"]);

    assert_success(&output);
    assert_contains(
        &stderr(&output),
        r#"[WARN] The following settings in pnpm-workspace.yaml were ignored because they are not written in camelCase: "store-dir" (use "storeDir")."#,
    );
}

#[test]
fn shared_workspace_lockfile_cli_option_warns_outside_a_workspace() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_plain_manifest(&workspace);

    let output =
        run(pacquet, root.path(), &["install", "--lockfile-only", "--shared-workspace-lockfile"]);

    assert_success(&output);
    assert_contains(
        &stderr(&output),
        r#"[WARN] The "shared-workspace-lockfile" option was ignored because no "pnpm-workspace.yaml" was found."#,
    );
}

#[test]
fn shared_workspace_lockfile_cli_option_warns_for_a_query_command() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_plain_manifest(&workspace);

    let output = run(pacquet, root.path(), &["list", "--shared-workspace-lockfile"]);

    assert_success(&output);
    assert_contains(
        &stderr(&output),
        r#"[WARN] The "shared-workspace-lockfile" option was ignored because no "pnpm-workspace.yaml" was found."#,
    );
}

#[test]
fn shared_workspace_lockfile_cli_option_warns_on_the_install_fast_path() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_plain_manifest(&workspace);
    let program = pacquet.get_program().to_owned();

    let first = run(pacquet, root.path(), &["install"]);
    assert_success(&first);

    let second = run(
        Command::new(program).with_current_dir(&workspace).without_ambient_pnpm_config(),
        root.path(),
        &["install", "--shared-workspace-lockfile"],
    );

    assert_success(&second);
    assert_contains(
        &stderr(&second),
        r#"[WARN] The "shared-workspace-lockfile" option was ignored because no "pnpm-workspace.yaml" was found."#,
    );
}

#[test]
fn configured_shared_workspace_lockfile_stays_quiet_outside_a_workspace() {
    let CommandTempCwd { mut pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_plain_manifest(&workspace);
    pacquet = pacquet.with_env("PNPM_CONFIG_SHARED_WORKSPACE_LOCKFILE", "true");

    let output = run(pacquet, root.path(), &["install", "--lockfile-only"]);

    assert_success(&output);
    let stderr = stderr(&output);
    assert!(
        !stderr.contains("shared-workspace-lockfile"),
        "configured value should stay quiet: {stderr}",
    );
}

/// Single-key reads are consumed by scripts, so nothing may join the value.
#[test]
fn config_get_of_one_key_stays_quiet_and_succeeds() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info: _registry,
        ..
    } = init_with_running_pin();
    write_workspace_yaml(&workspace, "minimumReleaseAg: 100\nnodeLinker: hoisted\n");

    let output = run_with_switch_disabled(pacquet, root.path(), &["config", "get", "node-linker"]);

    assert_success(&output);
    assert_contains(&stdout(&output), "hoisted");
    let stderr = stderr(&output);
    assert!(!stderr.contains("[WARN]"), "expected no config warning; got:\n{stderr}");
    assert!(!stderr.contains("not recognized"), "expected no unrecognized report; got:\n{stderr}");
}

/// A broken config file must stay inspectable and repairable.
#[test]
fn config_list_warns_but_succeeds_under_a_satisfied_pin() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info: _registry,
        ..
    } = init_with_running_pin();
    write_workspace_yaml(&workspace, "minimumReleaseAg: 100\n");

    let output = run_with_switch_disabled(pacquet, root.path(), &["config", "list"]);

    assert_success(&output);
    assert_contains(
        &stderr(&output),
        r#"[WARN] The following settings in pnpm-workspace.yaml are not recognized by this version of pnpm and were ignored: "minimumReleaseAg" (did you mean "minimumReleaseAge"?)."#,
    );
}

/// A `--global` command reads neither the caller project's
/// `pnpm-workspace.yaml` nor the pnpm home's, so an unrecognized key in
/// either cannot fail it, even under a satisfied pin. The pnpm home's file
/// is reported as ignored.
#[test]
fn a_global_command_warns_under_a_satisfied_pin() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info: _registry,
        ..
    } = init_with_running_pin();
    write_workspace_yaml(&workspace, "projectUnknownKey: 100\n");

    let global_bin = root.path().join("pnpm-home");
    fs::create_dir_all(&global_bin).expect("create the global bin dir");
    write_package_manager_pin(&global_bin);
    write_workspace_yaml(&global_bin, "minimumReleaseAg: 100\n");
    let pacquet = pacquet.with_env("PATH", prepend_to_path(&global_bin));
    let output = run_with_switch_disabled(pacquet, root.path(), &["list", "--global"]);

    assert_success(&output);
    let stderr = stderr(&output);
    assert_contains(&stderr, "pnpm-workspace.yaml is ignored. It sets minimumReleaseAg.");
    assert!(!stderr.contains("not recognized"), "the pnpm home's file must not be read: {stderr}");
    assert!(
        !stderr.contains("projectUnknownKey"),
        "caller project's pnpm-workspace.yaml must not be read on --global: {stderr}",
    );
}

/// A pin the lockfile does not record keeps its resolution beside the global
/// packages directory, so the machine's `globalDir` is read to decide.
#[test]
fn a_pin_the_lockfile_does_not_record_is_kept_beside_the_machines_global_dir() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"packageManager":"pnpm@9.3.0"}"#)
        .expect("write package.json");
    let global_config = root.path().join("xdg-config/pnpm");
    fs::create_dir_all(&global_config).expect("create the global config dir");
    let machine_home = root.path().join("machine-home");
    let global_dir = machine_home.join("global");
    fs::write(
        global_config.join("config.yaml"),
        format!("globalDir: {}\n", serde_json::to_string(&global_dir).expect("quote the path")),
    )
    .expect("write the global config");
    let pacquet = pacquet.with_env("PNPM_CONFIG_REGISTRY", mock_instance.url());

    let output = run(pacquet, root.path(), &["--version"]);

    assert_success(&output);
    assert_eq!(stdout(&output), "9.3.0\n");
    let lockfile = machine_home.join("package-manager-envs/pnpm/9.3.0/pnpm-lock.yaml");
    assert!(lockfile.is_file(), "the resolution is not beside globalDir: {}", lockfile.display());

    drop((root, mock_instance));
}

/// Printing the version decides the pin from the pin decision settings
/// alone, so a setting this pnpm cannot read does not fail it, even under a
/// pin the running pnpm satisfies.
#[test]
fn the_version_prints_past_an_unreadable_setting_under_a_satisfied_pin() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info: _registry,
        ..
    } = init_with_running_pin();
    write_workspace_yaml(&workspace, "nodeLinker: [hoisted]\n");

    let output = run(pacquet, root.path(), &["--version"]);

    assert_success(&output);
    assert_eq!(stdout(&output), format!("{}\n", pnpm_config::PNPM_VERSION));
}

/// A key carrying terminal escapes reaches stderr and any CI log, so the
/// report must not let it move the cursor or repaint the screen.
#[test]
fn a_key_with_control_characters_is_sanitized() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_plain_manifest(&workspace);
    write_workspace_yaml(&workspace, "\"nope\\e[31mRED\\r\": 1\npackages:\n  - .\n");

    let output = run(pacquet, root.path(), &["install", "--lockfile-only"]);

    assert_success(&output);
    let stderr = stderr(&output);
    assert_contains(&stderr, "not recognized by this version of pnpm");
    assert!(!stderr.contains('\u{1b}'), "an escape reached the output: {stderr:?}");
    assert!(!stderr.contains('\r'), "a carriage return reached the output: {stderr:?}");
}

/// `pnpm list --global` refuses to run when the global bin directory is not
/// on `PATH`, which is about the environment rather than this file.
fn prepend_to_path(dir: &Path) -> std::ffi::OsString {
    let mut entries = vec![dir.to_path_buf()];
    if let Some(path) = std::env::var_os("PATH") {
        entries.extend(std::env::split_paths(&path));
    }
    std::env::join_paths(entries).expect("join PATH entries")
}

fn write_plain_manifest(workspace: &Path) {
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "plain", "version": "1.0.0", "private": true }).to_string(),
    )
    .expect("write package.json");
}

fn write_workspace_yaml(workspace: &Path, contents: &str) {
    fs::write(workspace.join("pnpm-workspace.yaml"), contents).expect("write pnpm-workspace.yaml");
}

/// A project that pins the running pnpm, with `pm-on-fail` left to each test:
/// the check must pass while the strictness decision sees a satisfied pin.
///
/// Recording the pin asks the registry for the running version, so the mock
/// registry publishes it. The test then passes whether or not npm has that
/// version yet.
fn init_with_running_pin() -> CommandTempCwd<AddMockedRegistry> {
    let mut fixture =
        CommandTempCwd::init().add_mocked_registry_with_pnpm_version(pnpm_config::PNPM_VERSION);
    let registry = fixture.npmrc_info.mock_instance.url().to_string();
    fixture.pacquet = fixture.pacquet.with_env("PNPM_CONFIG_REGISTRY", registry);
    write_package_manager_pin(&fixture.workspace);
    fixture
}

fn write_package_manager_pin(workspace: &Path) {
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "pinned",
            "version": "1.0.0",
            "private": true,
            "packageManager": format!("pnpm@{}", pnpm_config::PNPM_VERSION),
        })
        .to_string(),
    )
    .expect("write package.json");
}

fn run(command: Command, root: &Path, args: &[&str]) -> Output {
    let command = command
        .with_env("PNPM_HOME", root.join("pnpm-home"))
        .with_env("HOME", root)
        .with_env("XDG_CONFIG_HOME", root.join("xdg-config"))
        .with_env("XDG_CACHE_HOME", root.join("xdg-cache"))
        .with_env("XDG_STATE_HOME", root.join("xdg-state"));
    command
        .with_args(args)
        .output()
        .expect("run pacquet")
}

/// Turn off version switching. The pin still reaches the strictness
/// decision, and is still recorded through the registry.
fn run_with_switch_disabled(mut command: Command, root: &Path, args: &[&str]) -> Output {
    command = command.with_env("PNPM_CONFIG_MANAGE_PACKAGE_MANAGER_VERSIONS", "false");
    run(command, root, args)
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command should succeed\nstdout:\n{}\nstderr:\n{}",
        stdout(output),
        stderr(output),
    );
}

fn assert_failure(output: &Output) {
    assert!(
        !output.status.success(),
        "command should fail\nstdout:\n{}\nstderr:\n{}",
        stdout(output),
        stderr(output),
    );
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
