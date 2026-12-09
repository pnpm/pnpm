//! `pnpm install --filter '<project>><dependency>'`: an install from the
//! lockfile narrowed to some direct dependencies of the selected projects.

pub use _utils::*;

use crate::_utils;

use pnpm_package_manifest::DependencyGroup;
use serde_json::Value;
use std::path::Path;

const HELLO: &str = "@pnpm.e2e/hello-world-js-bin";
const NO_DEPS: &str = "@foo/no-deps";
const PARENT: &str = "@pnpm.e2e/pkg-with-1-dep";

fn locked_workspace() -> (WorkspaceFixture, std::path::PathBuf) {
    let fixture = WorkspaceFixture::new();
    fixture.write_root_manifest(
        "workspace-root",
        ManifestDeps {
            prod: &[(HELLO, "1.0.0")],
            dev: &[(PARENT, "100.0.0")],
            ..Default::default()
        },
    );
    let app = fixture.project(
        "app",
        "app",
        ManifestDeps { prod: &[(NO_DEPS, "1.0.0")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);
    (fixture, app)
}

fn error_code(output: &std::process::Output) -> String {
    ndjson_records(output)
        .into_iter()
        .find(|record| record["level"] == "error")
        .and_then(|record| record["code"].as_str().map(str::to_string))
        .unwrap_or_else(|| {
            panic!("no error record\nstderr:\n{}", String::from_utf8_lossy(&output.stderr))
        })
}

fn reports_up_to_date(records: &[Value]) -> bool {
    records
        .iter()
        .any(|record| record["message"] == "Already up to date")
}

fn assert_links(project: &Path, linked: &[&str], absent: &[&str]) {
    for name in linked {
        assert!(has_link(project, name), "{name} must be linked in {}", project.display());
    }
    for name in absent {
        assert!(!has_link(project, name), "{name} must not be linked in {}", project.display());
    }
}

#[test]
fn installs_only_the_named_dependency() {
    let (fixture, app) = locked_workspace();
    let wanted = std::fs::read(fixture.workspace.join("pnpm-lock.yaml")).expect("read lockfile");

    fixture.run(["--filter", &format!(".>{HELLO}"), "install"]);

    assert_links(&fixture.workspace, &[HELLO], &[PARENT]);
    assert!(!app.join("node_modules").exists(), "app must not be materialized");
    assert!(!fixture.slot(PARENT, "100.0.0").exists(), "the dev dependency must not be fetched");
    assert!(
        !has_snapshot(&fixture.current(), PARENT, "100.0.0"),
        "the current lockfile must not record the dependency left out",
    );
    assert_eq!(
        std::fs::read(fixture.workspace.join("pnpm-lock.yaml")).expect("read lockfile"),
        wanted,
        "the wanted lockfile must not change",
    );
}

#[test]
fn a_plain_install_after_a_dependency_filtered_one_installs_the_rest() {
    let (fixture, _) = locked_workspace();
    fixture.run(["--filter", &format!(".>{HELLO}"), "install"]);

    let records = fixture.run(["install"]);

    assert!(!reports_up_to_date(&records), "the narrowed tree must not count as up to date");
    assert_links(&fixture.workspace, &[HELLO, PARENT], &[]);
}

#[test]
fn installs_only_the_named_dependency_with_the_hoisted_linker() {
    let (fixture, _) = locked_workspace();
    fixture.append_workspace_yaml("nodeLinker: hoisted\n");

    fixture.run(["--filter", &format!(".>{HELLO}"), "install"]);

    assert!(
        fixture.workspace
            .join("node_modules")
            .join(HELLO)
            .is_dir(),
        "{HELLO} must be installed",
    );
    assert!(
        !fixture.workspace
            .join("node_modules")
            .join(PARENT)
            .exists(),
        "the dev dependency must not be installed",
    );
}

#[test]
fn a_group_selector_installs_that_group() {
    let (fixture, _) = locked_workspace();

    fixture.run(["--filter", ".>:dev", "install"]);

    assert_links(&fixture.workspace, &[PARENT], &[HELLO]);
}

#[test]
fn removes_the_dependencies_the_selector_leaves_out() {
    let (fixture, _) = locked_workspace();
    fixture.run(["install"]);
    assert_links(&fixture.workspace, &[HELLO, PARENT], &[]);

    fixture.run(["--filter", &format!(".>{HELLO}"), "install"]);

    assert_links(&fixture.workspace, &[HELLO], &[PARENT]);
}

#[test]
fn narrows_a_workspace_project_and_leaves_out_the_root() {
    let (fixture, app) = locked_workspace();

    fixture.run(["--filter", "app>:prod", "install"]);

    assert_links(&app, &[NO_DEPS], &[]);
    assert_links(&fixture.workspace, &[], &[HELLO, PARENT]);
}

#[test]
fn a_project_selected_without_a_dependency_part_keeps_every_dependency() {
    let (fixture, app) = locked_workspace();

    fixture.run(["--filter", &format!(".>{HELLO}"), "--filter", "app", "install"]);

    assert_links(&fixture.workspace, &[HELLO], &[PARENT]);
    assert_links(&app, &[NO_DEPS], &[]);
}

#[test]
fn a_selector_that_matches_no_dependency_fails() {
    let (fixture, _) = locked_workspace();

    let output = fixture.command_at(&fixture.workspace, ["--filter", ".>left-pad", "install"]);

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_NO_MATCHING_DEPENDENCY");
}

#[test]
fn a_selector_that_matches_no_dependency_fails_beside_a_plain_selector() {
    let (fixture, _) = locked_workspace();

    let output = fixture.command_at(
        &fixture.workspace,
        ["--filter", ".>left-pad", "--filter", ".", "install"],
    );

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_NO_MATCHING_DEPENDENCY");
}

#[test]
fn fails_when_the_lockfile_is_out_of_date() {
    let (fixture, _) = locked_workspace();
    fixture.write_root_manifest(
        "workspace-root",
        ManifestDeps { prod: &[(HELLO, "1.0.0"), (NO_DEPS, "1.0.0")], ..Default::default() },
    );

    let output =
        fixture.command_at(&fixture.workspace, ["--filter", &format!(".>{HELLO}"), "install"]);

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_OUTDATED_LOCKFILE");
}

#[test]
fn other_commands_reject_a_dependency_selector() {
    let (fixture, _) = locked_workspace();

    let output =
        fixture.command_at(&fixture.workspace, ["--filter", &format!(".>{HELLO}"), "list"]);

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_DEPENDENCY_SELECTOR_UNSUPPORTED");
}

#[test]
fn an_invalid_dependency_selector_fails() {
    let (fixture, _) = locked_workspace();

    let output = fixture.command_at(&fixture.workspace, ["--filter", "app>", "install"]);

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_INVALID_DEPENDENCY_SELECTOR");
}

fn add_script(fixture: &WorkspaceFixture) {
    let manifest_path = fixture.workspace.join("package.json");
    let mut manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).expect("read package.json"))
            .expect("parse package.json");
    manifest["scripts"] = serde_json::json!({ "hello": "echo hello" });
    std::fs::write(&manifest_path, manifest.to_string()).expect("write package.json");
}

#[test]
fn verify_deps_before_run_accepts_a_dependency_filtered_install() {
    let (fixture, _) = locked_workspace();
    fixture.append_workspace_yaml("verifyDepsBeforeRun: error\n");
    add_script(&fixture);
    fixture.run(["install", "--lockfile-only"]);
    fixture.run(["--filter", &format!(".>{HELLO}"), "install"]);

    fixture.run(["run", "hello"]);

    assert_links(&fixture.workspace, &[HELLO], &[PARENT]);
}

#[test]
fn verify_deps_before_run_repeats_the_dependency_filters() {
    let (fixture, _) = locked_workspace();
    fixture.append_workspace_yaml("verifyDepsBeforeRun: install\n");
    add_script(&fixture);
    fixture.run(["install", "--lockfile-only"]);
    fixture.run(["--filter", &format!(".>{HELLO}"), "install"]);
    fixture.write_root_manifest(
        "workspace-root",
        ManifestDeps {
            prod: &[(HELLO, "1.0.0"), (NO_DEPS, "1.0.0")],
            dev: &[(PARENT, "100.0.0")],
            ..Default::default()
        },
    );
    add_script(&fixture);
    fixture.run(["install", "--lockfile-only"]);

    let records = fixture.run(["run", "hello"]);

    assert!(
        records
            .iter()
            .any(|record| record["name"] == "pnpm:stage"),
        "the outdated lockfile must make the run install first",
    );
    assert_links(&fixture.workspace, &[HELLO], &[PARENT, NO_DEPS]);
}

#[test]
fn verify_deps_before_run_repeats_the_dependency_filters_from_a_project_directory() {
    let (fixture, app) = locked_workspace();
    fixture.append_workspace_yaml("verifyDepsBeforeRun: install\n");
    write_project_manifest(
        &app,
        "app",
        ManifestDeps { prod: &[(NO_DEPS, "1.0.0")], ..Default::default() },
    );
    let manifest_path = app.join("package.json");
    let mut manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).expect("read package.json"))
            .expect("parse package.json");
    manifest["scripts"] = serde_json::json!({ "hello": "echo hello" });
    std::fs::write(&manifest_path, manifest.to_string()).expect("write package.json");
    fixture.run(["install", "--lockfile-only"]);
    fixture.run(["--filter", &format!(".>{HELLO}"), "install"]);
    fixture.write_root_manifest(
        "workspace-root",
        ManifestDeps {
            prod: &[(HELLO, "1.0.0"), (NO_DEPS, "1.0.0")],
            dev: &[(PARENT, "100.0.0")],
            ..Default::default()
        },
    );
    fixture.run(["install", "--lockfile-only"]);

    let output = fixture.command_at(&app, ["run", "hello"]);

    assert_success(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("The install that runs before scripts failed"),
        "the install the run starts must succeed:\n{stderr}",
    );
    assert!(
        ndjson_records(&output)
            .iter()
            .any(|record| record["name"] == "pnpm:stage"),
        "the outdated lockfile must make the run install first",
    );
    assert_links(&fixture.workspace, &[HELLO], &[PARENT, NO_DEPS]);
}

#[test]
fn installs_only_the_named_dependency_with_a_lockfile_in_another_directory() {
    let fixture = WorkspaceFixture::new();
    fixture.write_root_manifest(
        "workspace-root",
        ManifestDeps {
            prod: &[(HELLO, "1.0.0")],
            dev: &[(PARENT, "100.0.0")],
            ..Default::default()
        },
    );
    fixture.append_workspace_yaml("lockfileDir: ..\n");
    fixture.run(["install", "--lockfile-only"]);

    fixture.run(["--filter", &format!(".>{HELLO}"), "install"]);

    assert_links(&fixture.workspace, &[HELLO], &[PARENT]);
}

#[test]
fn a_selector_whose_project_matches_nothing_fails() {
    let (fixture, _) = locked_workspace();

    let output = fixture.command_at(
        &fixture.workspace,
        ["--filter", "missing-project>eslint", "--filter", &format!(".>{HELLO}"), "install"],
    );

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_NO_MATCHING_DEPENDENCY");
}

#[test]
fn a_dry_run_rejects_a_dependency_selector() {
    let (fixture, _) = locked_workspace();

    let output = fixture.command_at(
        &fixture.workspace,
        ["--filter", &format!(".>{HELLO}"), "install", "--dry-run"],
    );

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_DEPENDENCY_SELECTOR_CONFLICT");
}

#[test]
fn the_workspace_state_records_every_selector_of_the_install() {
    let (fixture, app) = locked_workspace();

    fixture.run_at(
        &app,
        ["--filter", &format!(".>{NO_DEPS}"), "--filter", "workspace-root", "install"],
    );

    assert_eq!(
        fixture.state().settings.dependency_filters,
        Some(vec![format!("./packages/app>{NO_DEPS}"), "workspace-root".to_string()]),
    );
    assert_links(&app, &[NO_DEPS], &[]);
    assert_links(&fixture.workspace, &[HELLO, PARENT], &[]);
}

#[test]
fn does_not_link_a_local_dependency_the_selector_leaves_out() {
    let fixture = WorkspaceFixture::new();
    let local = fixture.workspace.join("local");
    write_project_manifest(&local, "local", ManifestDeps::default());
    fixture.write_root_manifest(
        "workspace-root",
        ManifestDeps { prod: &[(HELLO, "1.0.0"), ("local", "link:./local")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);

    fixture.run(["--filter", &format!(".>{HELLO}"), "install"]);

    assert_links(&fixture.workspace, &[HELLO], &["local"]);
}

#[test]
fn filter_prod_rejects_being_combined_with_a_dependency_selector() {
    let (fixture, _) = locked_workspace();

    let output = fixture.command_at(
        &fixture.workspace,
        ["--filter", &format!(".>{HELLO}"), "--filter-prod", "app", "install"],
    );

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_INVALID_DEPENDENCY_SELECTOR");
}

#[test]
fn virtual_store_only_rejects_a_dependency_selector() {
    let (fixture, _) = locked_workspace();
    fixture.append_workspace_yaml("virtualStoreOnly: true\n");

    let output =
        fixture.command_at(&fixture.workspace, ["--filter", &format!(".>{HELLO}"), "install"]);

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_DEPENDENCY_SELECTOR_CONFLICT");
}

#[test]
fn exclude_links_from_lockfile_rejects_a_dependency_selector() {
    let (fixture, _) = locked_workspace();
    fixture.append_workspace_yaml("excludeLinksFromLockfile: true\n");

    let output =
        fixture.command_at(&fixture.workspace, ["--filter", &format!(".>{HELLO}"), "install"]);

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_DEPENDENCY_SELECTOR_CONFLICT");
}

/// A workspace whose root depends on `HELLO` and on a local tarball that
/// requires a newer Node.js than the pinned `nodeVersion`, with
/// `engineStrict` set after the lockfile was written.
fn workspace_with_an_incompatible_local_tarball() -> WorkspaceFixture {
    let fixture = WorkspaceFixture::new();
    std::fs::write(
        fixture.workspace.join("incompatible.tgz"),
        gzipped_tarball(&[(
            "package/package.json",
            r#"{"name":"incompatible","version":"1.0.0","engines":{"node":">=999"}}"#,
        )]),
    )
    .expect("write the local tarball");
    fixture.write_root_manifest(
        "workspace-root",
        ManifestDeps {
            prod: &[(HELLO, "1.0.0"), ("incompatible", "file:./incompatible.tgz")],
            ..Default::default()
        },
    );
    fixture.run(["install", "--lockfile-only"]);
    fixture.append_workspace_yaml("engineStrict: true\nnodeVersion: 20.0.0\n");
    fixture
}

#[test]
fn an_incompatible_local_tarball_the_selector_leaves_out_does_not_fail_the_install() {
    let fixture = workspace_with_an_incompatible_local_tarball();

    fixture.run(["--filter", &format!(".>{HELLO}"), "install"]);

    assert_links(&fixture.workspace, &[HELLO], &["incompatible"]);
}

#[test]
fn an_incompatible_local_tarball_the_selector_keeps_fails_the_install() {
    let fixture = workspace_with_an_incompatible_local_tarball();

    let output = fixture.command_at(&fixture.workspace, ["--filter", ".>incompatible", "install"]);

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_UNSUPPORTED_ENGINE");
}

/// A hoisted workspace, already installed, whose `app` project has a local
/// tarball in `group`, and that tarball replaced since.
fn hoisted_workspace_with_a_replaced_tarball(group: DependencyGroup) -> WorkspaceFixture {
    let fixture = WorkspaceFixture::new();
    let tool_manifest = r#"{"name":"tool","version":"1.0.0"}"#;
    std::fs::write(
        fixture.workspace.join("tool.tgz"),
        gzipped_tarball(&[("package/package.json", tool_manifest)]),
    )
    .expect("write the local tarball");
    fixture.write_root_manifest(
        "workspace-root",
        ManifestDeps { prod: &[(HELLO, "1.0.0")], ..Default::default() },
    );
    let tool: &[(&str, &str)] = &[("tool", "file:../../tool.tgz")];
    let (dev, optional) = match group {
        DependencyGroup::Dev => (tool, &[][..]),
        _ => (&[][..], tool),
    };
    fixture.project(
        "app",
        "app",
        ManifestDeps { prod: &[(NO_DEPS, "1.0.0")], dev, optional, ..Default::default() },
    );
    fixture.append_workspace_yaml("nodeLinker: hoisted\n");
    fixture.run(["install"]);
    std::fs::write(
        fixture.workspace.join("tool.tgz"),
        gzipped_tarball(&[("package/package.json", tool_manifest), ("package/index.js", "1")]),
    )
    .expect("replace the local tarball");
    fixture
}

#[test]
fn a_replaced_tarball_a_retained_hoisted_project_reaches_fails_a_production_install() {
    let fixture = hoisted_workspace_with_a_replaced_tarball(DependencyGroup::Dev);

    let output = fixture.command_at(
        &fixture.workspace,
        ["--filter", &format!(".>{HELLO}"), "install", "--prod", "--frozen-lockfile"],
    );

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_TARBALL_INTEGRITY");
}

#[test]
fn a_production_install_of_a_hoisted_project_ignores_its_replaced_dev_tarball() {
    let fixture = hoisted_workspace_with_a_replaced_tarball(DependencyGroup::Dev);

    fixture.run(["--filter", "app", "install", "--prod", "--frozen-lockfile"]);
}

#[test]
fn a_replaced_optional_tarball_a_retained_hoisted_project_reaches_fails_without_optional() {
    let fixture = hoisted_workspace_with_a_replaced_tarball(DependencyGroup::Optional);

    let output = fixture.command_at(
        &fixture.workspace,
        ["--filter", ".", "install", "--no-optional", "--frozen-lockfile"],
    );

    assert_failure(&output);
    assert_eq!(error_code(&output), "ERR_PNPM_TARBALL_INTEGRITY");
}

#[test]
fn an_install_without_optional_of_a_hoisted_project_ignores_its_replaced_optional_tarball() {
    let fixture = hoisted_workspace_with_a_replaced_tarball(DependencyGroup::Optional);

    fixture.run(["--filter", "app", "install", "--no-optional", "--frozen-lockfile"]);
}
