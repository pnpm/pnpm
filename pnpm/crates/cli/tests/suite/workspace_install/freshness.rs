use super::{
    assert_frozen_outdated,
    pnpm_at,
    two_project_workspace,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fs::{
        bump_mtime,
        is_symlink_or_junction,
    },
};
use std::fs;

#[test]
fn changed_workspace_importer_invalidates_lockfile() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({ "name": "pkg-a", "version": "1.0.0" }),
        &serde_json::json!({ "name": "pkg-b", "version": "1.0.0" }),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();

    fs::write(
        workspace.join("pkg-a/package.json"),
        serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "pkg-b": "workspace:*" },
        })
        .to_string(),
    )
    .expect("update pkg-a/package.json");

    assert_frozen_outdated(&workspace);

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let linked_pkg = workspace.join("pkg-a/node_modules/pkg-b");
    assert!(
        is_symlink_or_junction(&linked_pkg).expect("query pkg-b link"),
        "normal install did not link the dependency added to pkg-a",
    );
    assert!(linked_pkg.join("package.json").exists(), "pkg-b link is dangling");

    drop((root, mock_instance));
}

#[test]
fn changed_registry_specifier_in_workspace_importer_invalidates_lockfile() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "is-positive": "1.0.0" },
        }),
        &serde_json::json!({
            "name": "pkg-b",
            "version": "1.0.0",
            "dependencies": { "is-negative": "1.0.0" },
        }),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    fs::write(
        workspace.join("pkg-a/package.json"),
        serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "is-positive": "3.1.0" },
        })
        .to_string(),
    )
    .expect("update pkg-a/package.json");

    assert_frozen_outdated(&workspace);
    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();

    drop((root, mock_instance));
}

#[test]
fn workspace_importer_dependencies_meta_is_checked() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "pkg-b": "workspace:*" },
            "dependenciesMeta": { "pkg-b": { "injected": true } },
        }),
        &serde_json::json!({ "name": "pkg-b", "version": "1.0.0" }),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    fs::write(
        workspace.join("pkg-a/package.json"),
        serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "pkg-b": "workspace:*" },
        })
        .to_string(),
    )
    .expect("remove pkg-a dependenciesMeta");

    assert_frozen_outdated(&workspace);

    drop((root, mock_instance));
}

#[test]
fn missing_workspace_importer_is_not_accepted_by_frozen_install() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "is-positive": "1.0.0" },
        }),
        &serde_json::json!({ "name": "pkg-b", "version": "1.0.0" }),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut lockfile: pnpm_lockfile::Lockfile =
        serde_saphyr::from_str(&fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml"))
            .expect("parse pnpm-lock.yaml");
    lockfile.importers.remove("pkg-a").expect("pkg-a importer exists");
    lockfile
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("save lockfile without pkg-a importer");

    let output = pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .expect("run frozen install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "frozen install accepted a missing importer");
    assert!(
        stderr.contains("ERR_PNPM_PACKAGE_MANAGER_NO_IMPORTER") && stderr.contains("pkg-a"),
        "missing importer returned the wrong error\nstderr:\n{stderr}",
    );

    drop((root, mock_instance));
}

#[test]
fn frozen_install_accepts_missing_dependency_free_workspace_importer() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "is-positive": "1.0.0" },
        }),
        &serde_json::json!({ "name": "pkg-b", "version": "1.0.0" }),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut lockfile: pnpm_lockfile::Lockfile =
        serde_saphyr::from_str(&fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml"))
            .expect("parse pnpm-lock.yaml");
    lockfile.importers.remove("pkg-b").expect("pkg-b importer exists");
    lockfile
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("save lockfile without pkg-b importer");
    let saved = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove root node_modules");
    fs::remove_dir_all(workspace.join("pkg-a/node_modules")).expect("remove pkg-a node_modules");

    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(
        workspace.join("pkg-a/node_modules/is-positive/package.json").exists(),
        "the frozen install must still link pkg-a's dependencies",
    );
    assert_eq!(
        fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml"),
        saved,
        "a frozen install must not write the lockfile",
    );

    drop((root, mock_instance));
}

#[test]
fn normal_install_records_missing_dependency_free_workspace_importer() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({ "name": "pkg-a", "version": "1.0.0" }),
        &serde_json::json!({ "name": "pkg-b", "version": "1.0.0" }),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut lockfile: pnpm_lockfile::Lockfile =
        serde_saphyr::from_str(&fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml"))
            .expect("parse pnpm-lock.yaml");
    lockfile.importers.remove("pkg-b").expect("pkg-b importer exists");
    lockfile
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("save lockfile without pkg-b importer");

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let rewritten: pnpm_lockfile::Lockfile = serde_saphyr::from_str(
        &fs::read_to_string(&lockfile_path).expect("read rewritten pnpm-lock.yaml"),
    )
    .expect("parse rewritten pnpm-lock.yaml");
    assert!(
        rewritten.importers.contains_key("pkg-b"),
        "the install must write back dependency-free pkg-b's importer",
    );

    drop((root, mock_instance));
}

#[test]
fn normal_install_accepts_missing_importer_with_only_ignored_optional_dependencies() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "optionalDependencies": { "is-positive": "1.0.0" },
        }),
        &serde_json::json!({ "name": "pkg-b", "version": "1.0.0" }),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    workspace_yaml.push_str("ignoredOptionalDependencies:\n  - is-positive\n");
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write ignored optional config");

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut lockfile: pnpm_lockfile::Lockfile =
        serde_saphyr::from_str(&fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml"))
            .expect("parse pnpm-lock.yaml");
    lockfile.importers.remove("pkg-a").expect("pkg-a importer exists");
    lockfile
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("save lockfile without pkg-a importer");

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let retained: pnpm_lockfile::Lockfile = serde_saphyr::from_str(
        &fs::read_to_string(&lockfile_path).expect("read retained pnpm-lock.yaml"),
    )
    .expect("parse retained pnpm-lock.yaml");
    assert!(
        !retained.importers.contains_key("pkg-a"),
        "ignored optional dependency should not force lockfile regeneration",
    );

    drop((root, mock_instance));
}

#[test]
fn frozen_install_rejects_a_workspace_project_without_a_manifest() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "is-positive": "1.0.0" },
        }),
        &serde_json::json!({
            "name": "pkg-b",
            "version": "1.0.0",
            "dependencies": { "is-negative": "1.0.0" },
        }),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    fs::remove_file(workspace.join("pkg-b/package.json")).expect("remove pkg-b/package.json");

    let output = pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .expect("run frozen install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "frozen install accepted pkg-b without a manifest");
    assert!(
        stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE") && stderr.contains(r#"importers["pkg-b"]"#),
        "pkg-b without a manifest returned the wrong error\nstderr:\n{stderr}",
    );

    pnpm_at(&workspace)
        .with_args(["--filter", "pkg-a", "install", "--frozen-lockfile"])
        .assert()
        .success();

    drop((root, mock_instance));
}

#[test]
fn frozen_install_skips_a_workspace_project_whose_directory_is_absent_until_it_reappears() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "is-positive": "1.0.0" },
        }),
        &serde_json::json!({
            "name": "pkg-b",
            "version": "1.0.0",
            "dependencies": { "is-negative": "1.0.0" },
        }),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    fs::remove_dir_all(workspace.join("pkg-a/node_modules")).expect("remove pkg-a/node_modules");
    let pkg_b_manifest =
        fs::read_to_string(workspace.join("pkg-b/package.json")).expect("read pkg-b/package.json");
    fs::remove_dir_all(workspace.join("pkg-b")).expect("remove pkg-b");

    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(
        is_symlink_or_junction(&workspace.join("pkg-a/node_modules/is-positive"))
            .expect("read pkg-a/node_modules/is-positive"),
        "pkg-a was not installed",
    );
    assert!(!workspace.join("pkg-b").exists(), "the frozen install recreated pkg-b");

    fs::create_dir(workspace.join("pkg-b")).expect("recreate pkg-b");
    fs::write(workspace.join("pkg-b/package.json"), pkg_b_manifest)
        .expect("restore pkg-b/package.json");
    bump_mtime(&workspace.join("pkg-b/package.json"));
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(
        is_symlink_or_junction(&workspace.join("pkg-b/node_modules/is-negative"))
            .expect("read pkg-b/node_modules/is-negative"),
        "pkg-b was not installed after its directory reappeared",
    );

    drop((root, mock_instance));
}

#[test]
fn frozen_install_skips_a_workspace_project_whose_directory_is_empty() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "is-positive": "1.0.0" },
        }),
        &serde_json::json!({
            "name": "pkg-b",
            "version": "1.0.0",
            "dependencies": { "is-negative": "1.0.0" },
        }),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    fs::remove_dir_all(workspace.join("pkg-a/node_modules")).expect("remove pkg-a/node_modules");
    fs::remove_dir_all(workspace.join("pkg-b")).expect("remove pkg-b");
    fs::create_dir(workspace.join("pkg-b")).expect("recreate pkg-b empty");

    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(
        is_symlink_or_junction(&workspace.join("pkg-a/node_modules/is-positive"))
            .expect("read pkg-a/node_modules/is-positive"),
        "pkg-a was not installed",
    );
    assert!(
        fs::read_dir(workspace.join("pkg-b"))
            .expect("read pkg-b")
            .next()
            .is_none(),
        "the frozen install wrote into the empty pkg-b",
    );

    drop((root, mock_instance));
}

#[test]
fn frozen_install_accepts_a_workspace_project_linked_from_outside_the_workspace() {
    for publish_directory in [None, Some("dist")] {
        assert_frozen_install_accepts_linked_project(publish_directory);
    }
}

fn assert_frozen_install_accepts_linked_project(publish_directory: Option<&str>) {
    let mut pkg_b = serde_json::json!({ "name": "pkg-b", "version": "1.0.0" });
    if let Some(directory) = publish_directory {
        pkg_b["publishConfig"] = serde_json::json!({ "directory": directory });
    }
    let CommandTempCwd { root, workspace, npmrc_info, .. } = two_project_workspace(
        &serde_json::json!({
            "name": "pkg-a",
            "version": "1.0.0",
            "dependencies": { "pkg-b": "workspace:*" },
        }),
        &pkg_b,
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    if let Some(directory) = publish_directory {
        let published = workspace.join("pkg-b").join(directory);
        fs::create_dir(&published).expect("create the publish directory");
        fs::write(
            published.join("package.json"),
            serde_json::json!({ "name": "pkg-b", "version": "1.0.0" }).to_string(),
        )
        .expect("write the published manifest");
    }
    let outside = root.path().join("outside-pkg-b");
    fs::rename(workspace.join("pkg-b"), &outside).expect("move pkg-b outside the workspace");
    pnpm_fs::symlink_dir(&outside, &workspace.join("pkg-b"))
        .expect("link pkg-b into the workspace");

    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let output = pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .expect("run frozen install");
    assert!(
        output.status.success(),
        "publish directory {publish_directory:?}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        workspace.join("pkg-a/node_modules/pkg-b/package.json").exists(),
        "pkg-b was not linked into pkg-a (publish directory {publish_directory:?})",
    );

    drop((root, mock_instance));
}
