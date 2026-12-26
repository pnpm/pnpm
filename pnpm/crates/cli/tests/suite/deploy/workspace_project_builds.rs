use super::{
    pnpm_cmd,
    write_project,
};
use crate::_utils::append_workspace_yaml_key;
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use std::{
    fs,
    path::Path,
};

const BUILD_SCRIPT: &str = r#"node -e "require('fs').writeFileSync('built.txt', '1')""#;

fn write_workspace_with_built_lib(workspace: &Path) {
    append_workspace_yaml_key(workspace, "packages", "\n  - packages/*");
    write_project(
        workspace,
        "app",
        &serde_json::json!({
            "name": "app", "version": "1.0.0", "dependencies": { "lib": "workspace:*" },
        }),
    );
    write_project(
        workspace,
        "lib",
        &serde_json::json!({
            "name": "lib", "version": "1.0.0", "scripts": { "postinstall": BUILD_SCRIPT },
        }),
    );
}

/// The source install runs the project's build, and the deploy copies the
/// project's files, so the output is removed to observe the deploy's build.
fn remove_source_build_output(workspace: &Path) {
    fs::remove_file(workspace.join("packages/lib/built.txt")).unwrap();
}

#[test]
fn deploy_builds_a_workspace_project_it_converts_to_a_file_dependency() {
    for deploy_args in
        [["--config.node-linker=isolated"], ["--config.node-linker=hoisted"], ["--legacy"]]
    {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;
        write_workspace_with_built_lib(&workspace);

        pnpm_cmd(&workspace)
            .with_arg("install")
            .assert()
            .success();
        remove_source_build_output(&workspace);
        pnpm_cmd(&workspace)
            .with_args(["--filter", "app", "deploy", "--prod"])
            .with_args(deploy_args)
            .with_arg("out")
            .assert()
            .success();

        assert!(
            workspace.join("out/node_modules/lib/built.txt").exists(),
            "the deployed workspace project should run its build with {deploy_args:?}",
        );
        drop((root, mock_instance));
    }
}

#[test]
fn rebuild_in_a_deploy_target_runs_without_the_source_workspace() {
    for (node_linker, changed_build_key) in
        [("isolated", false), ("hoisted", false), ("isolated", true), ("hoisted", true)]
    {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;
        write_workspace_with_built_lib(&workspace);
        let node_linker_arg = format!("--config.node-linker={node_linker}");

        pnpm_cmd(&workspace)
            .with_arg("install")
            .assert()
            .success();
        pnpm_cmd(&workspace)
            .with_args(["--filter", "app", "deploy", "--prod", &node_linker_arg, "out"])
            .assert()
            .success();
        let deployed_build_output = workspace.join("out/node_modules/lib/built.txt");
        fs::remove_file(&deployed_build_output).unwrap();
        fs::remove_dir_all(workspace.join("packages/lib")).unwrap();
        if changed_build_key {
            append_workspace_yaml_key(
                &workspace.join("out"),
                "sideEffectsCache",
                "\n  key:\n    env:\n      - BUILD_TARGET",
            );
        }

        pnpm_cmd(&workspace.join("out"))
            .with_args(["rebuild", &node_linker_arg])
            .with_env("BUILD_TARGET", "other")
            .assert()
            .success();

        assert!(
            deployed_build_output.exists(),
            "the rebuild should run the deployed copy's build with {node_linker}, \
             changed build key: {changed_build_key}",
        );
        drop((root, mock_instance));
    }
}

#[test]
fn deploy_keeps_an_explicit_denial_of_a_workspace_project_build() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_with_built_lib(&workspace);
    append_workspace_yaml_key(&workspace, "allowBuilds", "{ lib: false }");

    pnpm_cmd(&workspace)
        .with_arg("install")
        .assert()
        .success();
    remove_source_build_output(&workspace);
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod", "out"])
        .assert()
        .success();

    assert!(!workspace.join("out/node_modules/lib/built.txt").exists());
    let deployed_workspace_manifest =
        fs::read_to_string(workspace.join("out/pnpm-workspace.yaml")).unwrap();
    assert!(
        !deployed_workspace_manifest.contains("lib@file:"),
        "a denied project must not be approved by its dependency path:\n{deployed_workspace_manifest}",
    );
    drop((root, mock_instance));
}

fn write_workspace_with_built_publish_directory(workspace: &Path) {
    append_workspace_yaml_key(workspace, "packages", "\n  - packages/*");
    write_project(
        workspace,
        "app",
        &serde_json::json!({
            "name": "app", "version": "1.0.0", "dependencies": { "lib": "workspace:*" },
        }),
    );
    write_project(
        workspace,
        "lib",
        &serde_json::json!({
            "name": "lib", "version": "1.0.0", "publishConfig": { "directory": "dist" },
        }),
    );
    let publish_directory = workspace.join("packages/lib/dist");
    fs::create_dir_all(&publish_directory).unwrap();
    fs::write(
        publish_directory.join("package.json"),
        serde_json::json!({
            "name": "lib", "version": "1.0.0", "scripts": { "postinstall": BUILD_SCRIPT },
        })
        .to_string(),
    )
    .unwrap();
}

#[test]
fn deploy_builds_the_publish_directory_of_a_workspace_project() {
    for deploy_args in
        [["--config.node-linker=isolated"], ["--config.node-linker=hoisted"], ["--legacy"]]
    {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;
        write_workspace_with_built_publish_directory(&workspace);

        pnpm_cmd(&workspace)
            .with_arg("install")
            .assert()
            .success();
        pnpm_cmd(&workspace)
            .with_args(["--filter", "app", "deploy", "--prod"])
            .with_args(deploy_args)
            .with_arg("out")
            .assert()
            .success();

        assert!(
            workspace.join("out/node_modules/lib/built.txt").exists(),
            "the deployed publish directory should run its build with {deploy_args:?}",
        );
        drop((root, mock_instance));
    }
}
