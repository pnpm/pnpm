//! `pnpm get` / `pnpm set`: the top-level spellings of `pnpm config get`
//! and `pnpm config set`.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::CommandTempCwd,
    command_env::CommandTestExt,
    diagnostics::assert_diagnostic_contains,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    io,
    process::{
        Command,
        Stdio,
    },
};

fn pnpm_in(workspace: &std::path::Path) -> Command {
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .with_arg("--dir")
        .with_arg(workspace)
        .without_ambient_pnpm_config()
}

#[test]
fn set_writes_the_setting_and_get_reads_it_back() {
    let CommandTempCwd {
        pacquet: _pacquet, root, workspace, ..
    } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages: []\n")
        .expect("write pnpm-workspace.yaml");

    let set = pnpm_in(&workspace)
        .with_args(["set", "node-linker", "hoisted", "--location", "project"])
        .output()
        .expect("run pacquet set");
    eprintln!("set stderr={}", String::from_utf8_lossy(&set.stderr));
    assert!(set.status.success());

    let get = pnpm_in(&workspace)
        .with_args(["get", "node-linker"])
        .output()
        .expect("run pacquet get");
    eprintln!("get stderr={}", String::from_utf8_lossy(&get.stderr));
    assert!(get.status.success());
    assert_eq!(String::from_utf8_lossy(&get.stdout).trim_end(), "hoisted");

    drop(root);
}

#[test]
fn config_set_updates_the_first_workspace_setting_after_a_utf8_bom() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    fs::write(&path, "\u{feff}nodeVersion: \"22.0.0\"\npackages: []\n")
        .expect("write BOM-prefixed workspace manifest");

    pnpm_in(&workspace)
        .with_args(["config", "set", "--location=project", "nodeVersion", "24.0.0"])
        .assert()
        .success();

    pnpm_in(&workspace)
        .with_args(["config", "get", "--location=project", "nodeVersion"])
        .assert()
        .success()
        .stdout("24.0.0\n");
    let text = fs::read_to_string(path).expect("read updated workspace manifest");
    assert!(text.starts_with('\u{feff}'), "{text:?}");
    assert!(text.contains("packages: []"), "{text:?}");
    drop(root);
}

#[test]
fn config_set_can_choose_project_skill_directories_then_opt_out() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    for dirs in [r#"[".agents/skills"]"#, "[]"] {
        pnpm_in(&workspace)
            .with_args(["config", "set", "--location=project", "--json", "skills.dirs", dirs])
            .assert()
            .success();
        let output = pnpm_in(&workspace)
            .with_args(["config", "get", "skills.dirs", "--json"])
            .assert()
            .success();
        let actual: serde_json::Value =
            serde_json::from_slice(&output.get_output().stdout).expect("skill directories");
        assert_eq!(actual.to_string(), dirs);
    }
    drop(root);
}

#[test]
fn config_set_adds_a_nested_workspace_setting_after_a_utf8_bom() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    fs::write(&path, "\u{feff}packages: []\n").expect("write BOM-prefixed workspace manifest");

    pnpm_in(&workspace)
        .with_args(["config", "set", "--location=project", "allowBuilds.fixture", "true"])
        .assert()
        .success();

    let text = fs::read_to_string(path).expect("read updated workspace manifest");
    assert_eq!(text, "\u{feff}packages: []\nallowBuilds:\n  fixture: true\n");
    drop(root);
}

/// Run from a workspace sub-package, `--location=project` writes the
/// workspace root's `pnpm-workspace.yaml`. A manifest created in the
/// sub-package would make it the workspace root.
/// <https://github.com/pnpm/pnpm/issues/13757>
#[test]
fn set_with_location_project_from_a_sub_package_writes_the_workspace_root() {
    let CommandTempCwd {
        pacquet: _pacquet, root, workspace, ..
    } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    let sub_package = workspace.join("packages/a");
    fs::create_dir_all(&sub_package).expect("create sub-package");
    fs::write(sub_package.join("package.json"), r#"{ "name": "a", "version": "1.0.0" }"#)
        .expect("write package.json");

    let set = pnpm_in(&sub_package)
        .with_args(["config", "set", "--location=project", "node-linker", "hoisted"])
        .output()
        .expect("run pacquet config set");
    eprintln!("set stderr={}", String::from_utf8_lossy(&set.stderr));
    assert!(set.status.success());

    assert!(!sub_package.join("pnpm-workspace.yaml").exists());
    let root_manifest =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read root manifest");
    assert!(root_manifest.contains("nodeLinker: hoisted"), "root manifest: {root_manifest}");

    drop(root);
}

/// `pnpm get <key>` prints one value for a script to capture, so the
/// report has to be the only thing on stdout.
#[test]
fn get_keeps_stdout_to_the_value() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "nodeLinker: hoisted\n")
        .expect("write pnpm-workspace.yaml");

    let output = pacquet
        .with_args(["get", "node-linker"])
        .output()
        .expect("run pacquet get");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim_end(), "hoisted");

    drop(root);
}

/// `pnpm config list | head -0` closes stdout before pnpm writes the
/// list; pnpm exits 0 instead of aborting (pnpm/tasks#132).
#[test]
fn config_list_exits_zero_when_stdout_is_closed() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let (stdout_reader, stdout_writer) = io::pipe().expect("create stdout pipe");
    drop(stdout_reader);

    let output = pacquet
        .with_args(["config", "list"])
        .with_stdout(Stdio::from(stdout_writer))
        .output()
        .expect("run pacquet config list");
    assert_eq!(output.status.code(), Some(0), "{output:?}");

    drop(root);
}

#[test]
fn config_set_can_bootstrap_auth_for_a_global_custom_registry_before_switching_versions() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{ "packageManager": "pnpm@0.0.0" }"#)
        .expect("write package.json");
    let config_home = root.path().join("xdg-config");
    let config_dir = config_home.join("pnpm");
    fs::create_dir_all(&config_dir).expect("create global config directory");
    fs::write(config_dir.join("auth.ini"), "registry=http://127.0.0.1:1/\n")
        .expect("write global config");

    let output = pacquet
        .with_env("XDG_CONFIG_HOME", &config_home)
        .with_env("PNPM_CONFIG_FETCH_RETRIES", "0")
        .with_args(["config", "set", "//127.0.0.1:1/:_auth", "secret"])
        .output()
        .expect("run pacquet config set");
    eprintln!("stderr={}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success());
    assert!(
        fs::read_to_string(config_dir.join("auth.ini"))
            .expect("read global auth config")
            .contains("//127.0.0.1:1/:_auth=secret"),
    );

    drop(root);
}

#[test]
fn config_set_checks_the_package_manager_when_writing_project_configuration() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{ "packageManager": "yarn@4.0.0" }"#)
        .expect("write package.json");

    let output = pacquet
        .with_args(["config", "set", "--location=project", "node-linker", "hoisted"])
        .output()
        .expect("run pacquet config set");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stderr={stderr}");
    assert!(!output.status.success(), "unexpected success: {stderr}");
    assert!(stderr.contains("This project is configured to use yarn"), "stderr={stderr}");

    drop(root);
}

#[test]
fn config_set_preserves_repeated_ca_and_comments_in_npmrc() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let npmrc_path = workspace.join(".npmrc");
    fs::write(
        &npmrc_path,
        "# Corporate CA certificates\nca=certificate-A\nca=certificate-B\n\n; Registry config\nregistry=https://registry.npmjs.org/\n",
    )
    .expect("write .npmrc");

    let output = pnpm_in(&workspace)
        .with_args([
            "config",
            "set",
            "--location=project",
            "registry",
            "https://registry.example.com/",
        ])
        .output()
        .expect("run pacquet config set");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr={stderr}");

    let text = fs::read_to_string(&npmrc_path).expect("read .npmrc");
    assert!(text.contains("# Corporate CA certificates"));
    assert!(text.contains("; Registry config"));
    assert!(text.contains("ca=certificate-A"));
    assert!(text.contains("ca=certificate-B"));
    assert!(text.contains("registry=https://registry.example.com/"));
    assert!(!text.contains("registry=https://registry.npmjs.org/"));

    drop(root);
}

#[test]
fn config_get_ca_prints_every_ca_in_npmrc() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join(".npmrc"), "ca[]=certificate-A\nca=certificate-B\n")
        .expect("write .npmrc");

    let output = pnpm_in(&workspace)
        .with_args(["config", "get", "ca"])
        .output()
        .expect("run pacquet config get");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr={stderr}");

    let printed: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("config get ca prints JSON");
    assert_eq!(printed, serde_json::json!(["certificate-A", "certificate-B"]));

    drop(root);
}

#[test]
fn config_delete_preserves_repeated_ca_and_comments_in_npmrc() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let npmrc_path = workspace.join(".npmrc");
    fs::write(
        &npmrc_path,
        "# Corporate CA certificates\nca=certificate-A\nca=certificate-B\n\n; Registry config\nregistry=https://registry.npmjs.org/\n",
    )
    .expect("write .npmrc");

    let output = pnpm_in(&workspace)
        .with_args(["config", "delete", "--location=project", "registry"])
        .output()
        .expect("run pacquet config delete");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr={stderr}");

    let text = fs::read_to_string(&npmrc_path).expect("read .npmrc");
    assert!(text.contains("# Corporate CA certificates"));
    assert!(text.contains("; Registry config"));
    assert!(text.contains("ca=certificate-A"));
    assert!(text.contains("ca=certificate-B"));
    assert!(!text.contains("registry="));

    drop(root);
}

#[test]
fn config_set_ca_array_json_writes_unbracketed_ca_keys_to_clean_file() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let npmrc_path = workspace.join(".npmrc");
    fs::write(&npmrc_path, "# Existing comment\nregistry=https://registry.npmjs.org/\n")
        .expect("write .npmrc");

    let output = pnpm_in(&workspace)
        .with_args([
            "config",
            "set",
            "--json",
            "--location=project",
            "ca",
            r#"["cert-x", "cert-y"]"#,
        ])
        .output()
        .expect("run pacquet config set");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr={stderr}");

    let text = fs::read_to_string(&npmrc_path).expect("read .npmrc");
    assert!(text.contains("# Existing comment"));
    assert!(text.contains("ca=cert-x"));
    assert!(text.contains("ca=cert-y"));
    assert!(!text.contains("ca[]="));
    assert!(text.contains("registry=https://registry.npmjs.org/"));

    drop(root);
}

/// A project's `pnpm-workspace.yaml` carries no machine-level state, so
/// `--location=project` refuses one and tells the user where it belongs.
#[test]
fn config_set_refuses_a_machine_level_key_in_the_project_manifest() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "storeDir: ~/store\n")
        .expect("write pnpm-workspace.yaml");

    let output = pacquet
        .with_args(["config", "set", "--location=project", "state-dir", "/somewhere"])
        .output()
        .expect("run pnpm config set");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "unexpected success: {stderr}");
    assert!(stderr.contains("ERR_PNPM_CONFIG_SET_NOT_A_PROJECT_SETTING"), "stderr={stderr}");
    assert_diagnostic_contains(
        &stderr,
        "Set it for the machine instead: pnpm config set --global state-dir",
    );
    assert_eq!(
        fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
            .expect("read pnpm-workspace.yaml"),
        "storeDir: ~/store\n",
    );

    drop(root);
}

/// `pnpm config get registries` prints a registry's `networkConcurrency` as
/// the `registries` entry in `pnpm-workspace.yaml` wrote it.
#[test]
fn config_get_registries_shows_a_registry_network_concurrency() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "registries:\n  https://npm.corp.example/:\n    scopes: ['@acme']\n    networkConcurrency: 4\n",
    )
    .expect("write pnpm-workspace.yaml");

    let output = pacquet
        .with_args(["config", "get", "registries", "--json"])
        .output()
        .expect("run pacquet config get registries");
    eprintln!("stderr={}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success());
    let registries: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("registries print as JSON");
    assert_eq!(registries["https://npm.corp.example/"]["networkConcurrency"], 4);

    drop(root);
}

/// `--global` and `--location=global` scope a read to the global config, so
/// the project's `pnpm-workspace.yaml` and `.npmrc` stay out of it.
/// <https://github.com/pnpm/pnpm/issues/16598>
#[test]
fn global_get_and_list_ignore_the_project_settings() {
    let CommandTempCwd {
        pacquet: _pacquet, root, workspace, ..
    } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{ "name": "repro", "version": "1.0.0" }"#)
        .expect("write package.json");
    fs::write(workspace.join("pnpm-workspace.yaml"), "minimumReleaseAge: 2880\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(workspace.join(".npmrc"), "@project:registry=https://project.test/\n")
        .expect("write .npmrc");
    let config_home = root.path().join("xdg-config");
    fs::create_dir_all(config_home.join("pnpm")).expect("create global config directory");
    fs::write(config_home.join("pnpm/config.yaml"), "fetchRetries: 5\n")
        .expect("write global config");
    let pnpm_home = root.path().join("pnpm-home");
    fs::create_dir_all(&pnpm_home).expect("create pnpm home");
    let run = |args: &[&str]| {
        let output = pnpm_in(&workspace)
            .with_env("XDG_CONFIG_HOME", &config_home)
            .with_env("PNPM_HOME", &pnpm_home)
            .with_args(args)
            .output()
            .expect("run pacquet");
        eprintln!("{args:?} stderr={}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .expect("stdout is UTF-8")
            .trim_end()
            .to_string()
    };

    assert_eq!(run(&["config", "get", "minimumReleaseAge"]), "2880");
    assert_eq!(run(&["config", "get", "minimumReleaseAge", "--global"]), "undefined");
    assert_eq!(run(&["config", "get", "minimumReleaseAge", "--location=global"]), "undefined");
    assert_eq!(run(&["get", "-g", "minimumReleaseAge"]), "undefined");
    assert_eq!(run(&["config", "get", "minimumReleaseAge", "-g", "--location=project"]), "2880");
    assert_eq!(run(&["config", "get", "@project:registry", "--global"]), "undefined");
    assert_eq!(run(&["config", "get", "fetchRetries", "--global"]), "5");

    let list = run(&["config", "list", "--global"]);
    eprintln!("list={list}");
    assert!(!list.contains(r#"minimumReleaseAge""#));
    assert!(!list.contains("//project.test/"));
    assert!(list.contains(r#""fetchRetries": 5"#));

    let from_env_workspace = pnpm_in(root.path())
        .with_env("XDG_CONFIG_HOME", &config_home)
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("PNPM_CONFIG_WORKSPACE_DIR", &workspace)
        .with_args(["config", "get", "minimumReleaseAge", "--global"])
        .output()
        .expect("run pacquet");
    eprintln!("stderr={}", String::from_utf8_lossy(&from_env_workspace.stderr));
    assert!(from_env_workspace.status.success());
    assert_eq!(String::from_utf8_lossy(&from_env_workspace.stdout).trim_end(), "undefined");

    drop(root);
}

#[test]
fn flow_mapping_workspace_yaml_rejects_registry_env_and_drops_proxy_env() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{"name": "demo-app", "version": "1.0.0"}"#)
        .expect("write package.json");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "{registry: https://example.invalid/${DEMO_REG_VAR}/}\n",
    )
    .expect("write flow pnpm-workspace.yaml");

    let registry_out = pnpm_in(&workspace)
        .with_env("DEMO_REG_VAR", "subpath")
        .with_args(["config", "get", "registry"])
        .output()
        .expect("run pacquet config get registry");
    let stderr = String::from_utf8_lossy(&registry_out.stderr);
    let stdout = String::from_utf8_lossy(&registry_out.stdout);
    assert!(!registry_out.status.success(), "expected failure, stdout={stdout}, stderr={stderr}");
    assert!(stderr.contains("ERR_PNPM_REGISTRY_ENV_NOT_EXPANDED"), "stderr={stderr}");
    assert!(!stdout.contains("subpath") && !stderr.contains("subpath"), "leaked env value");

    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "{httpsProxy: http://127.0.0.1:8080/${DEMO_REG_VAR}, shamefullyHoist: ${DEMO_HOIST}}\n",
    )
    .expect("write flow proxy pnpm-workspace.yaml");
    let proxy_get = pnpm_in(&workspace)
        .with_env("DEMO_REG_VAR", "subpath")
        .with_env("DEMO_HOIST", "true")
        .with_args(["config", "get", "httpsProxy"])
        .output()
        .expect("run pacquet config get httpsProxy");
    assert!(proxy_get.status.success(), "stderr={}", String::from_utf8_lossy(&proxy_get.stderr));
    assert_eq!(String::from_utf8_lossy(&proxy_get.stdout).trim_end(), "undefined");

    let proxy_list = pnpm_in(&workspace)
        .with_env("DEMO_REG_VAR", "subpath")
        .with_env("DEMO_HOIST", "true")
        .with_args(["config", "list"])
        .output()
        .expect("run pacquet config list");
    let list_stderr = String::from_utf8_lossy(&proxy_list.stderr);
    let list_stdout = String::from_utf8_lossy(&proxy_list.stdout);
    assert!(proxy_list.status.success(), "stderr={list_stderr}");
    assert!(list_stderr.contains(r#"Ignored "httpsProxy""#), "stderr={list_stderr}");
    assert!(!list_stdout.contains("subpath") && !list_stderr.contains("subpath"));
    assert!(list_stdout.contains(r#""shamefullyHoist": true"#), "stdout={list_stdout}");

    let config_home = root.path().join("xdg-config");
    fs::create_dir_all(config_home.join("pnpm")).expect("create global config directory");
    fs::write(
        config_home.join("pnpm/config.yaml"),
        "{registry: https://example.invalid/${DEMO_REG_VAR}/}\n",
    )
    .expect("write global config.yaml");
    let pnpm_home = root.path().join("pnpm-home");
    fs::create_dir_all(&pnpm_home).expect("create pnpm home");
    let global_out = pnpm_in(&workspace)
        .with_env("XDG_CONFIG_HOME", &config_home)
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("DEMO_REG_VAR", "subpath")
        .with_args(["config", "get", "registry", "--global"])
        .output()
        .expect("run global config get registry");
    assert!(global_out.status.success(), "stderr={}", String::from_utf8_lossy(&global_out.stderr));
    assert_eq!(
        String::from_utf8_lossy(&global_out.stdout).trim_end(),
        "https://example.invalid/subpath/",
    );

    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "{include: {'./shared.yaml': [shamefullyHoist]}, userAgent: agent/${DEMO_UNSET_VAR}}\n",
    )
    .expect("write root include flow pnpm-workspace.yaml");
    fs::write(workspace.join("shared.yaml"), "shamefullyHoist: true\n").expect("write shared.yaml");
    let include_get = pnpm_in(&workspace)
        .with_args(["config", "get", "shamefully-hoist"])
        .output()
        .expect("run config get shamefully-hoist with include");
    assert!(
        include_get.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&include_get.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&include_get.stdout).trim_end(), "true");

    let include_list = pnpm_in(&workspace)
        .with_args(["config", "list"])
        .output()
        .expect("run config list with include");
    let include_list_stderr = String::from_utf8_lossy(&include_list.stderr);
    let include_list_stdout = String::from_utf8_lossy(&include_list.stdout);
    assert!(include_list.status.success(), "stderr={include_list_stderr}");
    assert!(include_list_stderr.contains(r#"Ignored "userAgent""#), "stderr={include_list_stderr}");
    assert!(
        include_list_stdout.contains(r#""shamefullyHoist": true"#),
        "stdout={include_list_stdout}",
    );

    fs::write(workspace.join("pnpm-workspace.yaml"), "include:\n  ./shared.yaml: [registry]\n")
        .expect("write include registry pnpm-workspace.yaml");
    fs::write(
        workspace.join("shared.yaml"),
        "{registry: https://example.invalid/${DEMO_REG_VAR}/}\n",
    )
    .expect("write flow registry shared.yaml");
    let include_reg = pnpm_in(&workspace)
        .with_env("DEMO_REG_VAR", "subpath")
        .with_args(["config", "get", "registry"])
        .output()
        .expect("run config get registry with included flow placeholder");
    let include_reg_stderr = String::from_utf8_lossy(&include_reg.stderr);
    let include_reg_stdout = String::from_utf8_lossy(&include_reg.stdout);
    assert!(
        !include_reg.status.success(),
        "stdout={include_reg_stdout}, stderr={include_reg_stderr}",
    );
    assert!(
        include_reg_stderr.contains("ERR_PNPM_REGISTRY_ENV_NOT_EXPANDED"),
        "stderr={include_reg_stderr}",
    );
    assert!(!include_reg_stdout.contains("subpath") && !include_reg_stderr.contains("subpath"));

    drop(root);
}

#[test]
fn global_tools_and_resolution_keys_round_trip_through_cli() {
    let CommandTempCwd {
        pacquet: _pacquet, root, workspace, ..
    } = CommandTempCwd::init();
    let config_home = root.path().join("xdg-config");
    let pnpm_home = root.path().join("pnpm-home");

    let run = |args: &[&str]| {
        pnpm_in(&workspace)
            .with_env("XDG_CONFIG_HOME", &config_home)
            .with_env("PNPM_HOME", &pnpm_home)
            .with_args(args)
            .output()
            .expect("run pnpm config")
    };

    let bad_tools = run(&["config", "set", "--global", "--json", "tools", r#"{"node":"22.0.0"}"#]);
    assert!(!bad_tools.status.success());
    assert!(
        String::from_utf8_lossy(&bad_tools.stderr).contains("ERR_PNPM_CONFIG_SET_STRUCTURED_VALUE"),
        "stderr={}",
        String::from_utf8_lossy(&bad_tools.stderr),
    );

    let project_tools = run(&[
        "config",
        "set",
        "--location=project",
        "--json",
        "tools",
        r#"{"node":{"mirror":"https://mirror.example.com/node/download"}}"#,
    ]);
    assert!(!project_tools.status.success());
    let project_stderr = String::from_utf8_lossy(&project_tools.stderr);
    assert!(
        project_stderr.contains("ERR_PNPM_CONFIG_SET_NOT_A_PROJECT_SETTING")
            && project_stderr.contains("pnpm config set --global tools"),
        "stderr={project_stderr}",
    );

    let set_tools = run(&[
        "config",
        "set",
        "--global",
        "--json",
        "tools",
        r#"{"node":{"mirror":"https://mirror.example.com/node/download"}}"#,
    ]);
    assert!(set_tools.status.success(), "stderr={}", String::from_utf8_lossy(&set_tools.stderr));

    let get_tools = run(&["config", "get", "--global", "tools.node.mirror"]);
    assert!(get_tools.status.success(), "stderr={}", String::from_utf8_lossy(&get_tools.stderr));
    assert_eq!(
        String::from_utf8_lossy(&get_tools.stdout).trim_end(),
        "https://mirror.example.com/node/download",
    );

    for (key, value) in [
        ("blockExoticSubdeps", "true"),
        ("excludeLinksFromLockfile", "true"),
        ("pm-on-fail", "ignore"),
        ("runtime-on-fail", "error"),
    ] {
        let set_out = run(&["config", "set", "--global", key, value]);
        assert!(set_out.status.success(), "stderr={}", String::from_utf8_lossy(&set_out.stderr));
        let get_out = run(&["config", "get", "--global", key]);
        assert!(get_out.status.success(), "stderr={}", String::from_utf8_lossy(&get_out.stderr));
        assert_eq!(String::from_utf8_lossy(&get_out.stdout).trim_end(), value, "{key}");
    }

    drop(root);
}

#[test]
fn camel_case_dotted_state_dir_supports_values_and_empty_reset_on_cli() {
    let CommandTempCwd {
        pacquet: _pacquet, root, workspace, ..
    } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages: []\n")
        .expect("write pnpm-workspace.yaml");

    let custom = pnpm_in(&workspace)
        .with_args(["--config.stateDir=custom-state", "config", "get", "state-dir"])
        .output()
        .expect("run pnpm config get state-dir with --config.stateDir");
    assert!(custom.status.success(), "stderr={}", String::from_utf8_lossy(&custom.stderr));
    assert_eq!(String::from_utf8_lossy(&custom.stdout).trim_end(), "custom-state");

    for flag in ["--state-dir=", "--config.state-dir=", "--config.stateDir="] {
        let reset = pnpm_in(&workspace)
            .with_args([flag, "config", "get", "state-dir"])
            .output()
            .expect("run pnpm config get state-dir with empty state-dir override");
        let stderr = String::from_utf8_lossy(&reset.stderr);
        assert!(reset.status.success(), "{flag} stderr={stderr}");
        assert_eq!(String::from_utf8_lossy(&reset.stdout).trim_end(), "", "{flag}");
    }

    drop(root);
}

#[test]
fn global_dotted_set_round_trips_one_field_and_keeps_its_sibling() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let config_home = root.path().join("xdg-config");
    let config_dir = config_home.join("pnpm");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.yaml"),
        "globalPackagesConfig:\n  trustPolicy: no-downgrade\n  allowBuilds:\n    my-lib: true\n",
    )
    .unwrap();
    let command = || pnpm_in(&workspace).with_env("XDG_CONFIG_HOME", &config_home);
    command()
        .with_args(["config", "set", "-g", "globalPackagesConfig.virtualStoreType", "project"])
        .assert()
        .success();
    for (key, expected) in [
        ("globalPackagesConfig.virtual-store-type", "project\n"),
        ("global-packages-config.virtual-store-type", "project\n"),
        ("globalPackagesConfig.virtualStoreType", "project\n"),
        ("globalPackagesConfig.allow-builds.my-lib", "true\n"),
        ("globalPackagesConfig.trustPolicy", "no-downgrade\n"),
    ] {
        command()
            .with_args(["config", "get", "-g", key])
            .assert()
            .success()
            .stdout(expected);
    }
}

#[test]
fn global_dotted_delete_removes_one_field_and_ignores_an_absent_one() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let config_home = root.path().join("xdg-config");
    let config_dir = config_home.join("pnpm");
    fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("config.yaml");
    fs::write(
        &config_path,
        "globalPackagesConfig:\n  trustPolicy: no-downgrade\n  virtualStoreType: project\n",
    )
    .unwrap();
    let command = || pnpm_in(&workspace).with_env("XDG_CONFIG_HOME", &config_home);
    command()
        .with_args(["config", "delete", "-g", "globalPackagesConfig.virtualStoreType"])
        .assert()
        .success();
    let text = fs::read_to_string(&config_path).expect("read global config");
    assert!(text.contains("trustPolicy: no-downgrade"), "{text}");
    assert!(!text.contains("virtualStoreType"), "{text}");

    command()
        .with_args(["config", "delete", "-g", "globalPackagesConfig.virtualStoreType"])
        .assert()
        .success();
    assert_eq!(fs::read_to_string(&config_path).expect("read global config"), text);

    drop(root);
}

#[test]
fn project_dotted_delete_removes_one_field_from_the_workspace_manifest() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "catalog:\n  example: foo\n  keep: bar\n")
        .expect("write pnpm-workspace.yaml");

    let output = pnpm_in(&workspace)
        .with_args(["config", "delete", "--location=project", "catalog.example"])
        .output()
        .expect("run pacquet config delete");
    assert!(output.status.success(), "stderr={}", String::from_utf8_lossy(&output.stderr));

    let text = fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
        .expect("read pnpm-workspace.yaml");
    assert!(text.contains("keep: bar"), "{text}");
    assert!(!text.contains("example"), "{text}");

    drop(root);
}

fn assert_set_refuses_a_plain_value_for_a_list(command: &mut Command, key: &str, list: &str) {
    let output = command.output().expect("run pnpm config set");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stderr={stderr}");
    assert!(!output.status.success(), "unexpected success: {stderr}");
    assert!(stderr.contains("ERR_PNPM_CONFIG_SET_LIST_AS_PLAIN_VALUE"), "{key}");
    assert!(stderr.contains(&format!("with --json, such as {list}")), "{key}");
}

#[test]
fn global_set_refuses_a_plain_value_for_a_list_setting() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let config_home = root.path().join("xdg-config");
    let config_file = config_home.join("pnpm").join("config.yaml");
    let command = || pnpm_in(&workspace).with_env("XDG_CONFIG_HOME", &config_home);

    command()
        .with_args(["config", "set", "-g", "--json", "minimumReleaseAgeExclude", r#"["a","b"]"#])
        .assert()
        .success();
    let before = fs::read_to_string(&config_file).expect("read global config");

    for (key, value, list) in [
        ("minimumReleaseAgeExclude", "is-odd", r#"["is-odd"]"#),
        ("trustPolicyExclude", "webpack", r#"["webpack"]"#),
        ("minimumReleaseAgeExclude", "false", r#"["false"]"#),
    ] {
        assert_set_refuses_a_plain_value_for_a_list(
            &mut command().with_args(["config", "set", "-g", key, value]),
            key,
            list,
        );
    }
    assert_eq!(fs::read_to_string(&config_file).expect("read global config"), before);
    let output = command()
        .with_args(["config", "get", "-g", "minimumReleaseAgeExclude"])
        .output()
        .expect("run pnpm config get");
    let printed: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("config get prints JSON for a list");
    dbg!(&printed);
    assert_eq!(printed, serde_json::json!(["a", "b"]));

    command()
        .with_args(["config", "set", "-g", "childConcurrency", "4"])
        .assert()
        .success();
    command()
        .with_args(["config", "get", "-g", "childConcurrency"])
        .assert()
        .success()
        .stdout("4\n");

    drop(root);
}

#[test]
fn project_set_refuses_a_plain_value_for_a_list_setting() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let manifest = workspace.join("pnpm-workspace.yaml");
    fs::write(&manifest, "packages: []\n").expect("write pnpm-workspace.yaml");
    let command = || pnpm_in(&workspace);

    for (key, value, list) in [
        ("minimumReleaseAgeExclude", "is-odd", r#"["is-odd"]"#),
        ("onlyBuiltDependencies", "esbuild", r#"["esbuild"]"#),
        ("publicHoistPattern", "*eslint*", r#"["*eslint*"]"#),
        ("publicHoistPattern", "it's", r#"["it's"]"#),
    ] {
        assert_set_refuses_a_plain_value_for_a_list(
            &mut command().with_args(["config", "set", "--location=project", key, value]),
            key,
            list,
        );
    }
    assert_eq!(fs::read_to_string(&manifest).expect("read pnpm-workspace.yaml"), "packages: []\n");

    command()
        .with_args([
            "config",
            "set",
            "--location=project",
            "--json",
            "onlyBuiltDependencies",
            r#"["esbuild"]"#,
        ])
        .assert()
        .success();
    command()
        .with_args(["config", "set", "--location=project", "nodeLinker", "hoisted"])
        .assert()
        .success();
    command()
        .with_args(["config", "get", "nodeLinker"])
        .assert()
        .success()
        .stdout("hoisted\n");
    let text = fs::read_to_string(&manifest).expect("read pnpm-workspace.yaml");
    assert!(text.contains("onlyBuiltDependencies:\n  - esbuild\n"), "{text}");
    assert!(text.contains("nodeLinker: hoisted\n"), "{text}");

    drop(root);
}

#[test]
fn global_auth_inferred_route_warns_until_declared_in_registries() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let config_home = root.path().join("xdg-config");
    let config_dir = config_home.join("pnpm");
    fs::create_dir_all(&config_dir).expect("create global config dir");
    fs::write(
        config_dir.join("config.yaml"),
        "_auth:\n  https://private.example/:\n    '@': { authToken: stored-token }\n    '@org': { authToken: stored-org-token }\n",
    )
    .expect("write global config.yaml");

    let inferred = pnpm_in(&workspace)
        .with_env("XDG_CONFIG_HOME", &config_home)
        .with_args(["config", "list"])
        .output()
        .expect("run pnpm config list");
    let inferred_stderr = String::from_utf8_lossy(&inferred.stderr);
    assert!(inferred.status.success(), "stderr={inferred_stderr}");
    assert!(
        inferred_stderr.contains(
            "Inferring registry routes from _auth in the global config.yaml is deprecated",
        ) && inferred_stderr.contains(
            r#"registries: { "https://private.example/": { scopes: ["@", "@org"] } }"#
        ),
        "stderr={inferred_stderr}",
    );

    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "registries:\n  https://private.example/:\n    scopes: ['@', '@org']\n",
    )
    .expect("write pnpm-workspace.yaml");
    let declared = pnpm_in(&workspace)
        .with_env("XDG_CONFIG_HOME", &config_home)
        .with_args(["config", "list"])
        .output()
        .expect("run pnpm config list with declared registries");
    let declared_stderr = String::from_utf8_lossy(&declared.stderr);
    assert!(declared.status.success(), "stderr={declared_stderr}");
    assert!(
        !declared_stderr.contains("Inferring registry routes from _auth"),
        "unexpected warning when route is declared: stderr={declared_stderr}",
    );

    drop(root);
}

#[test]
fn trust_policy_fields_round_trip_without_losing_the_scalar_mode() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    fs::write(&path, "trustPolicy: no-downgrade\n").unwrap();
    for (field, value, expected) in
        [("trustPolicy.ignoreAfter", "2h", "120\n"), ("trustPolicy.unused", "warn", "warn\n")]
    {
        pnpm_in(&workspace)
            .with_args(["config", "set", "--location=project", field, value])
            .assert()
            .success();
        pnpm_in(&workspace)
            .with_args(["config", "get", field])
            .assert()
            .success()
            .stdout(expected);
    }
    pnpm_in(&workspace)
        .with_args(["config", "get", "trustPolicy.mode"])
        .assert()
        .success()
        .stdout("no-downgrade\n");
    pnpm_in(&workspace)
        .with_args(["config", "get", "trustPolicyExcludePrune"])
        .assert()
        .success()
        .stdout("false\n");
    let before = fs::read_to_string(&path).unwrap();
    pnpm_in(&workspace)
        .with_args(["config", "set", "--location=project", "trustPolicy.ignoreAfter", "2y"])
        .assert()
        .failure();
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    drop(root);
}

#[test]
fn trust_policy_cli_mapping_overrides_the_workspace() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "trustPolicy: no-downgrade\ntrustPolicyIgnoreAfter: 30\n",
    )
    .unwrap();
    pnpm_in(&workspace)
        .with_args([
            r#"--config.trustPolicy={"ignoreAfter":"12h"}"#,
            "config",
            "get",
            "trustPolicy.ignoreAfter",
        ])
        .assert()
        .success()
        .stdout("720\n");
    pnpm_in(&workspace)
        .with_args([r#"--config.trustPolicy={"mode":"typo"}"#, "install"])
        .assert()
        .failure();
    drop(root);
}

#[test]
fn trust_policy_mapping_wins_over_flat_cli_flags_in_either_order() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let policy = r#"--config.trustPolicy={"ignoreAfter":"1d","exclude":["grouped"]}"#;
    let minutes = "--config.trustPolicyIgnoreAfter=30";
    let flat = "--trust-policy-exclude=flat";
    for flags in [[policy, minutes, flat], [flat, minutes, policy]] {
        for (field, expected) in
            [("trustPolicy.ignoreAfter", "1440\n"), ("trustPolicy.exclude[0]", "grouped\n")]
        {
            pnpm_in(&workspace)
                .with_args(flags)
                .with_args(["config", "get", field])
                .assert()
                .success()
                .stdout(expected);
        }
    }
    drop(root);
}

#[test]
fn included_trust_policy_accepts_unquoted_off() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "include: {./policy.yaml: [trustPolicy]}\n")
        .unwrap();
    fs::write(workspace.join("policy.yaml"), "trustPolicy: {mode: off}\n").unwrap();
    pnpm_in(&workspace)
        .with_args(["config", "get", "trustPolicy.mode"])
        .assert()
        .success()
        .stdout("off\n");
    drop(root);
}

#[test]
fn editing_a_shadowed_trust_setting_reports_the_effective_field() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    let policy = "trustPolicy: {exclude: [example]}\n";
    fs::write(&path, policy).unwrap();
    for command in [
        vec!["delete", "trustPolicyExclude"],
        vec!["set", "--json", "trustPolicyExclude", r#"["other"]"#],
    ] {
        let output = pnpm_in(&workspace)
            .with_args(["config", "--location=project"])
            .with_args(command)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let message = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(message.contains("trustPolicy.exclude"), "{message}");
        assert_eq!(fs::read_to_string(&path).unwrap(), policy);
    }
    drop(root);
}

#[test]
fn global_fetch_field_applies_and_guards_its_flat_setting() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let config_home = root.path().join("xdg-config");
    let config_path = config_home.join("pnpm/config.yaml");
    let command = || pnpm_in(&workspace).with_env("XDG_CONFIG_HOME", &config_home);
    command()
        .with_args(["config", "set", "-g", "fetch.timeout", "10s"])
        .assert()
        .success();
    let output = command()
        .with_args(["config", "get", "fetchTimeout"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "10000\n");
    assert!(!String::from_utf8_lossy(&output.stderr).contains("ignored"), "{output:?}");

    let before = fs::read_to_string(&config_path).unwrap();
    for (key, value, reported) in
        [("fetchTimeout", "5000", "fetch.timeout"), ("fetch.timeout", "soon", "fetch")]
    {
        let refused = command()
            .with_args(["config", "set", "-g", key, value])
            .output()
            .unwrap();
        assert!(!refused.status.success(), "{key}");
        let message = format!(
            "{}{}",
            String::from_utf8_lossy(&refused.stdout),
            String::from_utf8_lossy(&refused.stderr),
        );
        assert!(message.contains(reported), "{message}");
        assert_eq!(fs::read_to_string(&config_path).unwrap(), before);
    }
    drop(root);
}

#[test]
fn setting_a_fetch_retries_field_keeps_the_scalar_max() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    fs::write(&path, "fetch:\n  retries: 7\n").unwrap();
    let refused = pnpm_in(&workspace)
        .with_args(["config", "set", "--location=project", "fetchRetries", "3"])
        .output()
        .unwrap();
    assert!(!refused.status.success(), "{refused:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "fetch:\n  retries: 7\n");
    pnpm_in(&workspace)
        .with_args(["config", "set", "--location=project", "fetch.retries.minDelay", "2s"])
        .assert()
        .success();
    for (key, expected) in [("fetchRetries", "7\n"), ("fetchRetryMintimeout", "2000\n")] {
        pnpm_in(&workspace)
            .with_args(["config", "get", key])
            .assert()
            .success()
            .stdout(expected);
    }
    drop(root);
}

#[test]
fn setting_fetch_slow_download_accepts_a_number_or_a_unit() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    for (speed, expected) in [("100", "100\n"), ("1MiB/s", "1024\n")] {
        pnpm_in(&workspace)
            .with_args(["config", "set", "--location=project", "fetch.warn.slowDownload", speed])
            .assert()
            .success();
        pnpm_in(&workspace)
            .with_args(["config", "get", "fetchMinSpeedKiBps"])
            .assert()
            .success()
            .stdout(expected);
    }
    drop(root);
}

#[test]
fn setting_a_whole_section_respects_settings_owned_by_another_file() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let included = workspace.join("network.yaml");
    let original = "fetch:\n  retries: 3\n";
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "include:\n  ./network.yaml: [fetch]\nfetchTimeout: 1000\n",
    )
    .unwrap();
    fs::write(&included, original).unwrap();
    let set_fetch = |section: &str| {
        pnpm_in(&workspace)
            .with_args(["config", "set", "--location=project", "--json", "fetch", section])
            .output()
            .unwrap()
    };
    let refused = set_fetch(r#"{"timeout":"10s"}"#);
    assert!(!refused.status.success(), "{refused:?}");
    assert_eq!(fs::read_to_string(&included).unwrap(), original);
    let accepted = set_fetch(r#"{"retries":5}"#);
    assert!(accepted.status.success(), "{accepted:?}");
    pnpm_in(&workspace)
        .with_args(["config", "get", "fetchRetries"])
        .assert()
        .success()
        .stdout("5\n");
    drop(root);
}

#[test]
fn deleting_an_overridden_flat_setting_keeps_the_section() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    for (key, flat, section) in [
        ("fetchTimeout", "fetchTimeout: 5000\n", "fetch:\n  timeout: 10s\n"),
        ("fetchTimeout", "fetch-timeout: 5000\n", "fetch:\n  timeout: 10s\n"),
        ("fetch-timeout", "fetch-timeout: 5000\n", "fetch:\n  timeout: 10s\n"),
        ("fetch-timeout", "fetchTimeout: 1\nfetch-timeout: 5000\n", "fetch:\n  timeout: 10s\n"),
        (
            "trustPolicyIgnoreAfter",
            "trustPolicyIgnoreAfter: 60\n",
            "trustPolicy:\n  ignoreAfter: 1d\n",
        ),
    ] {
        fs::write(&path, format!("{flat}{section}")).unwrap();
        let delete = || {
            pnpm_in(&workspace)
                .with_args(["config", "delete", "--location=project", key])
                .output()
                .unwrap()
        };
        let deleted = delete();
        assert!(deleted.status.success(), "{deleted:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), section);
        let refused = delete();
        assert!(!refused.status.success(), "{refused:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), section);
    }
    drop(root);
}

#[test]
fn deleting_fetch_retries_max_handles_both_spellings() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    let delete = |field: &str| {
        pnpm_in(&workspace)
            .with_args(["config", "delete", "--location=project", field])
            .assert()
            .success();
    };
    for retries in ["7", "{max: 7}"] {
        let original = format!("fetch: {{retries: {retries}, timeout: 5000}}\n");
        fs::write(&path, &original).unwrap();
        delete("fetch.retries.factor");
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        delete("fetch.retries.max");
        let text = fs::read_to_string(&path).unwrap();
        let saved: serde_json::Value = serde_saphyr::from_str(&text).unwrap();
        assert_eq!(saved, serde_json::json!({"fetch": {"retries": {}, "timeout": 5000}}), "{text}");
        pnpm_in(&workspace)
            .with_args(["config", "get", "fetchTimeout"])
            .assert()
            .success()
            .stdout("5000\n");
    }
    drop(root);
}

#[test]
fn setting_a_lockfile_per_branch_field_keeps_the_scalar_enabled() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    let original = "lockfile:\n  perBranch: true\n";
    fs::write(&path, original).unwrap();
    pnpm_in(&workspace)
        .with_args(["config", "set", "--location=project", "lockfile.perBranch.merge", "true"])
        .assert()
        .success();
    for (key, expected) in [
        ("gitBranchLockfile", "true\n"),
        ("mergeGitBranchLockfiles", "true\n"),
        ("lockfile.perBranch.enabled", "true\n"),
        ("lockfile.perBranch.merge", "true\n"),
    ] {
        pnpm_in(&workspace)
            .with_args(["config", "get", key])
            .assert()
            .success()
            .stdout(expected);
    }
    let dirty = fs::read_to_string(&path).unwrap();
    let output = pnpm_in(&workspace)
        .with_args(["config", "set", "--location=project", "gitBranchLockfile", "false"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let message = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(message.contains("lockfile.perBranch.enabled"), "{message}");
    assert_eq!(fs::read_to_string(&path).unwrap(), dirty);
    pnpm_in(&workspace)
        .with_args(["config", "delete", "--location=project", "lockfile.perBranch.enabled"])
        .assert()
        .success();
    let saved: serde_json::Value =
        serde_saphyr::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved, serde_json::json!({"lockfile": {"perBranch": {"merge": true}}}));
    drop(root);
}

#[test]
fn global_lockfile_exclude_links_applies_and_guards_its_flat_setting() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let config_home = root.path().join("xdg-config");
    let command = || pnpm_in(&workspace).with_env("XDG_CONFIG_HOME", &config_home);
    command()
        .with_args(["config", "set", "-g", "lockfile.excludeLinks", "true"])
        .assert()
        .success();
    for key in ["excludeLinksFromLockfile", "lockfile.excludeLinks"] {
        let output = command()
            .with_args(["config", "get", key])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "true\n", "{key}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("ignored"), "{output:?}");
    }
    let refused = command()
        .with_args(["config", "set", "-g", "lockfile.dir", "./lock"])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let refused = command()
        .with_args(["config", "set", "-g", "excludeLinksFromLockfile", "false"])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    drop(root);
}

#[test]
fn setting_a_whole_lockfile_section_respects_settings_owned_by_another_file() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let included = workspace.join("lockfile.yaml");
    let original = "lockfile:\n  shared: false\n";
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "include:\n  ./lockfile.yaml: [lockfile]\nlockfileDir: ./lock\n",
    )
    .unwrap();
    fs::write(&included, original).unwrap();
    let set_lockfile = |section: &str| {
        pnpm_in(&workspace)
            .with_args(["config", "set", "--location=project", "--json", "lockfile", section])
            .output()
            .unwrap()
    };
    let refused = set_lockfile(r#"{"dir":"config/lock"}"#);
    assert!(!refused.status.success(), "{refused:?}");
    assert_eq!(fs::read_to_string(&included).unwrap(), original);
    let accepted = set_lockfile(r#"{"shared":true}"#);
    assert!(accepted.status.success(), "{accepted:?}");
    pnpm_in(&workspace)
        .with_args(["config", "get", "sharedWorkspaceLockfile"])
        .assert()
        .success()
        .stdout("true\n");
    drop(root);
}

#[test]
fn virtual_store_field_applies_and_guards_its_flat_settings() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let included = workspace.join("config/layout.yaml");
    fs::create_dir(workspace.join("config")).unwrap();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "include:\n  ./config/layout.yaml: [virtualStore]\n",
    )
    .unwrap();
    fs::write(&included, "virtualStore:\n  type: global\n").unwrap();
    for (key, value) in [("virtualStore.dir", "store"), ("virtualStore.dirMaxLength", "50")] {
        pnpm_in(&workspace)
            .with_args(["config", "set", "--location=project", key, value])
            .assert()
            .success();
    }
    let text = fs::read_to_string(&included).unwrap();
    let saved: serde_json::Value = serde_saphyr::from_str(&text).unwrap();
    assert_eq!(saved["virtualStore"]["dir"], "../store", "{text}");
    for (key, expected) in [
        ("virtualStoreType", "global\n"),
        ("enableGlobalVirtualStore", "true\n"),
        ("virtualStoreDir", "store\n"),
        ("virtualStoreDirMaxLength", "50\n"),
    ] {
        pnpm_in(&workspace)
            .with_args(["config", "get", key])
            .assert()
            .success()
            .stdout(expected);
    }

    let path = workspace.join("pnpm-workspace.yaml");
    fs::write(&path, &text).unwrap();
    for (key, value, nested) in [
        ("virtualStoreType", "project", "virtualStore.type"),
        ("enableGlobalVirtualStore", "false", "virtualStore.type"),
        ("virtualStoreDir", "other", "virtualStore.dir"),
    ] {
        let refused = pnpm_in(&workspace)
            .with_args(["config", "set", "--location=project", key, value])
            .output()
            .unwrap();
        assert!(!refused.status.success(), "{key}");
        let message = String::from_utf8_lossy(&refused.stderr);
        assert!(message.contains(nested), "{message}");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    drop(root);
}

#[test]
fn a_scalar_virtual_store_guards_the_type_and_grows_into_a_section() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    let set = |key: &str, value: &str| {
        pnpm_in(&workspace)
            .with_args(["config", "set", "--location=project", key, value])
            .output()
            .unwrap()
    };
    assert!(set("virtualStore", "global").status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), "virtualStore: global\n");
    assert!(!set("virtualStore", "shared").status.success());
    for (key, value) in [("virtualStoreType", "project"), ("enableGlobalVirtualStore", "false")] {
        let refused = set(key, value);
        assert!(!refused.status.success(), "{key}");
        assert!(String::from_utf8_lossy(&refused.stderr).contains("virtualStore"), "{refused:?}");
    }
    assert!(set("virtualStore.dir", "store").status.success());
    let text = fs::read_to_string(&path).unwrap();
    let saved: serde_json::Value = serde_saphyr::from_str(&text).unwrap();
    assert_eq!(saved, serde_json::json!({"virtualStore": {"type": "global", "dir": "store"}}));
    pnpm_in(&workspace)
        .with_args(["config", "get", "virtualStoreType"])
        .assert()
        .success()
        .stdout("global\n");
    drop(root);
}

#[test]
fn a_scalar_virtual_store_of_global_packages_grows_into_a_section() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let config_home = root.path().join("xdg-config");
    let path = config_home.join("pnpm/config.yaml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "globalPackagesConfig:\n  virtualStore: global\n").unwrap();
    pnpm_in(&workspace)
        .with_env("XDG_CONFIG_HOME", &config_home)
        .with_args(["config", "set", "-g", "globalPackagesConfig.virtualStore.dir", "store"])
        .assert()
        .success();
    let text = fs::read_to_string(&path).unwrap();
    let saved: serde_json::Value = serde_saphyr::from_str(&text).unwrap();
    assert_eq!(
        saved,
        serde_json::json!({"globalPackagesConfig": {"virtualStore": {"type": "global", "dir": "store"}}}),
    );
    drop(root);
}

#[test]
fn scripts_fields_apply_and_guard_their_flat_settings() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    let run = |args: &[&str]| {
        pnpm_in(&workspace)
            .with_args(["config"])
            .with_args(args)
            .output()
            .unwrap()
    };
    for (key, value) in [
        ("scripts.concurrency", "3"),
        ("scripts.prePost", "false"),
        ("scripts.shell", "bash"),
        ("scripts.verifyDeps", "false"),
    ] {
        let set = run(&["set", "--location=project", key, value]);
        assert!(set.status.success(), "{set:?}");
    }
    assert!(
        !run(&["set", "--location=project", "scripts.concurrency", "many"])
            .status
            .success(),
    );
    for (key, expected) in [
        ("workspaceConcurrency", "3\n"),
        ("scripts.concurrency", "3\n"),
        ("scripts.prePost", "false\n"),
        ("scriptShell", "bash\n"),
        ("scripts.verifyDeps", "false\n"),
        ("scripts.nodeOptions", "undefined\n"),
    ] {
        assert_eq!(String::from_utf8_lossy(&run(&["get", key]).stdout), expected, "{key}");
    }
    let section: serde_json::Value =
        serde_json::from_slice(&run(&["get", "scripts"]).stdout).unwrap();
    assert_eq!(
        section,
        serde_json::json!({"concurrency": 3, "prePost": false, "shell": "bash", "verifyDeps": false}),
    );

    for text in ["scripts:\n  shell: bash\n", "scripts:\n  shell: null\n"] {
        fs::write(&path, text).unwrap();
        let refused = run(&["set", "--location=project", "scriptShell", "zsh"]);
        assert!(!refused.status.success(), "{text}");
        assert!(String::from_utf8_lossy(&refused.stderr).contains("scripts.shell"), "{refused:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    drop(root);
}

#[test]
fn the_global_config_refuses_project_only_scripts_fields() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let config_home = root.path().join("xdg-config");
    let set = |args: &[&str]| {
        pnpm_in(&workspace)
            .with_env("XDG_CONFIG_HOME", &config_home)
            .with_args(["config", "set", "-g"])
            .with_args(args)
            .output()
            .unwrap()
    };
    for args in [
        &["scripts.concurrency", "3"][..],
        &["scripts.prePost", "false"],
        &["--json", "scripts.required", r#"["build"]"#],
        &["--json", "scripts", r#"{"shell":"bash","required":["build"]}"#],
    ] {
        let refused = set(args);
        assert!(!refused.status.success(), "{args:?}");
        assert!(String::from_utf8_lossy(&refused.stderr).contains("scripts."), "{refused:?}");
    }
    let accepted = set(&["scripts.shell", "bash"]);
    assert!(accepted.status.success(), "{accepted:?}");
    let text = fs::read_to_string(config_home.join("pnpm/config.yaml")).unwrap();
    assert_eq!(text, "scripts:\n  shell: bash\n");
    drop(root);
}
