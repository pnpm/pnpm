//! Which version `latest` stands for while `minimumReleaseAge` hides the first
//! stable version of a new major (pnpm/pnpm#19324, pnpm/pnpm#16388).
use super::{
    dep_spec,
    pacquet,
    setup,
    write_manifest,
};
use crate::_utils::{
    append_workspace_yaml_key,
    bravo_dep_mature_up_to_1_0_1_minimum_release_age,
    lockfile_package_keys,
    set_minimum_release_age,
};
use assert_cmd::prelude::*;
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::Path,
};

/// Published at 1.0.0, 2.0.0-beta.0, and 2.0.0, of which only 2.0.0, the
/// `latest` tag, is newer than [`hide_new_major`]'s cutoff.
const NEXT_MAJOR_BETA: &str = "@pnpm.e2e/next-major-beta";

fn hide_new_major(workspace: &Path) {
    set_minimum_release_age(workspace, bravo_dep_mature_up_to_1_0_1_minimum_release_age());
}

fn declare(workspace: &Path, specifier: &str) {
    write_manifest(workspace, &format!(r#"{{ "{NEXT_MAJOR_BETA}": "{specifier}" }}"#));
}

/// The specifier and the locked version after `args` run in a project that
/// declares `specifier` and has installed it.
fn after_command(specifier: &str, args: &[&str]) -> (Option<String>, Vec<String>) {
    let (root, workspace, anchor) = setup();
    hide_new_major(&workspace);
    declare(&workspace, specifier);
    pacquet(&workspace, ["install"]).assert().success();

    pacquet(&workspace, args).assert().success();

    let outcome = (dep_spec(&workspace, NEXT_MAJOR_BETA), lockfile_package_keys(&workspace));
    drop((root, anchor));
    outcome
}

fn locked(version: &str) -> Vec<String> {
    vec![format!("{NEXT_MAJOR_BETA}@{version}")]
}

#[test]
fn update_latest_keeps_a_stable_project_on_stable_versions() {
    let (specifier, packages) = after_command("^1.0.0", &["update", "--latest"]);
    assert_eq!(specifier.as_deref(), Some("^1.0.0"));
    assert_eq!(packages, locked("1.0.0"));
}

#[test]
fn update_to_the_latest_tag_keeps_a_stable_project_on_stable_versions() {
    let selector = format!("{NEXT_MAJOR_BETA}@latest");
    let (specifier, packages) = after_command("^1.0.0", &["update", &selector]);
    assert_eq!(specifier.as_deref(), Some("^1.0.0"));
    assert_eq!(packages, locked("1.0.0"));
}

#[test]
fn add_latest_keeps_a_stable_project_on_stable_versions() {
    let selector = format!("{NEXT_MAJOR_BETA}@latest");
    let (specifier, packages) = after_command("^1.0.0", &["add", &selector]);
    assert_eq!(specifier.as_deref(), Some("^1.0.0"));
    assert_eq!(packages, locked("1.0.0"));
}

#[test]
fn add_latest_reads_the_declared_version_from_the_catalog() {
    let (root, workspace, anchor) = setup();
    hide_new_major(&workspace);
    append_workspace_yaml_key(
        &workspace,
        "catalog",
        serde_json::json!({ NEXT_MAJOR_BETA: "^1.0.0" }),
    );
    declare(&workspace, "catalog:");
    pacquet(&workspace, ["install"]).assert().success();

    let selector = format!("{NEXT_MAJOR_BETA}@latest");
    pacquet(&workspace, ["add", &selector]).assert().success();

    assert_eq!(lockfile_package_keys(&workspace), locked("1.0.0"));
    drop((root, anchor));
}

#[test]
fn update_latest_keeps_a_prerelease_project_on_the_new_major() {
    let (specifier, packages) = after_command("^2.0.0-beta.0", &["update", "--latest"]);
    assert_eq!(specifier.as_deref(), Some("^2.0.0-beta.0"));
    assert_eq!(packages, locked("2.0.0-beta.0"));
}

/// `^1.0.0-beta.0` admits prereleases, but the project is on stable 1.0.0.
#[test]
fn the_locked_stable_version_decides_over_a_prerelease_range() {
    let selector = format!("{NEXT_MAJOR_BETA}@latest");
    for args in [["update", "--latest"], ["update", &selector], ["add", &selector]] {
        let (_, packages) = after_command("^1.0.0-beta.0", &args);
        assert_eq!(packages, locked("1.0.0"), "{args:?}");
    }
}

/// The production alias is on the prerelease under the same range, and only
/// the locked version of the dependency being added may decide.
#[test]
fn add_latest_reads_the_locked_version_of_the_added_dependency() {
    let (root, workspace, anchor) = setup();
    hide_new_major(&workspace);
    let manifest = |aliased: &str, added: &str| {
        let manifest = serde_json::json!({
            "dependencies": { "aliased": format!("npm:{NEXT_MAJOR_BETA}@{aliased}") },
            "devDependencies": { NEXT_MAJOR_BETA: added },
        });
        fs::write(workspace.join("package.json"), manifest.to_string()).expect("write manifest");
    };
    manifest("2.0.0-beta.0", "1.0.0");
    pacquet(&workspace, ["install"]).assert().success();
    let range = "^1.0.0-beta.0 || ^2.0.0-beta.0";
    manifest(range, range);

    let selector = format!("{NEXT_MAJOR_BETA}@latest");
    pacquet(&workspace, ["add", "--save-dev", "--lockfile-only", &selector]).assert().success();

    let manifest = fs::read_to_string(workspace.join("package.json")).expect("read manifest");
    let manifest: serde_json::Value = serde_json::from_str(&manifest).expect("parse manifest");
    let saved = manifest["devDependencies"][NEXT_MAJOR_BETA].as_str().expect("saved specifier");
    assert!(saved.contains("1.0.0") && !saved.contains("2.0.0"), "{saved}");
    drop((root, anchor));
}

/// The lockfile and the catalog record an `npm:` alias under the alias.
#[test]
fn add_latest_reads_the_locked_version_of_an_alias() {
    let target = format!("npm:{NEXT_MAJOR_BETA}@^1.0.0-beta.0");
    for declared in [target.as_str(), "catalog:"] {
        let (root, workspace, anchor) = setup();
        hide_new_major(&workspace);
        append_workspace_yaml_key(&workspace, "catalog", serde_json::json!({ "aliased": target }));
        write_manifest(&workspace, &format!(r#"{{ "aliased": "{declared}" }}"#));
        pacquet(&workspace, ["install"]).assert().success();

        let selector = format!("aliased@npm:{NEXT_MAJOR_BETA}@latest");
        pacquet(&workspace, ["add", &selector]).assert().success();

        assert_eq!(lockfile_package_keys(&workspace), locked("1.0.0"), "{declared}");
        drop((root, anchor));
    }
}

/// The range starts at a stable version, but the project is on 2.0.0-beta.0.
#[test]
fn the_locked_prerelease_decides_over_a_stable_range() {
    let selector = format!("{NEXT_MAJOR_BETA}@latest");
    for args in [["update", "--latest"], ["update", &selector], ["add", &selector]] {
        let (_, packages) = after_command("^1.0.0 || ^2.0.0-beta.0", &args);
        assert_eq!(packages, locked("2.0.0-beta.0"), "{args:?}");
    }
}

/// `*` names no version, so the locked one decides.
#[test]
fn update_keeps_a_locked_stable_version_stable() {
    let (root, workspace, anchor) = setup();
    declare(&workspace, "1.0.0");
    pacquet(&workspace, ["install"]).assert().success();
    hide_new_major(&workspace);
    declare(&workspace, "*");

    pacquet(&workspace, ["update"]).assert().success();

    assert_eq!(lockfile_package_keys(&workspace), locked("1.0.0"));
    drop((root, anchor));
}

#[test]
fn outdated_does_not_offer_a_prerelease_to_a_stable_project() {
    for specifier in ["^1.0.0", "^1.0.0-beta.0"] {
        let (root, workspace, anchor) = setup();
        hide_new_major(&workspace);
        declare(&workspace, specifier);
        pacquet(&workspace, ["install"]).assert().success();

        let output = pacquet(&workspace, ["outdated"]).output().expect("run pnpm outdated");

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(0), "{specifier}: {stdout}");
        drop((root, anchor));
    }
}

#[test]
fn add_without_a_version_in_a_new_project_uses_the_prerelease() {
    let (root, workspace, anchor) = setup();
    hide_new_major(&workspace);
    write_manifest(&workspace, "{}");

    pacquet(&workspace, ["add", NEXT_MAJOR_BETA]).assert().success();

    assert_eq!(lockfile_package_keys(&workspace), locked("2.0.0-beta.0"));
    drop((root, anchor));
}
