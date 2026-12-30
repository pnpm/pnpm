//! `--save-exact`, `--tilde` and `--save-prefix` over a dependency that is
//! already declared, the shape reported in
//! [pnpm/pnpm#19457](https://github.com/pnpm/pnpm/issues/19457).

use super::{
    linking_settings,
    prod_spec,
    saved_spec,
    version_specifiers::locked_version,
    workspace_with_lib,
    write_json,
};
use crate::_utils::{
    ManifestDeps,
    WorkspaceFixture,
    pnpm_in,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use pretty_assertions::assert_eq;
use std::path::PathBuf;
use tempfile::TempDir;

/// Published at `100.0.0`, `100.1.0` and `101.0.0`.
const DEP: &str = "@pnpm.e2e/dep-of-pkg-with-1-dep";

fn project_declaring(alias: &str, specifier: &str) -> (TempDir, PathBuf, AddMockedRegistry) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    write_json(
        &workspace.join("package.json"),
        &serde_json::json!({ "dependencies": { (alias): specifier } }),
    );
    (root, workspace, npmrc_info)
}

#[test]
fn a_range_operator_flag_replaces_the_declared_operator() {
    for (declared, selector, flag, saved) in [
        ("^100.0.0", DEP, "--save-exact", "100.1.0"),
        ("^100.0.0", DEP, "-E", "100.1.0"),
        ("^100.0.0", DEP, "--save-prefix=", "100.1.0"),
        ("^100.0.0", DEP, "--save-prefix==", "=100.1.0"),
        ("^100.0.0", DEP, "--tilde", "~100.1.0"),
        ("100.0.0", DEP, "--save-prefix=^", "^100.0.0"),
        ("100.0.x", DEP, "--save-exact", "100.0.0"),
        ("100.x", DEP, "--tilde", "~100.1.0"),
        ("100", DEP, "--save-prefix=^", "^100.1.0"),
        (&format!("npm:{DEP}@^100.0.0"), DEP, "--save-exact", &format!("npm:{DEP}@100.1.0")),
        ("npm:^100.0.0", DEP, "--save-exact", "npm:100.1.0"),
        (">=100.0.0 <101.0.0", DEP, "--save-exact", "100.1.0"),
        ("^100.0.0", &format!("{DEP}@latest"), "--save-exact", "101.0.0"),
    ] {
        eprintln!("CASE: {declared} add {selector} {flag}");
        let (root, workspace, anchor) = project_declaring(DEP, declared);

        pnpm_in(&workspace)
            .with_args(["add", selector, flag, "--lockfile-only"])
            .assert()
            .success();

        assert_eq!(prod_spec(&workspace, DEP), saved);
        pnpm_in(&workspace)
            .with_args(["install", "--frozen-lockfile", "--lockfile-only"])
            .assert()
            .success();
        drop((root, anchor));
    }
}

/// Published only at `1.0.0-beta.0`.
#[test]
fn a_requested_operator_applies_to_a_prerelease() {
    const BETA: &str = "@pnpm.e2e/beta-version";
    for selector in [BETA, &format!("{BETA}@latest")] {
        for (declared, flag, saved) in [
            ("^1.0.0-beta.0", "--tilde", "~1.0.0-beta.0"),
            ("1.0.0-beta.0", "--save-prefix=^", "^1.0.0-beta.0"),
            ("^1.0.0-beta.0", "--save-prefix=^", "^1.0.0-beta.0"),
            ("^1.0.0-beta.0", "--save-exact", "1.0.0-beta.0"),
        ] {
            eprintln!("CASE: {declared} add {selector} {flag}");
            let (root, workspace, anchor) = project_declaring(BETA, declared);

            pnpm_in(&workspace)
                .with_args(["add", selector, flag, "--lockfile-only"])
                .assert()
                .success();

            assert_eq!(prod_spec(&workspace, BETA), saved);
            drop((root, anchor));
        }
    }
}

#[test]
fn an_operator_typed_in_the_selector_outranks_the_flag() {
    const BETA: &str = "@pnpm.e2e/beta-version";
    for (name, declared, typed, saved) in [
        (DEP, "100.0.0", "^100.0.0", "^100.0.0"),
        (BETA, "1.0.0-beta.0", "^1.0.0-beta.0", "^1.0.0-beta.0"),
    ] {
        eprintln!("CASE: {declared} add {name}@{typed}");
        let (root, workspace, anchor) = project_declaring(name, declared);

        pnpm_in(&workspace)
            .with_args(["add", &format!("{name}@{typed}"), "--tilde", "--lockfile-only"])
            .assert()
            .success();

        assert_eq!(prod_spec(&workspace, name), saved);
        drop((root, anchor));
    }
}

#[test]
fn an_operator_typed_for_a_workspace_prerelease_outranks_the_flag() {
    let (root, app) = workspace_with_lib(
        &linking_settings(Some("true")),
        &[("ws-lib", "1.2.0-beta.1")],
        "packages/app/package.json",
    );
    write_json(
        &app.join("package.json"),
        &serde_json::json!({ "name": "ws-app", "dependencies": { "ws-lib": "workspace:1.2.0-beta.1" } }),
    );

    pnpm_in(&app)
        .with_args(["add", "ws-lib@workspace:^1.2.0-beta.1", "--tilde", "--lockfile-only"])
        .assert()
        .success();

    assert_eq!(saved_spec(&app, "ws-lib").as_deref(), Some("workspace:^1.2.0-beta.1"));
    drop(root);
}

#[test]
fn a_declared_range_stays_as_written_when_no_other_operator_is_requested() {
    for (declared, flag) in [
        ("^100.0.0", "--save-prefix=^"),
        ("100.0.0", "--save-exact"),
        ("file:../lib", "--save-exact"),
    ] {
        eprintln!("CASE: {declared} {flag}");
        let (root, workspace, anchor) = project_declaring(DEP, declared);
        let lib = root.path().join("lib");
        std::fs::create_dir_all(&lib).expect("create lib");
        write_json(
            &lib.join("package.json"),
            &serde_json::json!({ "name": DEP, "version": "1.0.0" }),
        );

        pnpm_in(&workspace)
            .with_args(["add", DEP, flag, "--lockfile-only"])
            .assert()
            .success();

        assert_eq!(prod_spec(&workspace, DEP), declared);
        drop((root, anchor));
    }
}

/// The settings are defaults for new dependencies, so a plain re-add does not
/// apply them.
#[test]
fn the_save_exact_setting_keeps_the_declared_range() {
    let (root, workspace, anchor) = project_declaring(DEP, "^100.0.0");

    pnpm_in(&workspace)
        .with_args(["add", DEP, "--lockfile-only"])
        .with_env("pnpm_config_save_exact", "true")
        .assert()
        .success();

    assert_eq!(prod_spec(&workspace, DEP), "^100.0.0");
    drop((root, anchor));
}

#[test]
fn save_exact_pins_the_locked_version() {
    let (root, workspace, anchor) = project_declaring(DEP, "^100.0.0");
    pnpm_in(&workspace)
        .with_args(["add", &format!("{DEP}@>=100.0.0 <100.1.0"), "--lockfile-only"])
        .assert()
        .success();
    assert_eq!(prod_spec(&workspace, DEP), "^100.0.0");

    pnpm_in(&workspace)
        .with_args(["add", DEP, "--save-exact", "--lockfile-only"])
        .assert()
        .success();

    assert_eq!(prod_spec(&workspace, DEP), "100.0.0");
    assert_eq!(locked_version(&workspace, DEP), "100.0.0");
    drop((root, anchor));
}

/// The lockfile answers for the specifier it was written for, not for one the
/// manifest has moved to since.
#[test]
fn save_exact_resolves_a_range_the_lockfile_does_not_hold() {
    let (root, workspace, anchor) = project_declaring(DEP, "100.0.0");
    pnpm_in(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    write_json(
        &workspace.join("package.json"),
        &serde_json::json!({ "dependencies": { (DEP): "^101.0.0" } }),
    );

    pnpm_in(&workspace)
        .with_args(["add", DEP, "--save-exact", "--lockfile-only"])
        .assert()
        .success();

    assert_eq!(prod_spec(&workspace, DEP), "101.0.0");
    assert_eq!(locked_version(&workspace, DEP), "101.0.0");
    drop((root, anchor));
}

#[test]
fn save_exact_pins_the_target_of_a_declared_npm_alias() {
    for selector in ["my-alias", &format!("my-alias@npm:{DEP}")] {
        eprintln!("CASE: {selector}");
        let (root, workspace, anchor) =
            project_declaring("my-alias", &format!("npm:{DEP}@^100.0.0"));

        pnpm_in(&workspace)
            .with_args(["add", selector, "--save-exact", "--lockfile-only"])
            .assert()
            .success();

        assert_eq!(prod_spec(&workspace, "my-alias"), format!("npm:{DEP}@100.1.0"));
        drop((root, anchor));
    }
}

#[test]
fn save_exact_keeps_a_declared_catalog_reference() {
    let fixture = WorkspaceFixture::new();
    fixture.write_root_manifest("root", ManifestDeps::default());
    fixture.append_workspace_yaml(&format!("catalog:\n  '{DEP}': ^100.0.0\n"));
    let app = fixture.project(
        "app",
        "app",
        ManifestDeps { prod: &[(DEP, "catalog:")], ..Default::default() },
    );

    let output = fixture.command_at(&app, ["add", DEP, "--save-exact", "--lockfile-only"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(saved_spec(&app, DEP).as_deref(), Some("catalog:"));
}

#[test]
fn save_exact_outranks_the_range_another_project_declares() {
    let fixture = WorkspaceFixture::new();
    fixture.write_root_manifest("root", ManifestDeps::default());
    fixture.project(
        "lib",
        "lib",
        ManifestDeps { prod: &[(DEP, "^100.0.0")], ..Default::default() },
    );
    let app = fixture.project("app", "app", ManifestDeps::default());

    let output = fixture.command_at(&app, ["add", DEP, "--save-exact", "--lockfile-only"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(saved_spec(&app, DEP).as_deref(), Some("100.1.0"));
}

#[test]
fn a_range_operator_flag_applies_to_a_linked_workspace_package() {
    for (protocol, version, declared, flag, saved) in [
        ("true", "1.2.0", "workspace:^1.0.0", "--save-exact", "workspace:1.2.0"),
        ("false", "1.2.0", "^1.0.0", "--save-exact", "1.2.0"),
        ("rolling", "1.2.0", "workspace:~", "--save-exact", "workspace:~"),
        (
            "true",
            "1.2.0-beta.1",
            "workspace:^1.2.0-beta.1",
            "--save-prefix=^",
            "workspace:^1.2.0-beta.1",
        ),
        ("true", "1.2.0-beta.1", "workspace:^1.2.0-beta.1", "--tilde", "workspace:~1.2.0-beta.1"),
    ] {
        eprintln!("CASE: saveWorkspaceProtocol: {protocol}, {declared} {flag}");
        let (root, app) = workspace_with_lib(
            &linking_settings(Some(protocol)),
            &[("ws-lib", version)],
            "packages/app/package.json",
        );
        write_json(
            &app.join("package.json"),
            &serde_json::json!({ "name": "ws-app", "dependencies": { "ws-lib": declared } }),
        );

        pnpm_in(&app)
            .with_args(["add", "ws-lib", flag, "--lockfile-only"])
            .assert()
            .success();

        assert_eq!(saved_spec(&app, "ws-lib").as_deref(), Some(saved));
        drop(root);
    }
}
