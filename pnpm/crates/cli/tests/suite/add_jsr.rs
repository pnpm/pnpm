//! `pnpm add` over `jsr:` selectors, the shape reported in
//! [pnpm/pnpm#14590](https://github.com/pnpm/pnpm/issues/14590).

use crate::_utils;

use _utils::{
    dependency_spec,
    pnpm_in,
    read_lockfile,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_lockfile::{
    Lockfile,
    PkgName,
    ResolvedDependencySpec,
};
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use pretty_assertions::assert_eq;
use std::fs;
use tempfile::TempDir;

/// `jsr:` specifiers resolve through the `@jsr` scope, which defaults to
/// `npm.jsr.io`; point it at the mocked registry, which serves the
/// `@jsr/pnpm-e2e__bar` fixture up to 2.0.0.
fn setup() -> (TempDir, std::path::PathBuf, AddMockedRegistry) {
    route_jsr_to_the_mocked_registry(CommandTempCwd::init().add_mocked_registry())
}

fn route_jsr_to_the_mocked_registry(
    cwd: CommandTempCwd<AddMockedRegistry>,
) -> (TempDir, std::path::PathBuf, AddMockedRegistry) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } = cwd;
    let npmrc = fs::read_to_string(&npmrc_info.npmrc_path).expect("read the harness .npmrc");
    let jsr_registry = npmrc_info.mock_instance.url();
    fs::write(&npmrc_info.npmrc_path, format!("{npmrc}@jsr:registry={jsr_registry}\n"))
        .expect("write .npmrc");
    fs::write(workspace.join("package.json"), r#"{ "name": "test-add-jsr", "version": "1.0.0" }"#)
        .expect("write package.json");
    (root, workspace, npmrc_info)
}

fn root_dependency<'a>(lockfile: &'a Lockfile, alias: &str) -> &'a ResolvedDependencySpec {
    let alias: PkgName = alias.parse().expect("parse alias");
    lockfile.importers
        .get(Lockfile::ROOT_IMPORTER_KEY)
        .expect("root importer")
        .dependencies
        .as_ref()
        .expect("root dependencies")
        .get(&alias)
        .expect("the added dependency")
}

#[test]
fn add_saves_a_jsr_selector_under_its_jsr_name() {
    let (root, workspace, anchor) = setup();

    pnpm_in(&workspace)
        .with_args(["add", "jsr:@pnpm-e2e/bar"])
        .assert()
        .success();

    assert_eq!(
        dependency_spec(&workspace, "dependencies", "@pnpm-e2e/bar").as_deref(),
        Some("jsr:^2.0.0"),
    );
    let lockfile = read_lockfile(&workspace.join(Lockfile::FILE_NAME));
    let entry = root_dependency(&lockfile, "@pnpm-e2e/bar");
    assert_eq!(entry.specifier, "jsr:^2.0.0");
    assert_eq!(entry.version.to_string(), "@jsr/pnpm-e2e__bar@2.0.0");
    assert!(workspace.join("node_modules/@pnpm-e2e/bar/package.json").exists());

    drop((root, anchor));
}

#[test]
fn add_keeps_the_range_operator_a_jsr_selector_asks_for() {
    let (root, workspace, anchor) = setup();

    pnpm_in(&workspace)
        .with_args(["add", "jsr:@pnpm-e2e/bar@1.0"])
        .assert()
        .success();

    assert_eq!(
        dependency_spec(&workspace, "dependencies", "@pnpm-e2e/bar").as_deref(),
        Some("jsr:~1.0.1"),
    );
    let lockfile = read_lockfile(&workspace.join(Lockfile::FILE_NAME));
    let entry = root_dependency(&lockfile, "@pnpm-e2e/bar");
    assert_eq!(entry.specifier, "jsr:~1.0.1");
    assert_eq!(entry.version.to_string(), "@jsr/pnpm-e2e__bar@1.0.1");

    drop((root, anchor));
}

/// A `jsr:` selector with no version resolves the `tag` setting.
#[test]
fn add_resolves_a_versionless_jsr_selector_to_the_configured_tag() {
    let (root, workspace, anchor) = route_jsr_to_the_mocked_registry(
        CommandTempCwd::init().add_mocked_registry_with_own_storage(),
    );
    anchor.set_dist_tag("@jsr/pnpm-e2e__bar", "1.0.0", "dev");
    _utils::append_workspace_yaml_key(&workspace, "tag", "dev");

    pnpm_in(&workspace)
        .with_args(["add", "jsr:@pnpm-e2e/bar", "--lockfile-only"])
        .assert()
        .success();

    assert_eq!(
        dependency_spec(&workspace, "dependencies", "@pnpm-e2e/bar").as_deref(),
        Some("jsr:^1.0.0"),
    );
    let lockfile = read_lockfile(&workspace.join(Lockfile::FILE_NAME));
    let entry = root_dependency(&lockfile, "@pnpm-e2e/bar");
    assert_eq!(entry.version.to_string(), "@jsr/pnpm-e2e__bar@1.0.0");
    drop((root, anchor));
}

#[test]
fn save_exact_replaces_the_operator_of_a_declared_jsr_specifier() {
    for (alias, declared, saved) in [
        ("@pnpm-e2e/bar", "jsr:^1.0.0", "jsr:1.1.0"),
        ("@pnpm-e2e/bar", "jsr:", "jsr:2.0.0"),
        ("my-bar", "jsr:@pnpm-e2e/bar@^1.0.0", "jsr:@pnpm-e2e/bar@1.1.0"),
        ("my-bar", "jsr:@pnpm-e2e/bar", "jsr:@pnpm-e2e/bar@2.0.0"),
    ] {
        eprintln!("CASE: {alias} {declared}");
        let (root, workspace, anchor) = setup();
        fs::write(
            workspace.join("package.json"),
            serde_json::json!({ "dependencies": { (alias): declared } }).to_string(),
        )
        .expect("write package.json");

        pnpm_in(&workspace)
            .with_args(["add", alias, "--save-exact", "--lockfile-only"])
            .assert()
            .success();

        assert_eq!(dependency_spec(&workspace, "dependencies", alias).as_deref(), Some(saved));
        drop((root, anchor));
    }
}
