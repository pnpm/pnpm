use super::{
    pnpm_cmd,
    write_ambiguous_peer_workspace,
    write_peer_workspace,
    write_project,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_lockfile::{
    Lockfile,
    PkgName,
};
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use std::fs;

/// The workspace resolves `lib`'s peer from `lib`'s own devDependencies, which
/// a production deploy leaves behind. The deployed graph carries exactly one
/// resolution of that peer, so the synthesized snapshot can bind it.
#[test]
fn shared_lockfile_deploy_binds_a_singleton_peer_of_a_linked_workspace_package() {
    check_linked_workspace_peer(PeerDeclaration::Explicit);
}

#[test]
fn shared_lockfile_deploy_binds_a_metadata_only_optional_peer() {
    check_linked_workspace_peer(PeerDeclaration::MetadataOnly);
}

#[derive(Clone, Copy)]
enum PeerDeclaration {
    Explicit,
    MetadataOnly,
}

fn check_linked_workspace_peer(declaration: PeerDeclaration) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_workspace(&workspace);
    if matches!(declaration, PeerDeclaration::MetadataOnly) {
        let manifest_path = workspace.join("packages/lib/package.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        manifest
            .as_object_mut()
            .unwrap()
            .remove("peerDependencies");
        manifest["peerDependenciesMeta"] = serde_json::json!({
            "@pnpm.e2e/peer-a": { "optional": true },
        });
        write_project(&workspace, "lib", &manifest);
    }

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let deploy_dir = fs::canonicalize(root.path()).unwrap().join("deploy");
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod"])
        .with_arg(&deploy_dir)
        .assert()
        .success();

    let lib_real = fs::canonicalize(deploy_dir.join("node_modules/lib")).unwrap();
    let peer = lib_real
        .parent()
        .unwrap()
        .join("@pnpm.e2e/peer-a");
    assert!(peer.exists(), "the deployed workspace package should resolve its peer");
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fs::canonicalize(&peer).unwrap().join("package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["version"], "1.0.0");

    drop((root, mock_instance));
}

#[test]
fn shared_lockfile_deploy_binds_the_peer_of_a_workspace_package_linked_from_its_publish_directory()
{
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_workspace(&workspace);
    let lib_manifest = serde_json::json!({
        "name": "lib",
        "version": "1.0.0",
        "peerDependencies": { "@pnpm.e2e/peer-a": "*" },
    });
    let mut lib_root_manifest = lib_manifest.clone();
    lib_root_manifest["devDependencies"] = serde_json::json!({ "@pnpm.e2e/peer-a": "1.0.1" });
    lib_root_manifest["publishConfig"] = serde_json::json!({ "directory": "dist" });
    write_project(&workspace, "lib", &lib_root_manifest);
    fs::create_dir_all(workspace.join("packages/lib/dist")).unwrap();
    fs::write(workspace.join("packages/lib/dist/package.json"), lib_manifest.to_string()).unwrap();

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let deploy_dir = fs::canonicalize(root.path()).unwrap().join("deploy");
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod"])
        .with_arg(&deploy_dir)
        .assert()
        .success();

    let lib_real = fs::canonicalize(deploy_dir.join("node_modules/lib")).unwrap();
    let peer = lib_real
        .parent()
        .unwrap()
        .join("@pnpm.e2e/peer-a");
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fs::canonicalize(&peer).unwrap().join("package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["version"], "1.0.0");

    drop((root, mock_instance));
}

/// Deploy does not adjudicate peer ranges. Injecting the package binds the
/// consumer's version even when it falls outside the declared range (pnpm
/// treats that as a resolution-time warning) so the non-injected path binds
/// it too rather than inventing a stricter rule for linked packages.
#[test]
fn shared_lockfile_deploy_binds_a_singleton_peer_outside_the_declared_range() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_workspace(&workspace);
    write_project(
        &workspace,
        "lib",
        &serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "files": ["index.js"],
            // app pins 1.0.0, which does not satisfy this.
            "peerDependencies": { "@pnpm.e2e/peer-a": "1.0.1" },
        }),
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let deploy_dir = fs::canonicalize(root.path()).unwrap().join("deploy");
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod"])
        .with_arg(&deploy_dir)
        .assert()
        .success();

    let lib_real = fs::canonicalize(deploy_dir.join("node_modules/lib")).unwrap();
    let peer = lib_real
        .parent()
        .unwrap()
        .join("@pnpm.e2e/peer-a");
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fs::canonicalize(&peer).unwrap().join("package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["version"], "1.0.0");

    drop((root, mock_instance));
}

/// No ancestor of `lib` depends on its peer, and the deployed graph holds two
/// versions of it, so nothing says which one injecting `lib` would bind.
#[test]
fn shared_lockfile_deploy_refuses_a_linked_workspace_package_with_an_ambiguous_peer() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_ambiguous_peer_workspace(&workspace);
    write_project(
        &workspace,
        "other-v1-0-0",
        &serde_json::json!({
            "name": "other-v1-0-0",
            "version": "1.0.0",
            "files": ["index.js"],
            "dependencies": { "@pnpm.e2e/peer-a": "1.0.0" },
        }),
    );
    write_project(
        &workspace,
        "app",
        &serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "files": ["index.js"],
            "dependencies": {
                "lib": "workspace:*",
                "other": "workspace:*",
                "other-v1-0-0": "workspace:*",
            },
        }),
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let deploy_dir = fs::canonicalize(root.path()).unwrap().join("deploy");
    let output = pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod"])
        .with_arg(&deploy_dir)
        .output()
        .expect("run pacquet deploy");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    // The rendered wording is shared with the TypeScript CLI's
    // ERR_PNPM_DEPLOY_AMBIGUOUS_PEER; keep the two in step.
    for expected in [
        "ERR_PNPM_DEPLOY_AMBIGUOUS_PEER",
        "Workspace package 'lib' declares a peer dependency on '@pnpm.e2e/peer-a'",
        "more than one version (1.0.0, 1.0.1)",
        r#"Pin '@pnpm.e2e/peer-a' to a single version with an "overrides" entry"#,
    ] {
        assert!(stderr.contains(expected), "stderr should mention {expected}:\n{stderr}");
    }

    drop((root, mock_instance));
}

/// `lib`'s injected resolution matches its own importer, dev dependencies
/// included, so the injected workspace links it into `app`. The deploy binds
/// the peer to that shared resolution, even though `other` brings a second
/// version of the peer into the deployed graph.
#[test]
fn injected_workspace_deploy_binds_the_peer_of_a_deduped_workspace_package() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_ambiguous_peer_workspace(&workspace);
    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
        .unwrap()
        .replace("injectWorkspacePackages: false", "injectWorkspacePackages: true");
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml).unwrap();
    write_project(
        &workspace,
        "lib",
        &serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "files": ["index.js"],
            "peerDependencies": { "@pnpm.e2e/peer-a": "*" },
            "devDependencies": { "@pnpm.e2e/peer-a": "1.0.0" },
        }),
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let workspace_lockfile = Lockfile::load_wanted_from_dir(&workspace).unwrap().unwrap();
    let lib: PkgName = "lib".parse().unwrap();
    let lib_version =
        &workspace_lockfile.importers["packages/app"].dependencies.as_ref().unwrap()[&lib].version;
    assert_eq!(lib_version.to_string(), "link:../lib");
    let deploy_dir = fs::canonicalize(root.path()).unwrap().join("deploy");
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod"])
        .with_arg(&deploy_dir)
        .assert()
        .success();

    let lib_real = fs::canonicalize(deploy_dir.join("node_modules/lib")).unwrap();
    let peer = lib_real
        .parent()
        .unwrap()
        .join("@pnpm.e2e/peer-a");
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fs::canonicalize(&peer).unwrap().join("package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["version"], "1.0.0");

    drop((root, mock_instance));
}

/// A dev dependency that links outside the workspace cannot name a deployed
/// snapshot, so it never blocks the deploy: not as an unrelated dev dependency
/// of `lib`, not as `lib`'s peer, and not as the peer of `tool`, which the
/// deploy does not include.
#[test]
fn injected_workspace_deploy_ignores_external_dev_links_of_linked_workspace_packages() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_workspace(&workspace);
    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
        .unwrap()
        .replace("injectWorkspacePackages: false", "injectWorkspacePackages: true");
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml).unwrap();
    let external = root.path().join("external");
    fs::create_dir_all(&external).unwrap();
    fs::write(
        external.join("package.json"),
        serde_json::json!({ "name": "external", "version": "1.0.0" }).to_string(),
    )
    .unwrap();
    let external_link = format!("link:{}", external.display());
    write_project(
        &workspace,
        "lib",
        &serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "files": ["index.js"],
            "peerDependencies": { "@pnpm.e2e/peer-a": "*", "external": "*" },
            "devDependencies": {
                "@pnpm.e2e/peer-a": "1.0.0",
                "external": external_link,
                "other-external": external_link,
            },
        }),
    );
    write_project(
        &workspace,
        "tool",
        &serde_json::json!({
            "name": "tool",
            "version": "1.0.0",
            "peerDependencies": { "external": "*" },
            "devDependencies": { "external": external_link },
        }),
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let deploy_dir = fs::canonicalize(root.path()).unwrap().join("deploy");
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod"])
        .with_arg(&deploy_dir)
        .assert()
        .success();

    assert!(deploy_dir.join("node_modules/lib").exists());

    drop((root, mock_instance));
}

/// The remedy `ERR_PNPM_DEPLOY_AMBIGUOUS_PEER` suggests: collapsing the peer to
/// one version makes the binding unambiguous, so the deploy goes through
/// without injecting the workspace or falling back to the legacy implementation.
#[test]
fn an_override_collapsing_the_peer_unblocks_a_non_injected_deploy() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_ambiguous_peer_workspace(&workspace);
    let mut workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
    workspace_yaml.push_str("overrides:\n  '@pnpm.e2e/peer-a': 1.0.0\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml).unwrap();

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let deploy_dir = fs::canonicalize(root.path()).unwrap().join("deploy");
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod"])
        .with_arg(&deploy_dir)
        .assert()
        .success();

    let lib_real = fs::canonicalize(deploy_dir.join("node_modules/lib")).unwrap();
    let peer = lib_real
        .parent()
        .unwrap()
        .join("@pnpm.e2e/peer-a");
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fs::canonicalize(&peer).unwrap().join("package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["version"], "1.0.0");

    drop((root, mock_instance));
}

/// A peer that the package also declares as an optional dependency is already
/// bound. Re-binding it would copy it into the required map and quietly promote
/// it, changing what `--no-optional` and a failed fetch mean for it.
#[test]
fn shared_lockfile_deploy_keeps_an_optional_peer_optional() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_workspace(&workspace);
    write_project(
        &workspace,
        "lib",
        &serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "files": ["index.js"],
            "peerDependencies": { "@pnpm.e2e/peer-a": "*" },
            "optionalDependencies": { "@pnpm.e2e/peer-a": "1.0.0" },
        }),
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let deploy_dir = fs::canonicalize(root.path()).unwrap().join("deploy");
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod"])
        .with_arg(&deploy_dir)
        .assert()
        .success();

    let deploy_lockfile = Lockfile::load_wanted_from_dir(&deploy_dir).unwrap().unwrap();
    let peer: PkgName = "@pnpm.e2e/peer-a".parse().unwrap();
    let lib = deploy_lockfile.snapshots
        .as_ref()
        .expect("deploy snapshots")
        .iter()
        .find(|(key, _)| key.name.to_string() == "lib")
        .map(|(_, snapshot)| snapshot)
        .expect("the deployed lib snapshot");
    assert!(
        lib.optional_dependencies
            .as_ref()
            .is_some_and(|deps| deps.contains_key(&peer)),
        "the peer should stay in the optional map: {lib:#?}",
    );
    assert!(
        !lib.dependencies
            .as_ref()
            .is_some_and(|deps| deps.contains_key(&peer)),
        "the peer should not also be copied into the required map: {lib:#?}",
    );

    drop((root, mock_instance));
}

/// `--no-optional` clears the optional map before the binding step, so the
/// binder cannot see that the peer was already bound by an optional edge.
/// Re-binding it there would resurrect a dependency the flag excluded.
#[test]
fn shared_lockfile_deploy_does_not_resurrect_an_excluded_optional_peer() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_workspace(&workspace);
    write_project(
        &workspace,
        "lib",
        &serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "files": ["index.js"],
            "peerDependencies": { "@pnpm.e2e/peer-a": "*" },
            "optionalDependencies": { "@pnpm.e2e/peer-a": "1.0.0" },
        }),
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let deploy_dir = fs::canonicalize(root.path()).unwrap().join("deploy");
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--no-optional"])
        .with_arg(&deploy_dir)
        .assert()
        .success();

    let deploy_lockfile = Lockfile::load_wanted_from_dir(&deploy_dir).unwrap().unwrap();
    let peer: PkgName = "@pnpm.e2e/peer-a".parse().unwrap();
    let lib = deploy_lockfile.snapshots
        .as_ref()
        .expect("deploy snapshots")
        .iter()
        .find(|(key, _)| key.name.to_string() == "lib")
        .map(|(_, snapshot)| snapshot)
        .expect("the deployed lib snapshot");
    assert!(
        !lib.dependencies
            .as_ref()
            .is_some_and(|deps| deps.contains_key(&peer)),
        "an excluded optional peer must not come back as a required dependency: {lib:#?}",
    );

    drop((root, mock_instance));
}

mod ancestors;

/// The deployed `packages:` entry of a workspace package records the peers
/// it declares, as every entry of a resolved lockfile does, so pnpm v11's
/// frozen check accepts the deployed lockfile (pnpm/pnpm#17093).
#[test]
fn deploy_records_the_peers_a_workspace_package_declares() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_peer_workspace(&workspace);

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let deploy_dir = fs::canonicalize(root.path()).unwrap().join("deploy");
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod"])
        .with_arg(&deploy_dir)
        .assert()
        .success();

    let lockfile = Lockfile::load_wanted_from_dir(&deploy_dir).unwrap().unwrap();
    let lib = lockfile.packages
        .iter()
        .flatten()
        .find(|(key, _)| key.name.to_string() == "lib")
        .map(|(_, metadata)| metadata)
        .expect("the deployed lockfile has a packages entry for lib");
    assert_eq!(
        lib.peer_dependencies,
        Some(std::iter::once(("@pnpm.e2e/peer-a".to_string(), "*".to_string())).collect()),
    );
    fs::copy(workspace.join(".npmrc"), deploy_dir.join(".npmrc")).unwrap();
    fs::remove_dir_all(deploy_dir.join("node_modules")).unwrap();
    pnpm_cmd(&deploy_dir)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    drop((root, mock_instance));
}
