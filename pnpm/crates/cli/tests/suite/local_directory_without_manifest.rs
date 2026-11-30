//! End-to-end coverage for a directory dependency that has no `package.json`
//! of its own, or one that names no package.

use crate::_utils::{
    append_workspace_yaml_key,
    pacquet_in,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    diagnostics::assert_diagnostic_contains,
};
use std::{
    fs,
    path::Path,
};

/// Makes the project at `workspace` depend on its directory `pkg` through
/// `specifier`. The manifest of `pkg` has no `name`.
fn depend_on_a_nameless_directory(workspace: &Path, specifier: &str, injected: bool) {
    fs::create_dir_all(workspace.join("pkg")).expect("create the dependency directory");
    fs::write(workspace.join("pkg/package.json"), r#"{"version":"1.0.0"}"#)
        .expect("write the manifest without a name");
    fs::write(workspace.join("pkg/index.js"), "").expect("write index.js");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "pkg": specifier },
            "dependenciesMeta": { "pkg": { "injected": injected } },
        })
        .to_string(),
    )
    .expect("write package.json");
}

/// The directory has no manifest, so its version is unknown. A ranged
/// `packageExtensions` selector must not match it, while a bare `name`
/// selector still does.
///
/// Covers <https://github.com/pnpm/pnpm/issues/15007>.
#[test]
fn ranged_package_extension_skips_a_directory_without_a_manifest() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::create_dir_all(workspace.join("debug")).expect("create the dependency directory");
    fs::write(workspace.join("debug/index.js"), "").expect("write index.js");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "debug": "file:./debug" },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packageExtensions:\n  'debug@<1':\n    dependencies:\n      is-positive: 1.0.0\n  debug:\n    dependencies:\n      is-negative: 1.0.0\n",
    )
    .expect("write pnpm-workspace.yaml");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(
        !lockfile.contains("is-positive"),
        "the ranged selector must not match a directory without a manifest:\n{lockfile}",
    );
    assert!(
        lockfile.contains("is-negative"),
        "the bare selector must match a directory without a manifest:\n{lockfile}",
    );

    drop((root, mock_instance));
}

/// A frozen install accepts the lockfile it wrote for a directory without a
/// manifest.
#[test]
fn frozen_install_accepts_a_directory_without_a_manifest() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::create_dir_all(workspace.join("pkg")).expect("create the dependency directory");
    fs::write(workspace.join("pkg/index.js"), "").expect("write index.js");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "dependencies": { "pkg": "file:./pkg" } }).to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    pacquet_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(workspace.join("node_modules/pkg/index.js").exists());

    drop((root, mock_instance));
}

/// The name keys the lockfile entry of a copied directory, so a manifest
/// without one cannot be installed.
#[test]
fn a_copied_directory_whose_manifest_has_no_name_fails_the_install() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    depend_on_a_nameless_directory(&workspace, "file:./pkg", false);

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");

    assert!(!output.status.success(), "the install must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_diagnostic_contains(&stderr, "ERR_PNPM_MISSING_PACKAGE_NAME");
    assert_diagnostic_contains(&stderr, "Can't install file:./pkg: Missing package name");
    assert!(!workspace.join("pnpm-lock.yaml").exists(), "no lockfile may be written");

    drop((root, mock_instance));
}

/// An injected workspace project is copied, whether or not
/// `dedupeInjectedDeps` later replaces the copy with a link.
#[test]
fn an_injected_workspace_project_whose_manifest_has_no_name_fails_the_install() {
    for dedupe_injected_deps in [true, false] {
        let CommandTempCwd {
            pacquet,
            root,
            workspace,
            npmrc_info,
            ..
        } = CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;
        depend_on_a_nameless_directory(&workspace, "workspace:./pkg", true);
        append_workspace_yaml_key(&workspace, "packages", "\n  - pkg");
        append_workspace_yaml_key(&workspace, "dedupeInjectedDeps", dedupe_injected_deps);

        let output = pacquet
            .with_arg("install")
            .output()
            .expect("run pnpm install");

        assert!(
            !output.status.success(),
            "dedupeInjectedDeps: {dedupe_injected_deps}: the install must fail",
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_diagnostic_contains(&stderr, "ERR_PNPM_MISSING_PACKAGE_NAME");
        assert_diagnostic_contains(&stderr, "Can't install workspace:./pkg: Missing package name");

        drop((root, mock_instance));
    }
}

/// A linked directory keys no lockfile entry, so it needs no name.
#[test]
fn a_linked_directory_whose_manifest_has_no_name_is_installed() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    depend_on_a_nameless_directory(&workspace, "link:./pkg", false);

    pacquet
        .with_arg("install")
        .assert()
        .success();

    assert!(workspace.join("node_modules/pkg/index.js").exists());

    drop((root, mock_instance));
}
