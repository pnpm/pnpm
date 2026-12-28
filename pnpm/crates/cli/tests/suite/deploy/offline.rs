use super::{
    deployed_package_version,
    pnpm_cmd,
};
use crate::_utils::append_workspace_yaml_key;
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_lockfile::Lockfile;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::fs;

#[test]
fn offline_deploy_reuses_source_lockfile_without_metadata() {
    for mode in ["shared", "separate", "legacy"] {
        for alias in ["@pnpm.e2e/foo", "aliased"] {
            let fixture = CommandTempCwd::init().add_mocked_registry();
            let workspace = &fixture.workspace;
            append_workspace_yaml_key(workspace, "packages", "\n  - .");
            append_workspace_yaml_key(workspace, "sharedWorkspaceLockfile", mode != "separate");
            append_workspace_yaml_key(workspace, "trustLockfile", true);
            append_workspace_yaml_key(workspace, "ignoreScripts", true);
            let specifier =
                if alias == "aliased" { "npm:@pnpm.e2e/foo@^100.0.0" } else { "^100.0.0" };
            fs::write(
                workspace.join("package.json"),
                serde_json::to_vec(&serde_json::json!({
                    "name": "app", "version": "1.0.0", "dependencies": { alias: specifier },
                }))
                .unwrap(),
            )
            .unwrap();
            pnpm_cmd(workspace)
                .with_arg("install")
                .assert()
                .success();
            let lockfile = fs::read(workspace.join(Lockfile::FILE_NAME)).unwrap();
            fs::remove_dir_all(&fixture.npmrc_info.cache_dir).unwrap();
            pnpm_cmd(workspace)
                .with_args(["install", "--offline", "--frozen-lockfile"])
                .assert()
                .success();
            let mut deploy = pnpm_cmd(workspace)
                .with_args(["--filter=.", "deploy", "out", "--offline", "--frozen-lockfile"]);
            if mode == "legacy" {
                deploy = deploy.with_arg("--legacy");
            }
            deploy.assert().success();
            assert_eq!(deployed_package_version(&workspace.join("out"), alias), "100.1.0");
            assert_eq!(fs::read(workspace.join(Lockfile::FILE_NAME)).unwrap(), lockfile);
        }
    }
}

#[test]
fn offline_legacy_deploy_reuses_registry_dependencies_of_workspace_projects() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace.join("workspace (old)");
    fs::create_dir_all(workspace).unwrap();
    for name in [".npmrc", "pnpm-workspace.yaml"] {
        let config = fs::read_to_string(fixture.workspace.join(name)).unwrap();
        fs::write(workspace.join(name), config.replace("../pacquet-", "../../pacquet-")).unwrap();
    }
    super::write_workspace(workspace, false);
    append_workspace_yaml_key(workspace, "trustLockfile", true);
    append_workspace_yaml_key(workspace, "ignoreScripts", true);
    let lib_path = workspace.join("packages/lib/package.json");
    let mut lib: serde_json::Value = serde_json::from_slice(&fs::read(&lib_path).unwrap()).unwrap();
    lib["dependencies"] = serde_json::json!({ "@pnpm.e2e/pkg-with-1-dep": "100.0.0" });
    fs::write(&lib_path, serde_json::to_vec(&lib).unwrap()).unwrap();
    pnpm_cmd(workspace)
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(&fixture.npmrc_info.cache_dir).unwrap();
    pnpm_cmd(workspace)
        .with_args(["--filter=app", "deploy", "out", "--legacy", "--offline", "--frozen-lockfile"])
        .assert()
        .success();
    fs::rename(workspace.join("packages"), workspace.join("source-packages")).unwrap();
    std::process::Command::new("node")
        .with_current_dir(workspace.join("out"))
        .with_args(["-p", "require(require.resolve('@pnpm.e2e/pkg-with-1-dep/package.json', { paths: [require.resolve('lib/package.json')] })).version"])
        .assert().success().stdout("100.0.0\n");
}

#[test]
fn offline_deploy_reuses_locked_optional_peer_bindings() {
    for mode in ["shared", "separate", "legacy"] {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        append_workspace_yaml_key(workspace, "packages", "\n  - .");
        append_workspace_yaml_key(workspace, "sharedWorkspaceLockfile", mode != "separate");
        append_workspace_yaml_key(workspace, "autoInstallPeers", true);
        append_workspace_yaml_key(workspace, "trustLockfile", true);
        append_workspace_yaml_key(workspace, "ignoreScripts", true);
        fs::write(
            workspace.join("package.json"),
            serde_json::to_vec(&serde_json::json!({
                "name": "app",
                "version": "1.0.0",
                "devDependencies": {
                    "@pnpm.e2e/optional-peer-c-host": "1.0.0",
                    "@pnpm.e2e/abc-regular-deps": "1.0.0",
                },
            }))
            .unwrap(),
        )
        .unwrap();
        pnpm_cmd(workspace)
            .with_arg("install")
            .assert()
            .success();
        let lockfile = fs::read_to_string(workspace.join(Lockfile::FILE_NAME)).unwrap();
        fs::remove_dir_all(&fixture.npmrc_info.cache_dir).unwrap();
        let mut deploy = pnpm_cmd(workspace)
            .with_args(["--filter=.", "deploy", "out", "--offline", "--frozen-lockfile"]);
        if mode == "legacy" {
            deploy = deploy.with_arg("--legacy");
        }
        deploy.assert().success();
        assert_eq!(fs::read_to_string(workspace.join(Lockfile::FILE_NAME)).unwrap(), lockfile);
        fs::rename(workspace.join("node_modules"), workspace.join("source_modules")).unwrap();
        std::process::Command::new("node")
            .with_current_dir(workspace.join("out"))
            .with_args(["-p", "require(require.resolve('@pnpm.e2e/peer-c/package.json', { paths: [require.resolve('@pnpm.e2e/optional-peer-c-host/package.json')] })).version"])
            .assert().success().stdout("1.0.0\n");
    }
}

#[test]
fn offline_deploy_reuses_locked_dependencies_of_auto_installed_peers() {
    for mode in ["shared", "separate", "legacy"] {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        append_workspace_yaml_key(workspace, "packages", "\n  - .");
        append_workspace_yaml_key(workspace, "sharedWorkspaceLockfile", mode != "separate");
        append_workspace_yaml_key(workspace, "autoInstallPeers", true);
        append_workspace_yaml_key(workspace, "trustLockfile", true);
        append_workspace_yaml_key(workspace, "ignoreScripts", true);
        fs::write(
            workspace.join("package.json"),
            serde_json::to_vec(&serde_json::json!({
                "name": "app",
                "version": "1.0.0",
                "devDependencies": { "@pnpm.e2e/has-pkg-with-1-dep-peer": "1.0.0" },
            }))
            .unwrap(),
        )
        .unwrap();
        pnpm_cmd(workspace)
            .with_arg("install")
            .assert()
            .success();
        let lockfile = fs::read_to_string(workspace.join(Lockfile::FILE_NAME)).unwrap();
        fs::remove_dir_all(&fixture.npmrc_info.cache_dir).unwrap();
        let mut deploy = pnpm_cmd(workspace)
            .with_args(["--filter=.", "deploy", "out", "--offline", "--frozen-lockfile"]);
        if mode == "legacy" {
            deploy = deploy.with_arg("--legacy");
        }
        deploy.assert().success();
        let source = fs::read_to_string(workspace.join(Lockfile::FILE_NAME)).unwrap();
        let deployed =
            fs::read_to_string(workspace.join("out/node_modules/.pnpm/lock.yaml")).unwrap();
        eprintln!("MODE: {mode}\nBEFORE:\n{lockfile}\nAFTER:\n{source}\nDEPLOYED:\n{deployed}\n");
        assert_eq!(source, lockfile);
        assert_eq!(snapshots_of(&deployed), snapshots_of(&lockfile), "mode: {mode}");
    }
}

#[test]
fn offline_legacy_deploy_reuses_optional_peer_bindings_of_workspace_projects() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    super::write_workspace(workspace, false);
    append_workspace_yaml_key(workspace, "autoInstallPeers", true);
    append_workspace_yaml_key(workspace, "trustLockfile", true);
    append_workspace_yaml_key(workspace, "ignoreScripts", true);
    let lib_path = workspace.join("packages/lib/package.json");
    let mut lib: serde_json::Value = serde_json::from_slice(&fs::read(&lib_path).unwrap()).unwrap();
    lib["dependencies"] = serde_json::json!({
        "@pnpm.e2e/optional-peer-c-host": "1.0.0",
        "@pnpm.e2e/abc-regular-deps": "1.0.0",
    });
    fs::write(&lib_path, serde_json::to_vec(&lib).unwrap()).unwrap();
    pnpm_cmd(workspace)
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(&fixture.npmrc_info.cache_dir).unwrap();
    pnpm_cmd(workspace)
        .with_args(["--filter=app", "deploy", "out", "--legacy", "--offline", "--frozen-lockfile"])
        .assert()
        .success();
    fs::rename(workspace.join("packages"), workspace.join("source-packages")).unwrap();
    fs::rename(workspace.join("node_modules"), workspace.join("source_modules")).unwrap();
    std::process::Command::new("node")
        .with_current_dir(workspace.join("out"))
        .with_args(["-p", "const lib = require.resolve('lib/package.json'); const host = require.resolve('@pnpm.e2e/optional-peer-c-host/package.json', { paths: [lib] }); require(require.resolve('@pnpm.e2e/peer-c/package.json', { paths: [host] })).version"])
        .assert().success().stdout("1.0.0\n");
}

/// An optional dependency this platform skips is never fetched into the
/// store. One is skipped behind a regular dependency and declares a peer.
/// The other is a direct dependency whose own dependency declares a peer.
#[test]
fn offline_deploy_keeps_locked_optional_dependencies_missing_from_the_store() {
    for mode in ["shared", "separate", "legacy"] {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        append_workspace_yaml_key(workspace, "packages", "\n  - .");
        append_workspace_yaml_key(workspace, "sharedWorkspaceLockfile", mode != "separate");
        append_workspace_yaml_key(workspace, "trustLockfile", true);
        append_workspace_yaml_key(workspace, "ignoreScripts", true);
        fs::write(
            workspace.join("package.json"),
            serde_json::to_vec(&serde_json::json!({
                "name": "app",
                "version": "1.0.0",
                "dependencies": { "@pnpm.e2e/has-optional-dep-with-peer": "1.0.0" },
                "optionalDependencies": {
                    "@pnpm.e2e/not-compatible-with-any-os-and-has-dep-with-peer": "1.0.0",
                },
            }))
            .unwrap(),
        )
        .unwrap();
        pnpm_cmd(workspace)
            .with_arg("install")
            .assert()
            .success();
        let lockfile = fs::read_to_string(workspace.join(Lockfile::FILE_NAME)).unwrap();
        fs::remove_dir_all(&fixture.npmrc_info.cache_dir).unwrap();
        let mut deploy = pnpm_cmd(workspace)
            .with_args(["--filter=.", "deploy", "out", "--offline", "--frozen-lockfile"]);
        if mode == "legacy" {
            deploy = deploy.with_arg("--legacy");
        }
        deploy.assert().success();
        let source = fs::read_to_string(workspace.join(Lockfile::FILE_NAME)).unwrap();
        let deployed =
            fs::read_to_string(workspace.join("out/node_modules/.pnpm/lock.yaml")).unwrap();
        eprintln!("MODE: {mode}\nBEFORE:\n{lockfile}\nAFTER:\n{source}\nDEPLOYED:\n{deployed}\n");
        assert_eq!(source, lockfile);
        assert_eq!(snapshots_of(&deployed), snapshots_of(&lockfile), "mode: {mode}");
        let mut virtual_store = super::virtual_store_entries(&workspace.join("out"));
        virtual_store.sort();
        assert_eq!(
            virtual_store,
            [
                "@pnpm.e2e+has-optional-dep-with-peer@1.0.0",
                "@pnpm.e2e+peer-c@1.0.0",
                "lock.yaml",
                "node_modules",
            ],
            "mode: {mode}",
        );
    }
}

fn snapshots_of(lockfile: &str) -> &str {
    lockfile.split_once("\nsnapshots:\n").expect("the lockfile has snapshots").1
}
