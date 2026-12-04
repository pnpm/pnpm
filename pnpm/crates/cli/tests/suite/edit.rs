use super::_utils::{
    append_workspace_yaml_key,
    enable_gvs_in_workspace_yaml,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::{
    fs,
    process::Command,
};

fn pacquet(workspace: &std::path::Path) -> Command {
    Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(workspace)
}

#[test]
fn edit_fails_without_package_name() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let output = pacquet(&workspace)
        .with_arg("edit")
        .output()
        .expect("run pacquet edit");

    assert!(!output.status.success(), "edit without args should fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("required arguments were not provided"),
        "should show error about missing package name: {stderr}",
    );
    drop(root);
}

#[test]
fn edit_help_succeeds() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let output = pacquet(&workspace)
        .with_args(["edit", "--help"])
        .output()
        .expect("run pacquet edit --help");
    assert!(output.status.success(), "edit --help should succeed");
    drop(root);
}

#[test]
fn edit_dependency_successfully() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "is-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let pkg_dir = workspace.join("node_modules/is-positive");
    let index_js = pkg_dir.join("index.js");
    assert!(index_js.exists());

    let dummy_editor = r#"node -e "const fs = require('fs'); fs.writeFileSync(require('path').join(process.argv[1], 'index.js'), 'module.exports = () => \"modified\";');""#;

    let cmd = pacquet(&workspace).with_env("EDITOR", dummy_editor);
    cmd.with_args(["edit", "is-positive"])
        .assert()
        .success();

    let content = fs::read_to_string(&index_js).unwrap();
    assert!(content.contains("modified"));

    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_opens_nested_dependency_in_isolated_layout() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
            },
        })
        .to_string(),
    )
    .unwrap();
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let nested_package = "@pnpm.e2e/pkg-with-1-dep/@pnpm.e2e/dep-of-pkg-with-1-dep";
    let package_dir =
        dunce::canonicalize(workspace.join("node_modules/@pnpm.e2e/pkg-with-1-dep")).unwrap();
    let nested_package_dir = package_dir
        .ancestors()
        .find(|ancestor| {
            ancestor
                .file_name()
                .is_some_and(|name| name == "node_modules")
        })
        .unwrap()
        .join("@pnpm.e2e/dep-of-pkg-with-1-dep");
    let command = pacquet(&workspace);
    command
        .with_args([
            "edit",
            nested_package,
            "--editor",
            r#"node -e "require('fs').writeFileSync(process.argv[1]+'/edited','yes')""#,
        ])
        .assert()
        .success();
    assert_eq!(fs::read_to_string(nested_package_dir.join("edited")).unwrap(), "yes");

    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_uses_active_workspace_member_modules() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/foo": "100.0.0",
            },
        })
        .to_string(),
    )
    .unwrap();
    let member_dir = workspace.join("packages/app");
    fs::create_dir_all(&member_dir).unwrap();
    fs::write(
        member_dir.join("package.json"),
        serde_json::json!({
            "name": "app",
            "dependencies": {
                "@pnpm.e2e/bar": "100.0.0",
            },
        })
        .to_string(),
    )
    .unwrap();
    append_workspace_yaml_key(&workspace, "packages", "\n  - 'packages/app'");
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let member_package_dir = member_dir.join("node_modules/@pnpm.e2e/bar");
    let output = pacquet(&member_dir)
        .with_args([
            "edit",
            "@pnpm.e2e/bar",
            "--editor",
            r#"node -e "require('fs').writeFileSync(process.argv[1]+'/edited','yes')""#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(fs::read_to_string(member_package_dir.join("edited")).unwrap(), "yes");
    assert!(!workspace.join("node_modules/@pnpm.e2e/bar/edited").exists());

    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_dependency_fails_with_invalid_editor() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "is-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let cmd = pacquet(&workspace).with_env("EDITOR", "non_existent_editor_command_xyz");
    let output = cmd
        .with_args(["edit", "is-positive"])
        .output()
        .unwrap();

    assert!(!output.status.success(), "edit must fail when editor is invalid");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Failed to execute editor command"),
        "stderr should contain editor execution failure: {stderr}",
    );

    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_rejects_project_local_editor() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "virtualStoreType: project\n").unwrap();
    fs::write(workspace.join("package.json"), r#"{"name":"test-project"}"#).unwrap();
    let package_dir = workspace.join("node_modules/test-dependency");
    fs::create_dir_all(&package_dir).unwrap();
    fs::write(package_dir.join("package.json"), r#"{"name":"test-dependency"}"#).unwrap();
    let executable = workspace.join(if cfg!(windows) {
        "pnpm-edit-project-editor.cmd"
    } else {
        "pnpm-edit-project-editor"
    });
    fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let output = pacquet(&workspace)
        .with_args(["edit", "test-dependency", "--editor", "pnpm-edit-project-editor"])
        .with_env("PATH", &workspace)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("outside the project was found"), "{stderr}");
    drop(root);
}

#[test]
fn edit_fails_for_package_that_is_not_installed() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "is-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let output = pacquet(&workspace)
        .with_args(["edit", "missing-dependency"])
        .output()
        .unwrap();
    assert!(!output.status.success(), "edit must fail for missing package");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Could not find package"), "{stderr}");

    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_rejects_path_traversal() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{"name":"test-project"}"#).unwrap();
    for traversal in ["../outside", "foo/../bar", "..", r"..\outside", r"foo\..\bar"] {
        let output = pacquet(&workspace)
            .with_args(["edit", traversal])
            .output()
            .unwrap();
        assert!(!output.status.success(), "edit {traversal} must fail");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("Invalid package path segment"), "{traversal}: {stderr}");
    }
    drop(root);
}

#[test]
fn edit_flag_editor_overrides_env_and_accepts_arguments() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "is-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let dummy_editor = r#"node -e "const fs = require('fs'); fs.writeFileSync(require('path').join(process.argv[1], 'index.js'), 'module.exports = () => \"flag-edited\";');""#;
    let cmd = pacquet(&workspace).with_env("EDITOR", "non_existent_editor_command_xyz");
    cmd.with_args(["edit", "is-positive", "--editor", dummy_editor])
        .assert()
        .success();

    let content = fs::read_to_string(workspace.join("node_modules/is-positive/index.js")).unwrap();
    assert!(content.contains("flag-edited"), "{content}");

    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_fails_when_editor_exits_non_zero() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "is-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let cmd = pacquet(&workspace).with_env("EDITOR", r#"node -e "process.exit(1)""#);
    let output = cmd
        .with_args(["edit", "is-positive"])
        .output()
        .unwrap();
    assert!(!output.status.success(), "edit must fail on editor failure");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Editor command exited with failure status"), "{stderr}");

    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_fails_with_empty_editor() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "is-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let output = pacquet(&workspace)
        .with_args(["edit", "is-positive", "--editor", ""])
        .output()
        .unwrap();
    assert!(!output.status.success(), "edit must fail with empty editor");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("No editor command specified"), "{stderr}");

    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_uses_configured_editor() {
    for source in ["environment", "cli"] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        fs::write(workspace.join("pnpm-workspace.yaml"), "virtualStoreType: project\n").unwrap();
        fs::write(workspace.join("package.json"), r#"{"name":"test-project"}"#).unwrap();
        let package_dir = workspace.join("node_modules/test-dependency");
        fs::create_dir_all(&package_dir).unwrap();
        fs::write(package_dir.join("package.json"), r#"{"name":"test-dependency"}"#).unwrap();
        let editor = "pnpm-edit-configured-editor-missing";
        let command = pacquet(&workspace)
            .with_args(["edit", "test-dependency"])
            .with_env("EDITOR", "pnpm-edit-fallback-editor-missing");
        let mut command = match source {
            "environment" => command.with_env("PNPM_CONFIG_EDITOR", editor),
            "cli" => command.with_arg(format!("--config.editor={editor}")),
            _ => unreachable!(),
        };
        let output = command.output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains(editor), "{source}: {stderr}");
        drop(root);
    }
}

#[test]
fn edit_rejects_an_editor_from_the_workspace_manifest() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{"name":"test-project"}"#).unwrap();
    let package_dir = workspace.join("node_modules/test-dependency");
    fs::create_dir_all(&package_dir).unwrap();
    fs::write(package_dir.join("package.json"), r#"{"name":"test-dependency"}"#).unwrap();
    fs::write(workspace.join("pnpm-workspace.yaml"), "editor: ./tools/editor.sh\n").unwrap();
    let output = pacquet(&workspace)
        .with_args(["edit", "test-dependency"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("ERR_PNPM_WORKSPACE_EDITOR"), "{stderr}");
    drop(root);
}

#[test]
fn edit_opens_a_hoisted_nested_dependency() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
            },
        })
        .to_string(),
    )
    .unwrap();
    append_workspace_yaml_key(&workspace, "nodeLinker", " hoisted");
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let hoisted_dir = workspace.join("node_modules/@pnpm.e2e/dep-of-pkg-with-1-dep");
    assert!(hoisted_dir.is_dir(), "the nested dependency must be hoisted");
    let output = pacquet(&workspace)
        .with_args([
            "edit",
            "@pnpm.e2e/pkg-with-1-dep/@pnpm.e2e/dep-of-pkg-with-1-dep",
            "--editor",
            r#"node -e "require('fs').writeFileSync(process.argv[1]+'/edited','yes')""#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(fs::read_to_string(hoisted_dir.join("edited")).unwrap(), "yes");

    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_uses_the_member_modules_dir_setting() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(workspace.join("package.json"), r#"{"name":"root"}"#).unwrap();
    let member_dir = workspace.join("packages/app");
    fs::create_dir_all(&member_dir).unwrap();
    fs::write(
        member_dir.join("package.json"),
        serde_json::json!({
            "name": "app",
            "dependencies": {
                "@pnpm.e2e/bar": "100.0.0",
            },
        })
        .to_string(),
    )
    .unwrap();
    append_workspace_yaml_key(&workspace, "packages", "\n  - 'packages/app'");
    append_workspace_yaml_key(&workspace, "modulesDir", " www/modules");
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let member_package_dir = member_dir.join("www/modules/@pnpm.e2e/bar");
    assert!(member_package_dir.is_dir(), "the dependency must be installed under modulesDir");
    let output = pacquet(&member_dir)
        .with_args([
            "edit",
            "@pnpm.e2e/bar",
            "--editor",
            r#"node -e "require('fs').writeFileSync(process.argv[1]+'/edited','yes')""#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(fs::read_to_string(member_package_dir.join("edited")).unwrap(), "yes");

    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_rebuilds_an_aliased_dependency_and_preserves_store_content() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(workspace.join("package.json"), serde_json::json!({"dependencies": {"alias": "npm:@pnpm.e2e/install-script-example@1.0.0"}}).to_string()).unwrap();
    append_workspace_yaml_key(
        &workspace,
        "allowBuilds",
        "\n  '@pnpm.e2e/install-script-example': true",
    );
    append_workspace_yaml_key(&workspace, "packageImportMethod", "hardlink");
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let package_dir = workspace.join("node_modules/alias");
    let marker = package_dir.join("generated-by-install.js");
    assert!(marker.exists());
    fs::remove_file(&marker).unwrap();
    let original = fs::read(package_dir.join("package.json")).unwrap();
    let store_copy = root.path().join("store-copy.json");
    fs::hard_link(package_dir.join("package.json"), &store_copy).unwrap();
    let editor = r#"node -e "const fs = require('fs'); const p = require('path').join(process.argv[1], 'package.json'); fs.appendFileSync(p, '\n');""#;
    pacquet(&workspace)
        .with_args(["edit", "alias", "--editor", editor])
        .assert()
        .success();
    assert!(marker.exists(), "edit did not rebuild the aliased package");
    assert_eq!(fs::read(&store_copy).unwrap(), original);
    assert_ne!(fs::read(package_dir.join("package.json")).unwrap(), original);
    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_ignores_empty_editor_environment_values() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({"dependencies": {"is-positive": "1.0.0"}}).to_string(),
    )
    .unwrap();
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let editor = r#"node -e "require('fs').writeFileSync(require('path').join(process.argv[1], 'edited'), 'yes');""#;
    for empty in ["", "   "] {
        pacquet(&workspace)
            .with_args(["edit", "is-positive"])
            .with_env("EDITOR", empty)
            .with_env("VISUAL", editor)
            .assert()
            .success();
        let marker = workspace.join("node_modules/is-positive/edited");
        assert_eq!(fs::read_to_string(&marker).unwrap(), "yes");
        fs::remove_file(marker).unwrap();
    }
    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_rebuilds_only_the_selected_snapshot() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let package = "@pnpm.e2e/pre-and-postinstall-scripts-example";
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({"dependencies": {
            "first": format!("npm:{package}@1.0.0"), "second": format!("npm:{package}@2.0.0")
        }})
        .to_string(),
    )
    .unwrap();
    append_workspace_yaml_key(&workspace, "allowBuilds", format!("\n  '{package}': true"));
    append_workspace_yaml_key(&workspace, "sideEffectsCache", false);
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let first_bin = workspace.join("node_modules/first/generated-by-postinstall.js");
    let second_bin = workspace.join("node_modules/second/generated-by-postinstall.js");
    assert!(first_bin.exists());
    assert!(second_bin.exists());
    fs::remove_file(&first_bin).unwrap();
    fs::remove_file(&second_bin).unwrap();
    pacquet(&workspace)
        .with_args(["edit", "first", "--editor", r#"node -e "process.exit(0)""#])
        .assert()
        .success();
    assert!(first_bin.exists(), "the edited snapshot was not rebuilt");
    assert!(!second_bin.exists(), "the unedited snapshot was rebuilt");
    pacquet(&workspace)
        .with_args(["rebuild", package])
        .assert()
        .success();
    assert!(second_bin.exists(), "name-based rebuild no longer selected the other version");
    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_keeps_the_edit_when_an_optional_rebuild_fails() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let package = "@pnpm.e2e/pre-and-postinstall-scripts-example";
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({"optionalDependencies": {package: "1.0.0"}}).to_string(),
    )
    .unwrap();
    append_workspace_yaml_key(&workspace, "allowBuilds", format!("\n  '{package}': true"));
    append_workspace_yaml_key(&workspace, "sideEffectsCache", false);
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let script = workspace
        .join("node_modules")
        .join(package)
        .join("create.js");
    let editor = r#"node -e "require('fs').writeFileSync(require('path').join(process.argv[1], 'create.js'), 'process.exit(1)')""#;
    let output = pacquet(&workspace)
        .with_args(["edit", package, "--editor", editor])
        .output()
        .unwrap();
    assert!(!output.status.success(), "a failed rebuild must fail the edit");
    assert_eq!(fs::read_to_string(&script).unwrap(), "process.exit(1)");
    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_refuses_a_package_the_lockfile_no_longer_has() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let package = "@pnpm.e2e/foo";
    let manifest =
        |version: &str| serde_json::json!({"dependencies": {package: version}}).to_string();
    fs::write(workspace.join("package.json"), manifest("100.0.0")).unwrap();
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    fs::write(workspace.join("package.json"), manifest("100.1.0")).unwrap();
    pacquet(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let output = pacquet(&workspace)
        .with_args(["edit", package, "--editor", r#"node -e "process.exit(0)""#])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("ERR_PNPM_EDIT_OUTDATED_INSTALL"), "{stderr}");
    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_runs_a_build_script_added_in_the_editor() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let package = "@pnpm.e2e/foo";
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({"dependencies": {package: "100.0.0"}}).to_string(),
    )
    .unwrap();
    append_workspace_yaml_key(&workspace, "allowBuilds", format!("\n  '{package}': true"));
    append_workspace_yaml_key(&workspace, "sideEffectsCache", false);
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let editor = r#"node -e "const fs = require('fs'); const file = require('path').join(process.argv[1], 'package.json'); const manifest = JSON.parse(fs.readFileSync(file)); manifest.scripts = { postinstall: 'node -e \"require(\'fs\').writeFileSync(\'marker\', \'built\')\"' }; fs.writeFileSync(file, JSON.stringify(manifest))""#;
    pacquet(&workspace)
        .with_args(["edit", package, "--editor", editor])
        .assert()
        .success();
    let marker = workspace
        .join("node_modules")
        .join(package)
        .join("marker");
    assert_eq!(fs::read_to_string(marker).unwrap(), "built");
    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_rejects_shared_virtual_store_without_modifying_the_package() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({"dependencies": {"is-positive": "1.0.0"}}).to_string(),
    )
    .unwrap();
    enable_gvs_in_workspace_yaml(&workspace, "globalVirtualStoreDir: ../shared-store\n");
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let package = workspace.join("node_modules/is-positive");
    let original = fs::read(package.join("index.js")).unwrap();
    let known_link = workspace.join("index-link.js");
    fs::hard_link(package.join("index.js"), &known_link).unwrap();
    let editor = r#"node -e "require('fs').writeFileSync(require('path').join(process.argv[1], 'index.js'), 'edited');""#;
    let output = pacquet(&workspace)
        .with_args(["edit", "is-positive", "--editor", editor])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("shared virtual store"), "{stderr}");
    assert!(stderr.contains("pnpm patch"), "{stderr}");
    assert_eq!(fs::read(package.join("index.js")).unwrap(), original);
    assert!(
        same_file::is_same_file(package.join("index.js"), &known_link).unwrap(),
        "the refusal must leave the file linked",
    );
    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_does_not_publish_modified_files_to_the_shared_build_cache() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({"dependencies": {"@pnpm.e2e/install-script-example": "1.0.0"}})
            .to_string(),
    )
    .unwrap();
    append_workspace_yaml_key(
        &workspace,
        "allowBuilds",
        "\n  '@pnpm.e2e/install-script-example': true",
    );
    append_workspace_yaml_key(&workspace, "sideEffectsCache", true);
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let package = workspace.join("node_modules/@pnpm.e2e/install-script-example");
    let original = fs::read(package.join("create.js")).unwrap();
    let editor = r#"node -e "require('fs').writeFileSync(require('path').join(process.argv[1], 'create.js'), 'require(\"fs\").writeFileSync(\"generated-by-install.js\", \"edited\");');""#;
    pacquet(&workspace)
        .with_args(["edit", "@pnpm.e2e/install-script-example", "--editor", editor])
        .assert()
        .success();
    assert_eq!(fs::read_to_string(package.join("generated-by-install.js")).unwrap(), "edited");
    assert_ne!(fs::read(package.join("create.js")).unwrap(), original);
    let other = root.path().join("other-project");
    fs::create_dir(&other).unwrap();
    for name in ["package.json", "pnpm-workspace.yaml", ".npmrc"] {
        fs::copy(workspace.join(name), other.join(name)).unwrap();
    }
    pacquet(&other)
        .with_args(["install", "--offline"])
        .assert()
        .success();
    let other_package = other.join("node_modules/@pnpm.e2e/install-script-example");
    assert_eq!(fs::read(other_package.join("create.js")).unwrap(), original);
    assert_ne!(
        fs::read_to_string(other_package.join("generated-by-install.js")).unwrap(),
        "edited",
    );
    drop(npmrc_info);
    drop(root);
}

#[test]
fn edit_rejects_linked_workspace_dependencies() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nvirtualStoreType: project\n",
    )
    .unwrap();
    fs::create_dir_all(workspace.join("packages/linked")).unwrap();
    fs::write(
        workspace.join("packages/linked/package.json"),
        r#"{"name":"linked","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"linked":"workspace:*"}}"#)
        .unwrap();
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let output = pacquet(&workspace)
        .with_args(["edit", "linked", "--editor", "node -e 'process.exit(0)'"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("outside the expected"), "{stderr}");
    drop(root);
}

#[cfg(unix)]
#[test]
fn edit_preserves_an_unreadable_hardlink_when_detaching_fails() {
    use std::os::unix::fs::PermissionsExt;
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"is-positive":"1.0.0"}}"#)
        .unwrap();
    append_workspace_yaml_key(&workspace, "packageImportMethod", "hardlink");
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let package_file = workspace.join("node_modules/is-positive/index.js");
    let original = fs::read(&package_file).unwrap();
    let store_copy = root.path().join("store-copy.js");
    fs::hard_link(&package_file, &store_copy).unwrap();
    let permissions = fs::metadata(&package_file).unwrap().permissions();
    fs::set_permissions(&package_file, fs::Permissions::from_mode(0o000)).unwrap();
    // Privileged processes can read mode-000 files, so they cannot exercise this failure.
    if fs::File::open(&package_file).is_ok() {
        fs::set_permissions(&store_copy, permissions).unwrap();
        return;
    }
    let output = pacquet(&workspace)
        .with_args(["edit", "is-positive", "--editor", "node -e 'process.exit(0)'"])
        .output()
        .unwrap();
    fs::set_permissions(&store_copy, permissions).unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Failed to break store hard links"), "{stderr}");
    assert_eq!(fs::read(&package_file).unwrap(), original);
    assert_eq!(fs::read(&store_copy).unwrap(), original);
    drop(npmrc_info);
    drop(root);
}
