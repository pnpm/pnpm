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
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
};

const DEPLOY_VARIANTS: [&[&str]; 3] =
    [&["--config.node-linker=isolated"], &["--config.node-linker=hoisted"], &["--legacy"]];

fn write_workspace_with_publish_config(workspace: &Path) {
    append_workspace_yaml_key(workspace, "packages", "\n  - packages/*");
    append_workspace_yaml_key(workspace, "injectWorkspacePackages", "true");
    write_project(
        workspace,
        "app",
        &json!({
            "name": "app",
            "version": "1.0.0",
            "files": ["index.js"],
            "main": "src/index.ts",
            "dependencies": { "lib": "workspace:*" },
            "publishConfig": { "main": "dist/index.js" },
        }),
    );
    write_project(
        workspace,
        "lib",
        &json!({
            "name": "lib",
            "version": "1.0.0",
            "files": ["index.js"],
            "main": "src/index.ts",
            "scripts": { "test": "node test.js" },
            "dependencies": { "util": "workspace:^" },
            "peerDependencies": { "util": "workspace:*" },
            "publishConfig": {
                "main": "dist/index.js",
                "browser": "browser.js",
                "bin": { "lib-cli": "bin.js" },
            },
        }),
    );
    fs::write(workspace.join("packages/lib/bin.js"), "#!/usr/bin/env node\n").unwrap();
    // An entry point may be a symlink that stays inside the package.
    #[cfg(unix)]
    std::os::unix::fs::symlink("dist/index.js", workspace.join("packages/lib/browser.js")).unwrap();
    for project in ["app", "lib"] {
        let dist = workspace
            .join("packages")
            .join(project)
            .join("dist");
        fs::create_dir_all(&dist).unwrap();
        fs::write(dist.join("index.js"), "").unwrap();
    }
    write_project(workspace, "util", &json!({ "name": "util", "version": "2.3.4" }));
}

fn read_manifest(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn deploy_installs_workspace_packages_with_their_published_manifests() {
    for deploy_args in DEPLOY_VARIANTS {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;
        write_workspace_with_publish_config(&workspace);
        let source_lib_manifest =
            fs::read_to_string(workspace.join("packages/lib/package.json")).unwrap();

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

        let deploy_dir = workspace.join("out");
        let app = read_manifest(&deploy_dir.join("package.json"));
        assert_eq!(app["main"], "dist/index.js", "{deploy_args:?}: {app:#}");
        assert_eq!(app.get("publishConfig"), None, "{deploy_args:?}: {app:#}");

        let lib = read_manifest(&deploy_dir.join("node_modules/lib/package.json"));
        assert_eq!(lib["main"], "dist/index.js", "{deploy_args:?}: {lib:#}");
        assert_eq!(lib.get("publishConfig"), None, "{deploy_args:?}: {lib:#}");
        assert_eq!(lib["dependencies"], json!({ "util": "^2.3.4" }), "{deploy_args:?}");
        assert_eq!(lib["peerDependencies"], json!({ "util": "2.3.4" }), "{deploy_args:?}");
        assert_eq!(lib["scripts"], json!({ "test": "node test.js" }), "{deploy_args:?}");
        for published_file in ["dist/index.js", "node_modules/lib/dist/index.js"] {
            assert!(
                deploy_dir.join(published_file).exists(),
                "{deploy_args:?}: {published_file}, named by publishConfig, should be deployed",
            );
        }
        #[cfg(unix)]
        assert!(
            deploy_dir.join("node_modules/lib/browser.js").exists(),
            "{deploy_args:?}: an internal symlink named by publishConfig should be deployed",
        );
        assert!(
            deploy_dir.join("node_modules/.bin/lib-cli").exists(),
            "{deploy_args:?}: the bin from publishConfig should be linked",
        );

        assert_eq!(
            fs::read_to_string(workspace.join("packages/lib/package.json")).unwrap(),
            source_lib_manifest,
            "{deploy_args:?}: the source manifest must not change",
        );
        let leftovers = fs::read_dir(&deploy_dir)
            .unwrap()
            .map(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|name| name.starts_with(".pnpm-deploy-manifests"))
            .collect::<Vec<_>>();
        assert_eq!(leftovers, Vec::<String>::new(), "{deploy_args:?}");
        drop((root, mock_instance));
    }
}

/// A `workspace:` specifier naming a package without a `version` has no
/// published form, so the package is deployed with its own manifest.
#[test]
fn deploy_keeps_the_manifest_of_a_workspace_package_it_cannot_publish() {
    for deploy_args in DEPLOY_VARIANTS {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;
        write_workspace_with_publish_config(&workspace);
        write_project(&workspace, "util", &json!({ "name": "util" }));

        pnpm_cmd(&workspace)
            .with_arg("install")
            .assert()
            .success();
        let output = pnpm_cmd(&workspace)
            .with_args(["--filter", "app", "deploy", "--prod"])
            .with_args(deploy_args)
            .with_arg("out")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "{deploy_args:?}: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(
            stdout.contains("with its package.json unchanged")
                && stdout.contains(r#"dependency "util""#),
            "{deploy_args:?}: the deploy should warn about the unpublishable package: {stdout}",
        );

        let lib = read_manifest(&workspace.join("out/node_modules/lib/package.json"));
        assert_eq!(lib["dependencies"], json!({ "util": "workspace:^" }), "{deploy_args:?}");
        assert_eq!(lib["main"], "src/index.ts", "{deploy_args:?}");
        drop((root, mock_instance));
    }
}

/// Regression test for pnpm/pnpm#7040: a regular install of injected
/// workspace packages that depend on each other and build in `prepare`
/// keeps their manifests as they are in the workspace.
#[test]
fn install_keeps_the_manifests_of_injected_workspace_packages() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "packages", "\n  - packages/*");
    append_workspace_yaml_key(&workspace, "injectWorkspacePackages", "true");
    append_workspace_yaml_key(&workspace, "allowBuilds", "{ project-1: true, project-2: true }");
    let build = r#"node -e "require('fs').writeFileSync('built.txt', '1')""#;
    write_project(
        &workspace,
        "project-1",
        &json!({
            "name": "project-1",
            "scripts": { "prepare": build },
            "dependencies": { "project-2": "workspace:*" },
            "publishConfig": { "main": "dist/index.js" },
        }),
    );
    write_project(
        &workspace,
        "project-2",
        &json!({
            "name": "project-2",
            "scripts": { "prepare": build },
            "dependencies": { "project-1": "workspace:*" },
        }),
    );

    pnpm_cmd(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let injected = workspace.join("packages/project-2/node_modules/project-1/package.json");
    let manifest = read_manifest(&injected);
    assert_eq!(manifest["dependencies"], json!({ "project-2": "workspace:*" }));
    assert_eq!(manifest["publishConfig"], json!({ "main": "dist/index.js" }));
    drop((root, mock_instance));
}

/// A published entry point outside `files` is deployed only if the packlist
/// admits it, so neither an always-excluded file nor a file reached through
/// a directory symlink that leaves the package is deployed.
#[test]
fn deploy_applies_the_packlist_rules_to_published_entry_points() {
    for deploy_args in DEPLOY_VARIANTS {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;
        write_workspace_with_publish_config(&workspace);
        let outside = workspace.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.js"), "").unwrap();
        for project in ["app", "lib"] {
            let dir = workspace.join("packages").join(project);
            let mut manifest = read_manifest(&dir.join("package.json"));
            manifest["publishConfig"] = json!({
                "main": ".npmrc",
                "browser": "linked/secret.js",
                "bin": { "lib-cli": "bin.js" },
            });
            fs::write(dir.join("package.json"), manifest.to_string()).unwrap();
            fs::write(dir.join(".npmrc"), "//registry.example/:_authToken=secret\n").unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&outside, dir.join("linked")).unwrap();
        }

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

        let deploy_dir = workspace.join("out");
        for package_dir in [deploy_dir.clone(), deploy_dir.join("node_modules/lib")] {
            for excluded in [".npmrc", "linked/secret.js"] {
                assert!(
                    !package_dir.join(excluded).exists(),
                    "{deploy_args:?}: {} must not be deployed",
                    package_dir.join(excluded).display(),
                );
            }
        }
        drop((root, mock_instance));
    }
}
