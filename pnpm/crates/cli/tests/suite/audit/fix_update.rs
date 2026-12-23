use super::{
    advisory_response,
    pnpm_cmd,
};
use assert_cmd::assert::OutputAssertExt;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::{
    fs,
    path::Path,
};

const VULNERABLE_PKG: &str = "@pnpm.e2e/multi-version-a";
const UNRELATED_PKG: &str = "@pnpm.e2e/multi-version-b";

/// The lockfile pins a vulnerable `multi-version-a@2.0.0`, a safe copy of the
/// same package at 1.0.0, and `multi-version-b@3.0.0`, and every range admits
/// a newer version. Only the vulnerable version may move.
#[test]
fn audit_fix_update_re_resolves_only_vulnerable_versions() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpr_url = npmrc_info.mock_instance.url();

    write_manifest(&workspace, ["2.0.0", "1.0.0", "3.0.0"]);
    pnpm_cmd(&workspace, ["install"]).assert().success();
    write_manifest(&workspace, ["^2.0.0", "^1.0.0", "^3.0.0"]);
    pnpm_cmd(&workspace, ["install"]).assert().success();
    let lockfile = read_lockfile(&workspace);
    eprintln!("LOCKFILE BEFORE AUDIT:\n{lockfile}");
    for locked in ["multi-version-a@2.0.0", "multi-version-a@1.0.0", "multi-version-b@3.0.0"] {
        assert!(lockfile.contains(locked), "the install should keep {locked} locked");
    }

    let audit_registry = AuditRegistry::start(&workspace, pnpr_url);
    fix_with_update(&workspace);

    let lockfile = read_lockfile(&workspace);
    eprintln!("LOCKFILE AFTER AUDIT:\n{lockfile}");
    for kept in ["multi-version-a@1.0.0", "multi-version-a@2.1.0", "multi-version-b@3.0.0"] {
        assert!(lockfile.contains(kept), "the lockfile should hold {kept}");
    }
    for moved in ["multi-version-a@1.0.1", "multi-version-a@2.0.0", "multi-version-b@3.1.0"] {
        assert!(!lockfile.contains(moved), "the lockfile should not hold {moved}");
    }
    assert_eq!(
        read_dependencies(&workspace),
        serde_json::json!({
            VULNERABLE_PKG: "^2.1.0",
            "multi-version-a-1": format!("npm:{VULNERABLE_PKG}@^1.0.0"),
            UNRELATED_PKG: "^3.0.0",
        }),
    );
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

#[test]
fn audit_fix_update_writes_a_changeset_when_the_setting_enables_it() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpr_url = npmrc_info.mock_instance.url();

    write_manifest(&workspace, ["2.0.0", "1.0.0", "3.0.0"]);
    pnpm_cmd(&workspace, ["install"]).assert().success();
    write_manifest(&workspace, ["^2.0.0", "^1.0.0", "^3.0.0"]);
    pnpm_cmd(&workspace, ["install"]).assert().success();
    enable_update_changesets(&workspace);

    let audit_registry = AuditRegistry::start(&workspace, pnpr_url);
    fix_with_update(&workspace);

    assert_eq!(
        generated_changesets(&workspace),
        ["---\n\"audit-fix-update\": patch\n---\n\nUpdate dependencies.\n"],
    );
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

#[test]
fn audit_fix_update_writes_no_changeset_by_default() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpr_url = npmrc_info.mock_instance.url();

    write_manifest(&workspace, ["2.0.0", "1.0.0", "3.0.0"]);
    pnpm_cmd(&workspace, ["install"]).assert().success();
    write_manifest(&workspace, ["^2.0.0", "^1.0.0", "^3.0.0"]);
    pnpm_cmd(&workspace, ["install"]).assert().success();
    fs::create_dir_all(workspace.join(".changeset")).expect("create .changeset");

    let audit_registry = AuditRegistry::start(&workspace, pnpr_url);
    fix_with_update(&workspace);

    assert_eq!(read_dependencies(&workspace)[VULNERABLE_PKG], "^2.1.0");
    assert_eq!(generated_changesets(&workspace), Vec::<String>::new());
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

#[test]
fn audit_fix_update_rejects_an_invalid_changeset_config_before_updating() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpr_url = npmrc_info.mock_instance.url();

    write_manifest(&workspace, ["2.0.0", "1.0.0", "3.0.0"]);
    pnpm_cmd(&workspace, ["install"]).assert().success();
    write_manifest(&workspace, ["^2.0.0", "^1.0.0", "^3.0.0"]);
    pnpm_cmd(&workspace, ["install"]).assert().success();
    let dependencies = read_dependencies(&workspace);
    let lockfile = read_lockfile(&workspace);
    enable_update_changesets(&workspace);
    fs::write(workspace.join(".changeset/config.json"), "{").expect("write config.json");

    let audit_registry = AuditRegistry::start(&workspace, pnpr_url);
    let output = pnpm_cmd(&workspace, ["audit", "--fix", "update"])
        .output()
        .expect("run audit --fix update");

    assert!(!output.status.success(), "an invalid changeset config must fail the fix");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_INVALID_CHANGESET_CONFIG"), "unexpected error: {stderr}");
    assert_eq!(read_dependencies(&workspace), dependencies);
    assert_eq!(read_lockfile(&workspace), lockfile);
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

#[test]
fn audit_fix_update_changes_nothing_when_no_advisory_is_selected() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpr_url = npmrc_info.mock_instance.url();

    write_manifest(&workspace, ["2.0.0", "1.0.1", "3.0.0"]);
    pnpm_cmd(&workspace, ["install"]).assert().success();
    write_manifest(&workspace, ["2.0.0", "^1.0.0", "3.0.0"]);
    pnpm_cmd(&workspace, ["install"]).assert().success();
    let dependencies = read_dependencies(&workspace);
    let lockfile = read_lockfile(&workspace);
    assert!(lockfile.contains("multi-version-a@1.0.1"));
    enable_update_changesets(&workspace);
    fs::write(workspace.join(".changeset/config.json"), "{").expect("write config.json");

    let audit_registry = AuditRegistry::start(&workspace, pnpr_url);
    pnpm_cmd(&workspace, ["audit", "--fix", "update", "--audit-level", "critical"])
        .assert()
        .success();

    assert_eq!(read_dependencies(&workspace), dependencies);
    assert_eq!(read_lockfile(&workspace), lockfile);
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

/// A registry that reports `multi-version-a@2.0.x` as vulnerable, with the
/// project's `.npmrc` pointing the audit request at it.
struct AuditRegistry {
    mock: mockito::Mock,
    _server: mockito::ServerGuard,
}

impl AuditRegistry {
    fn start(workspace: &Path, pnpr_url: &str) -> Self {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/-/npm/v1/security/advisories/bulk")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(advisory_response(
                VULNERABLE_PKG,
                9001,
                "high",
                ">=2.0.0 <2.1.0",
                "vulnerable 2.0.x",
                "GHSA-mult-1111-2222",
            ))
            .create();
        fs::write(
            workspace.join(".npmrc"),
            format!(
                "registry={audit}\n@pnpm.e2e:registry={pnpr_url}\nstore-dir=../pacquet-store\ncache-dir=../pacquet-cache\nfetchRetries=0\n",
                audit = server.url(),
            ),
        )
        .expect("rewrite .npmrc");
        Self { mock, _server: server }
    }
}

fn fix_with_update(workspace: &Path) {
    let output =
        pnpm_cmd(workspace, ["audit", "--fix", "update"]).output().expect("run audit --fix update");
    assert!(
        output.status.success(),
        "audit --fix update should succeed; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
}

fn enable_update_changesets(workspace: &Path) {
    fs::create_dir_all(workspace.join(".changeset")).expect("create .changeset");
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let mut contents = fs::read_to_string(&workspace_yaml).unwrap_or_default();
    if !contents.is_empty() && !contents.ends_with('\n') {
        contents.push('\n');
    }
    contents.push_str("updateConfig:\n  changeset: true\n");
    fs::write(workspace_yaml, contents).expect("write pnpm-workspace.yaml");
}

/// The contents of the changesets an update generated, in file-name order.
fn generated_changesets(workspace: &Path) -> Vec<String> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(workspace.join(".changeset")).expect("read .changeset") {
        paths.push(entry.expect("read changeset entry").path());
    }
    paths.sort();
    let mut changesets = Vec::new();
    for path in paths {
        changesets.push(fs::read_to_string(path).expect("read changeset"));
    }
    changesets
}

/// Declare the vulnerable package, a safe copy of it under an alias, and an
/// unrelated package, with the given specifiers in that order.
fn write_manifest(workspace: &Path, [vulnerable, safe_copy, unrelated]: [&str; 3]) {
    let manifest = serde_json::json!({
        "name": "audit-fix-update",
        "version": "1.0.0",
        "dependencies": {
            VULNERABLE_PKG: vulnerable,
            "multi-version-a-1": format!("npm:{VULNERABLE_PKG}@{safe_copy}"),
            UNRELATED_PKG: unrelated,
        },
    });
    fs::write(workspace.join("package.json"), manifest.to_string()).expect("write package.json");
}

fn read_lockfile(workspace: &Path) -> String {
    fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile")
}

fn read_dependencies(workspace: &Path) -> serde_json::Value {
    let manifest = fs::read_to_string(workspace.join("package.json")).expect("read package.json");
    serde_json::from_str::<serde_json::Value>(&manifest).expect("parse package.json")
        ["dependencies"]
        .take()
}
