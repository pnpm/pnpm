use super::{
    flatten_miette_report,
    pnpm_cmd,
    write_project,
    write_workspace,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use std::fs;

#[test]
fn deploy_refuses_non_empty_target_without_force() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, false);
    fs::create_dir_all(workspace.join("deploy")).unwrap();
    fs::write(workspace.join("deploy/keep.txt"), "keep").unwrap();

    let output = pacquet
        .with_args(["--filter", "app", "deploy", "--legacy", "deploy"])
        .output()
        .expect("run pacquet deploy");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_DEPLOY_DIR_NOT_EMPTY") && stderr.contains("empty"),
        "unexpected stderr:\n{stderr}",
    );
    assert_eq!(fs::read_to_string(workspace.join("deploy/keep.txt")).unwrap(), "keep");

    drop((root, mock_instance));
}

#[test]
fn force_deploy_rejects_out_of_scope_target_without_deleting_it() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, false);
    let outside = root.path().join("outside-deploy");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "keep").unwrap();

    let output = pacquet
        .with_args(["--filter", "app", "deploy", "--legacy", "--force", outside.to_str().unwrap()])
        .output()
        .expect("run pacquet deploy");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let flattened = flatten_miette_report(&stderr);
    assert!(
        flattened.contains("unsafe target") && flattened.contains("outside the workspace"),
        "unexpected stderr:\n{stderr}",
    );
    assert_eq!(fs::read_to_string(outside.join("keep.txt")).unwrap(), "keep");

    drop((root, mock_instance));
}

#[cfg(unix)]
#[test]
fn deploy_all_files_rejects_symlink_escape() {
    use std::os::unix::fs::symlink;

    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, false);
    let mut workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
    workspace_yaml.push_str("deployAllFiles: true\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml).unwrap();
    let outside = root.path().join("outside-source");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "secret").unwrap();
    symlink(&outside, workspace.join("packages/app/outside")).unwrap();

    let output = pacquet
        .with_args(["--filter", "app", "deploy", "--legacy", "deploy"])
        .output()
        .expect("run pacquet deploy");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let flattened = flatten_miette_report(&stderr);
    assert!(
        flattened.contains("ERR_PNPM_DIRECTORY_FETCHER_PATH_ESCAPE")
            && flattened.contains("resolves outside source directory"),
        "unexpected stderr:\n{stderr}",
    );
    assert!(
        !workspace.join("deploy/outside/secret.txt").exists(),
        "deploy must not copy files reached through an outside symlink",
    );

    drop((root, mock_instance));
}

#[cfg(unix)]
#[test]
fn deploy_rejects_symlinked_target_parent() {
    use std::os::unix::fs::symlink;

    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, false);
    let outside = root.path().join("outside-target");
    fs::create_dir_all(&outside).unwrap();
    symlink(&outside, workspace.join("out")).unwrap();

    let output = pacquet
        .with_args(["--filter", "app", "deploy", "--legacy", "--force", "out/deploy"])
        .output()
        .expect("run pacquet deploy");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let flattened = flatten_miette_report(&stderr);
    assert!(
        flattened.contains("ERR_PNPM_INVALID_DEPLOY_TARGET")
            && flattened.contains("contains a symlink"),
        "unexpected stderr:\n{stderr}",
    );
    assert!(
        !outside.join("deploy").exists(),
        "deploy must not create output through a symlinked target parent",
    );

    drop((root, mock_instance));
}

#[cfg(windows)]
#[test]
fn deploy_rejects_linked_target_parent() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, false);
    let outside = root.path().join("outside-target");
    fs::create_dir_all(&outside).unwrap();
    pnpm_fs::symlink_dir(&outside, &workspace.join("out")).unwrap();

    let output = pacquet
        .with_args(["--filter", "app", "deploy", "--legacy", "--force", "out/deploy"])
        .output()
        .expect("run pacquet deploy");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let flattened = flatten_miette_report(&stderr);
    assert!(
        flattened.contains("ERR_PNPM_INVALID_DEPLOY_TARGET")
            && flattened.contains("contains a symlink or junction"),
        "unexpected stderr:\n{stderr}",
    );
    assert!(
        !outside.join("deploy").exists(),
        "deploy must not create output through a linked target parent",
    );

    drop((root, mock_instance));
}

/// `deploy` copies a project through the directory fetcher's packlist
/// mode, so the project's `files` field is what decides the deployed
/// file set.
#[test]
fn deployed_files_field_does_not_match_at_depth() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, true);
    write_project(
        &workspace,
        "packs-its-own-src",
        &serde_json::json!({
            "name": "packs-its-own-src",
            "version": "1.0.0",
            "main": "src/index.js",
            "files": ["src"],
        }),
    );
    let project = workspace.join("packages/packs-its-own-src");
    for path in ["src/index.js", "example/src/App.js"] {
        let file = project.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }

    pacquet
        .with_arg("install")
        .assert()
        .success();
    pnpm_cmd(&workspace)
        .with_args(["--filter", "packs-its-own-src", "deploy", "deploy"])
        .assert()
        .success();

    let deploy_dir = workspace.join("deploy");
    assert!(deploy_dir.join("src/index.js").exists(), "the published src is deployed");
    assert!(!deploy_dir.join("example").exists(), "the example app is not deployed");

    drop((root, mock_instance));
}

#[test]
fn deploy_respects_package_import_method() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, true);
    write_project(
        &workspace,
        "app",
        &serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "files": ["index.js"],
            "dependencies": { "@pnpm.e2e/foo": "100.0.0" },
        }),
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let output = pnpm_cmd(&workspace)
        .with_args([
            "--filter",
            "app",
            "deploy",
            "--prod",
            "--package-import-method=copy",
            "deploy-copy",
        ])
        .output()
        .expect("spawn pacquet deploy copy");
    assert!(output.status.success(), "deploy with copy must succeed");
    let copy_stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        copy_stdout.contains(
            "Packages are copied from the content-addressable store to the virtual store."
        ),
        "stdout should report copy: {copy_stdout}",
    );

    let output_hardlink = pnpm_cmd(&workspace)
        .with_args([
            "--filter",
            "app",
            "deploy",
            "--prod",
            "--package-import-method=hardlink",
            "deploy-hardlink",
        ])
        .output()
        .expect("spawn pacquet deploy hardlink");
    assert!(output_hardlink.status.success(), "deploy with hardlink must succeed");
    let hardlink_stdout = String::from_utf8_lossy(&output_hardlink.stdout);
    assert!(
        hardlink_stdout.contains(
            "Packages are hard linked from the content-addressable store to the virtual store."
        ),
        "stdout should report hardlink: {hardlink_stdout}",
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let copy_index_js = workspace.join("deploy-copy/index.js");
        assert_eq!(fs::metadata(copy_index_js).unwrap().nlink(), 1);

        let hardlink_index_js = workspace.join("deploy-hardlink/index.js");
        assert_eq!(fs::metadata(hardlink_index_js).unwrap().nlink(), 1);

        let copy_dep_json = workspace.join("deploy-copy/node_modules/@pnpm.e2e/foo/package.json");
        assert_eq!(fs::metadata(copy_dep_json).unwrap().nlink(), 1);

        let hardlink_dep_json =
            workspace.join("deploy-hardlink/node_modules/@pnpm.e2e/foo/package.json");
        assert!(fs::metadata(hardlink_dep_json).unwrap().nlink() >= 2);
    }

    assert!(
        !same_file::is_same_file(
            workspace.join("packages/app/index.js"),
            workspace.join("deploy-hardlink/index.js"),
        )
        .unwrap(),
        "deployed project file must not be hardlinked to source file",
    );

    drop((root, mock_instance));
}

#[cfg(unix)]
#[test]
fn deploy_preserves_internal_symlinks() {
    use std::os::unix::fs::symlink;

    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, true);
    write_project(
        &workspace,
        "app-with-symlinks",
        &serde_json::json!({
            "name": "app-with-symlinks",
            "version": "1.0.0",
        }),
    );
    let project = workspace.join("packages/app-with-symlinks");
    fs::write(project.join("real-file.txt"), "hello from real file").unwrap();
    fs::create_dir_all(project.join("sub")).unwrap();
    fs::write(project.join("sub/nested.txt"), "nested content").unwrap();
    symlink("real-file.txt", project.join("symlink-file.txt")).unwrap();
    symlink("sub", project.join("symlink-dir")).unwrap();

    pacquet
        .with_arg("install")
        .assert()
        .success();
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app-with-symlinks", "deploy", "deploy"])
        .assert()
        .success();

    let deploy_dir = workspace.join("deploy");
    let file_symlink = deploy_dir.join("symlink-file.txt");
    let dir_symlink = deploy_dir.join("symlink-dir");

    assert!(file_symlink.is_symlink(), "file symlink must be preserved");
    assert_eq!(fs::read_link(&file_symlink).unwrap(), std::path::Path::new("real-file.txt"));
    assert_eq!(fs::read_to_string(&file_symlink).unwrap(), "hello from real file");

    assert!(dir_symlink.is_symlink(), "directory symlink must be preserved");
    assert_eq!(fs::read_link(&dir_symlink).unwrap(), std::path::Path::new("sub"));
    assert_eq!(fs::read_to_string(dir_symlink.join("nested.txt")).unwrap(), "nested content");

    drop((root, mock_instance));
}

#[cfg(unix)]
#[test]
fn deploy_all_files_preserves_internal_symlinks() {
    use std::os::unix::fs::symlink;

    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, true);
    let mut workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
    workspace_yaml.push_str("deployAllFiles: true\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml).unwrap();
    write_project(
        &workspace,
        "app-with-symlinks",
        &serde_json::json!({
            "name": "app-with-symlinks",
            "version": "1.0.0",
        }),
    );
    let project = workspace.join("packages/app-with-symlinks");
    fs::write(project.join("real-file.txt"), "hello from real file").unwrap();
    fs::create_dir_all(project.join("sub")).unwrap();
    fs::write(project.join("sub/nested.txt"), "nested content").unwrap();
    symlink("real-file.txt", project.join("symlink-file.txt")).unwrap();
    symlink("sub", project.join("symlink-dir")).unwrap();

    pacquet
        .with_arg("install")
        .assert()
        .success();
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app-with-symlinks", "deploy", "deploy"])
        .assert()
        .success();

    let deploy_dir = workspace.join("deploy");
    let file_symlink = deploy_dir.join("symlink-file.txt");
    let dir_symlink = deploy_dir.join("symlink-dir");

    assert!(file_symlink.is_symlink(), "file symlink must be preserved");
    assert_eq!(fs::read_link(&file_symlink).unwrap(), std::path::Path::new("real-file.txt"));
    assert_eq!(fs::read_to_string(&file_symlink).unwrap(), "hello from real file");

    assert!(dir_symlink.is_symlink(), "directory symlink must be preserved");
    assert_eq!(fs::read_link(&dir_symlink).unwrap(), std::path::Path::new("sub"));
    assert_eq!(fs::read_to_string(dir_symlink.join("nested.txt")).unwrap(), "nested content");

    drop((root, mock_instance));
}

/// The layout a Nitro build writes: dependencies linked into a nested
/// `node_modules` from a dot directory next to them.
#[cfg(unix)]
#[test]
fn deploy_preserves_symlinks_in_nested_node_modules_listed_in_files() {
    use std::os::unix::fs::symlink;

    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, true);
    write_project(
        &workspace,
        "nitro-app",
        &serde_json::json!({
            "name": "nitro-app",
            "version": "1.0.0",
            "files": [".output"],
        }),
    );
    let server_modules = workspace.join("packages/nitro-app/.output/server/node_modules");
    for name in ["foo", "bar"] {
        let store_dir = server_modules.join(format!(".nitro/{name}@1.0.0"));
        fs::create_dir_all(&store_dir).unwrap();
        fs::write(store_dir.join("index.js"), format!(r#"module.exports = "{name}""#)).unwrap();
    }
    fs::create_dir_all(server_modules.join("@scope")).unwrap();
    symlink(".nitro/foo@1.0.0", server_modules.join("foo")).unwrap();
    symlink("../.nitro/bar@1.0.0", server_modules.join("@scope/bar")).unwrap();

    pacquet
        .with_arg("install")
        .assert()
        .success();
    pnpm_cmd(&workspace)
        .with_args(["--filter", "nitro-app", "deploy", "deploy"])
        .assert()
        .success();

    let deployed_modules = workspace.join("deploy/.output/server/node_modules");
    for (link, target, name) in
        [("foo", ".nitro/foo@1.0.0", "foo"), ("@scope/bar", "../.nitro/bar@1.0.0", "bar")]
    {
        let link = deployed_modules.join(link);
        assert!(link.is_symlink(), "{} must be deployed as a symlink", link.display());
        assert_eq!(fs::read_link(&link).unwrap(), std::path::Path::new(target));
        assert_eq!(
            fs::read_to_string(link.join("index.js")).unwrap(),
            format!(r#"module.exports = "{name}""#),
        );
    }

    drop((root, mock_instance));
}

#[test]
fn deploy_through_symlinked_ancestor_finds_patches_and_workspace_dependencies() {
    const LEGACY_NODE_ENGINES_PATCH: &str = "\
diff --git a/package.json b/package.json
--- a/package.json
+++ b/package.json
@@ -2,6 +2,6 @@
   \"name\": \"@pnpm.e2e/for-legacy-node\",
   \"version\": \"1.0.0\",
   \"engines\": {
-    \"node\": \"0.10\"
+    \"node\": \"patched\"
   }
 }
";

    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, false);
    let manifest_path = workspace.join("packages/app/package.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest["dependencies"]["@pnpm.e2e/for-legacy-node"] = "1.0.0".into();
    fs::write(&manifest_path, manifest.to_string()).unwrap();
    fs::create_dir_all(workspace.join("patches")).unwrap();
    fs::write(workspace.join("patches/for-legacy-node.patch"), LEGACY_NODE_ENGINES_PATCH).unwrap();
    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml = fs::read_to_string(&workspace_yaml_path).unwrap();
    workspace_yaml.push_str(
        "patchedDependencies:\n  '@pnpm.e2e/for-legacy-node@1.0.0': patches/for-legacy-node.patch\n",
    );
    fs::write(workspace_yaml_path, workspace_yaml).unwrap();
    pacquet
        .with_arg("install")
        .assert()
        .success();

    // The link is shallower than its target, so on Unix `..` steps counted
    // from the link's path stop short of the workspace once the kernel
    // follows it. Windows links with a junction and collapses `..` lexically.
    let deep_dir = root.path().join("deep/nested/dir");
    fs::create_dir_all(&deep_dir).unwrap();
    let link = root.path().join("link");
    pnpm_fs::symlink_dir(&deep_dir, &link).unwrap();
    let deploy_dir = link.join("deploy");
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--prod"])
        .with_arg(&deploy_dir)
        .assert()
        .success();

    let patched_manifest =
        fs::read_to_string(deploy_dir.join("node_modules/@pnpm.e2e/for-legacy-node/package.json"))
            .unwrap();
    assert!(patched_manifest.contains(r#""patched""#), "patch not applied:\n{patched_manifest}");
    assert!(deploy_dir.join("node_modules/lib/index.js").exists());

    drop((root, mock_instance));
}

#[cfg(unix)]
#[test]
fn deploy_preserves_links_to_dependencies_and_copies_file_links_to_unselected_targets() {
    use std::{
        os::unix::fs::symlink,
        path::Path,
    };

    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages: [.]\ninjectWorkspacePackages: true\n",
    )
    .unwrap();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "app", "version": "1.0.0", "files": [".next"],
            "dependencies": {"local-dep": "file:vendor/local-dep"}
        })
        .to_string(),
    )
    .unwrap();
    fs::create_dir_all(workspace.join("vendor/local-dep")).unwrap();
    fs::write(
        workspace.join("vendor/local-dep/package.json"),
        r#"{"name":"local-dep","version":"1.0.0","main":"index.cjs"}"#,
    )
    .unwrap();
    fs::write(workspace.join("vendor/local-dep/index.cjs"), "module.exports = 42").unwrap();
    pacquet
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    fs::create_dir_all(workspace.join(".next/node_modules/@scope")).unwrap();
    fs::write(workspace.join("omitted.txt"), "omitted").unwrap();
    fs::write(workspace.join(".next/control.txt"), "control").unwrap();
    let links = [
        ("node_modules/alias", "../../node_modules/local-dep"),
        ("node_modules/@scope/alias", "../../../node_modules/local-dep"),
        ("control-link", "control.txt"),
        ("chain", "node_modules/alias"),
    ];
    for (name, target) in links {
        symlink(target, workspace.join(".next").join(name)).unwrap();
    }
    symlink("../omitted.txt", workspace.join(".next/file-link")).unwrap();
    assert_eq!(
        fs::read_to_string(workspace.join(".next/node_modules/alias/index.cjs")).unwrap(),
        "module.exports = 42",
    );
    // A build restored without its `node_modules` leaves the aliases dangling.
    for source_modules in ["installed", "removed"] {
        if source_modules == "removed" {
            fs::remove_dir_all(workspace.join("node_modules")).unwrap();
        }
        for (mode, flags) in [("default", &[][..]), ("legacy", &["--legacy"][..])] {
            let destination = root
                .path()
                .join(format!("{mode}-{source_modules}"));
            let command = pnpm_cmd(&workspace)
                .with_args([
                    "--filter",
                    "app",
                    "deploy",
                    "--prod",
                    "--offline",
                    "--ignore-scripts",
                ]);
            command
                .with_args(flags)
                .with_arg(&destination)
                .assert()
                .success();
            for (name, target) in links {
                assert_eq!(
                    fs::read_link(destination.join(".next").join(name)).unwrap(),
                    Path::new(target),
                );
            }
            let file_link = destination.join(".next/file-link");
            assert!(fs::symlink_metadata(&file_link).unwrap().is_file());
            assert_eq!(fs::read_to_string(&file_link).unwrap(), "omitted");
            let dependency = destination.join(".next/node_modules/alias/index.cjs");
            assert_eq!(fs::read_to_string(&dependency).unwrap(), "module.exports = 42");
            assert!(
                fs::canonicalize(&dependency)
                    .unwrap()
                    .starts_with(fs::canonicalize(&destination).unwrap()),
                "{dependency:?} must resolve inside {destination:?}",
            );
            assert!(
                !destination.join("omitted.txt").exists(),
                "unselected target must stay omitted",
            );
        }
    }
}

/// Deploy writes its files with the mode the umask gives any new file, not 0600.
#[cfg(unix)]
#[test]
fn deployed_files_get_the_umask_mode() {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |path: &std::path::Path| {
        fs::metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };

    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace, true);

    pacquet
        .with_arg("install")
        .assert()
        .success();
    pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "deploy"])
        .assert()
        .success();

    let reference = workspace.join("reference");
    fs::File::create(&reference).unwrap();
    let deploy_dir = workspace.join("deploy");
    for file in ["package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml"] {
        let path = deploy_dir.join(file);
        assert_eq!(mode(&path), mode(&reference), "{file} is {:o}", mode(&path));
    }

    drop((root, mock_instance));
}

#[cfg(unix)]
#[test]
fn deploy_preserves_links_into_external_global_virtual_store() {
    use std::{
        os::unix::fs::symlink,
        path::Path,
    };

    for deploy_all_files in [false, true] {
        let CommandTempCwd {
            pacquet,
            root,
            workspace,
            npmrc_info,
            ..
        } = CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;
        let external_store = root.path().join("external-gvs");
        let outside = root.path().join("unrelated-outside");
        fs::create_dir_all(&external_store).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), "secret").unwrap();

        write_workspace(&workspace, true);
        write_project(
            &workspace,
            "app",
            &serde_json::json!({
                "name": "app",
                "version": "1.0.0",
                "files": ["linked", "package.json"],
                "dependencies": { "@pnpm.e2e/foo": "100.0.0" },
            }),
        );
        let store_yaml = serde_json::to_string(&external_store).unwrap();
        let workspace_yaml = format!(
            "{}globalVirtualStoreDir: {store_yaml}\ndeployAllFiles: {deploy_all_files}\n",
            fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
                .unwrap()
                .replace("virtualStoreType: project\n", ""),
        );
        fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml).unwrap();

        pacquet
            .with_args(["install", "--ignore-scripts"])
            .assert()
            .success();

        let source_dep = workspace.join("packages/app/node_modules/@pnpm.e2e/foo");
        assert!(
            fs::canonicalize(&source_dep)
                .unwrap()
                .starts_with(fs::canonicalize(&external_store).unwrap()),
            "expected dependency in external GVS {external_store:?}, got {:?}",
            fs::canonicalize(&source_dep),
        );

        fs::create_dir_all(workspace.join("packages/app/linked")).unwrap();
        let relative_target = "../node_modules/@pnpm.e2e/foo";
        symlink(relative_target, workspace.join("packages/app/linked/foo")).unwrap();

        let destination = root
            .path()
            .join(format!("deployed-{deploy_all_files}"));
        pnpm_cmd(&workspace)
            .with_args(["--filter", "app", "deploy", "--prod", "--offline", "--ignore-scripts"])
            .with_arg(&destination)
            .assert()
            .success();

        // Removing both source workspace and external global store proves the
        // deployed link resolves self-contained inside `destination`.
        fs::remove_dir_all(&workspace).unwrap();
        fs::remove_dir_all(&external_store).unwrap();

        let deployed_link = destination.join("linked/foo");
        assert_eq!(fs::read_link(&deployed_link).unwrap(), Path::new(relative_target));
        let deployed_manifest = deployed_link.join("package.json");
        assert!(
            deployed_manifest.is_file(),
            "deployed link target missing after source and store removal",
        );
        assert!(
            fs::canonicalize(&deployed_manifest)
                .unwrap()
                .starts_with(fs::canonicalize(&destination).unwrap()),
            "{deployed_manifest:?} must resolve inside {destination:?}",
        );

        drop((root, mock_instance));
    }

    // Unrelated outside symlink targets must still be rejected even with GVS active.
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let external_store = root.path().join("external-gvs");
    let outside = root.path().join("unrelated-outside");
    fs::create_dir_all(&external_store).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "secret").unwrap();
    write_workspace(&workspace, true);
    let store_yaml = serde_json::to_string(&external_store).unwrap();
    let workspace_yaml = format!(
        "{}globalVirtualStoreDir: {store_yaml}\ndeployAllFiles: true\n",
        fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
            .unwrap()
            .replace("virtualStoreType: project\n", ""),
    );
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml).unwrap();
    pacquet
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    symlink(&outside, workspace.join("packages/app/outside")).unwrap();

    let output = pnpm_cmd(&workspace)
        .with_args(["--filter", "app", "deploy", "--legacy", "deploy"])
        .output()
        .expect("run pacquet deploy");
    assert!(!output.status.success(), "unrelated outside symlink must be rejected");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        flatten_miette_report(&stderr).contains("ERR_PNPM_DIRECTORY_FETCHER_PATH_ESCAPE"),
        "unexpected stderr:\n{stderr}",
    );

    drop((root, mock_instance));
}
