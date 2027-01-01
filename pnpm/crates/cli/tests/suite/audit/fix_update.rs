use super::{
    advisory_response,
    pnpm_cmd,
};
use crate::git_branch_lockfile::git;
use assert_cmd::assert::OutputAssertExt;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::{
    fs,
    path::Path,
};

const VULNERABLE_PKG: &str = "@pnpm.e2e/multi-version-a";
const UNRELATED_PKG: &str = "@pnpm.e2e/multi-version-b";
const HELD_PKG: &str = "@pnpm.e2e/audit-multi-version";
/// Its 1.0.0 depends on `^1.0.0` of [`HELD_PKG`] and its 1.1.0 on `^2.0.0`.
const HOLDER_PKG: &str = "@pnpm.e2e/audit-fix-holder";
/// Depends on `^1.0.0` of [`HOLDER_PKG`].
const HOLDER_RANGE_PKG: &str = "@pnpm.e2e/audit-fix-holder-range";
/// Its 1.0.0 pins [`HOLDER_PKG`] to 1.0.0 and its 1.1.0 depends on `^1.1.0`.
const HOLDER_PIN_PKG: &str = "@pnpm.e2e/audit-fix-holder-pin";
/// Its 1.0.0 pins [`HOLDER_PKG`] to 1.0.0 and its 1.1.0 depends on `^1.0.0`.
const HOLDER_UNPINNED_PKG: &str = "@pnpm.e2e/audit-fix-holder-unpinned";
/// Its 1.0.0 depends on `^1.0.0` of [`HELD_PKG`] and its 1.1.0 on another
/// package that does.
const BRIDGED_HOLDER_PKG: &str = "@pnpm.e2e/audit-fix-bridged-holder";
/// Its 1.0.0 depends on `^1.0.0` of [`HELD_PKG`]. Its 1.1.0 depends only on an
/// optional package the registry does not have, and its 1.2.0 on an optional
/// package that requires a missing one.
const OPTIONAL_HOLDER_PKG: &str = "@pnpm.e2e/audit-fix-optional-holder";
/// Its 1.0.0 pins [`HELD_PKG`] to 1.0.0 and its 1.1.0 depends on `^1.0.0`.
const PINNED_VERSION_HOLDER_PKG: &str = "@pnpm.e2e/audit-fix-pinned-version-holder";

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
fn audit_fix_update_verifies_the_branch_lockfile_without_a_shared_one() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    enable_branch_lockfile(&workspace);
    install_with(&workspace, &serde_json::json!({ VULNERABLE_PKG: "2.0.0" }));
    install_with(&workspace, &serde_json::json!({ VULNERABLE_PKG: "^2.0.0" }));
    assert!(!workspace.join("pnpm-lock.yaml").exists());
    assert!(read_branch_lockfile(&workspace).contains("multi-version-a@2.0.0"));

    let audit_registry = AuditRegistry::start(&workspace, npmrc_info.mock_instance.url());
    fix_with_update(&workspace);

    assert!(!workspace.join("pnpm-lock.yaml").exists());
    assert_branch_lockfile_is_fixed(&workspace);
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

#[test]
fn audit_fix_update_verifies_the_branch_lockfile_next_to_a_vulnerable_shared_one() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    install_with(&workspace, &serde_json::json!({ VULNERABLE_PKG: "2.0.0" }));
    install_with(&workspace, &serde_json::json!({ VULNERABLE_PKG: "^2.0.0" }));
    let shared_lockfile = read_lockfile(&workspace);
    assert!(shared_lockfile.contains("multi-version-a@2.0.0"));
    enable_branch_lockfile(&workspace);

    let audit_registry = AuditRegistry::start(&workspace, npmrc_info.mock_instance.url());
    fix_with_update(&workspace);

    assert_eq!(read_lockfile(&workspace), shared_lockfile);
    assert_branch_lockfile_is_fixed(&workspace);
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

#[test]
fn audit_fix_update_reports_remaining_when_only_the_shared_lockfile_exists() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    install_with(&workspace, &serde_json::json!({ HELD_PKG: "1.0.0" }));
    enable_branch_lockfile(&workspace);

    let audit_registry =
        AuditRegistry::reporting(&workspace, npmrc_info.mock_instance.url(), HELD_PKG, "<99.0.0");
    let output = pnpm_cmd(&workspace, ["audit", "--fix", "update"])
        .output()
        .expect("run audit --fix update");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDOUT:\n{stdout}\nSTDERR:\n{stderr}");
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout.contains("1 vulnerability remains"));
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

/// A detached HEAD reads the lockfile of a branch containing the commit but
/// writes the shared one.
#[test]
fn audit_fix_update_verifies_the_shared_lockfile_on_a_detached_head() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    git(&workspace, &["init", "-q", "-b", "feature", "--template="]);
    append_workspace_settings(&workspace, "gitBranchLockfile: true\n");
    install_with(&workspace, &serde_json::json!({ VULNERABLE_PKG: "2.0.0" }));
    install_with(&workspace, &serde_json::json!({ VULNERABLE_PKG: "^2.0.0" }));
    git(&workspace, &["add", "package.json"]);
    git(&workspace, &["commit", "-qm", "feature"]);
    git(&workspace, &["checkout", "-q", "--detach"]);
    let branch_lockfile_path = workspace.join("pnpm-lock.feature.yaml");
    let branch_lockfile = fs::read_to_string(&branch_lockfile_path).expect("read branch lockfile");
    assert!(branch_lockfile.contains("multi-version-a@2.0.0"));
    assert!(!workspace.join("pnpm-lock.yaml").exists());

    let audit_registry = AuditRegistry::start(&workspace, npmrc_info.mock_instance.url());
    fix_with_update(&workspace);

    assert_locked(&workspace, &[(VULNERABLE_PKG, "2.1.0")]);
    assert_eq!(
        fs::read_to_string(&branch_lockfile_path).expect("read branch lockfile"),
        branch_lockfile,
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

#[test]
fn audit_fix_update_moves_a_transitive_dependent_that_holds_back_the_fix() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let dependencies = serde_json::json!({ HOLDER_RANGE_PKG: "^1.0.0", UNRELATED_PKG: "^3.0.0" });
    lock_with(
        &workspace,
        &serde_json::json!({ HOLDER_RANGE_PKG: "1.0.0", HOLDER_PKG: "1.0.0", UNRELATED_PKG: "3.0.0" }),
        &dependencies,
    );
    assert_locked(&workspace, &[(HOLDER_PKG, "1.0.0"), (HELD_PKG, "1.0.1")]);

    let audit_registry =
        AuditRegistry::reporting(&workspace, npmrc_info.mock_instance.url(), HELD_PKG, "<2.0.0");
    fix_with_update(&workspace);

    assert_locked(
        &workspace,
        &[(HOLDER_PKG, "1.1.0"), (HELD_PKG, "2.0.1"), (UNRELATED_PKG, "3.0.0")],
    );
    assert_eq!(read_dependencies(&workspace), dependencies);
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

#[test]
fn audit_fix_update_moves_every_dependent_on_the_way_to_the_fix() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    lock_with(
        &workspace,
        &serde_json::json!({ HOLDER_PIN_PKG: "1.0.0" }),
        &serde_json::json!({ HOLDER_PIN_PKG: "^1.0.0" }),
    );
    assert_locked(&workspace, &[(HOLDER_PIN_PKG, "1.0.0"), (HOLDER_PKG, "1.0.0")]);

    let audit_registry =
        AuditRegistry::reporting(&workspace, npmrc_info.mock_instance.url(), HELD_PKG, "<2.0.0");
    fix_with_update(&workspace);

    assert_locked(
        &workspace,
        &[(HOLDER_PIN_PKG, "1.1.0"), (HOLDER_PKG, "1.1.0"), (HELD_PKG, "2.0.1")],
    );
    assert_eq!(read_dependencies(&workspace), serde_json::json!({ HOLDER_PIN_PKG: "^1.1.0" }));
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

#[test]
fn audit_fix_update_moves_a_catalog_dependency_that_holds_back_the_fix() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let settings = fs::read_to_string(&workspace_yaml).unwrap_or_default();
    let write_catalog = |specifier: &str| {
        fs::write(
            &workspace_yaml,
            format!("{settings}\ncatalog:\n  '{HOLDER_PKG}': {specifier}\n"),
        )
        .expect("write pnpm-workspace.yaml");
    };
    let dependencies = serde_json::json!({ HOLDER_PKG: "catalog:" });
    write_catalog("1.0.0");
    install_with(&workspace, &dependencies);
    write_catalog("^1.0.0");
    install_with(&workspace, &dependencies);
    assert_locked(&workspace, &[(HOLDER_PKG, "1.0.0"), (HELD_PKG, "1.0.1")]);

    let audit_registry =
        AuditRegistry::reporting(&workspace, npmrc_info.mock_instance.url(), HELD_PKG, "<2.0.0");
    fix_with_update(&workspace);

    assert_locked(&workspace, &[(HOLDER_PKG, "1.1.0"), (HELD_PKG, "2.0.1")]);
    assert_eq!(read_dependencies(&workspace), dependencies);
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

#[test]
fn audit_fix_update_moves_a_dependent_that_adds_an_unavailable_optional_package() {
    assert_moves_optional_holder("~1.1.0 || 1.0.0", "1.1.0");
}

#[test]
fn audit_fix_update_moves_a_dependent_that_adds_a_broken_optional_subtree() {
    assert_moves_optional_holder("^1.0.0", "1.2.0");
}

fn assert_moves_optional_holder(declared: &str, moved_to: &str) {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    lock_with(
        &workspace,
        &serde_json::json!({ OPTIONAL_HOLDER_PKG: "1.0.0" }),
        &serde_json::json!({ OPTIONAL_HOLDER_PKG: declared }),
    );

    let audit_registry =
        AuditRegistry::reporting(&workspace, npmrc_info.mock_instance.url(), HELD_PKG, "<2.0.0");
    fix_with_update(&workspace);

    assert_locked(&workspace, &[(OPTIONAL_HOLDER_PKG, moved_to)]);
    assert!(!read_lockfile(&workspace).contains(HELD_PKG));
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

/// `updateConfig.ignoreDependencies` does not keep a vulnerable version, so it
/// does not hold back the dependent that pins one either.
#[test]
fn audit_fix_update_moves_a_dependent_that_pins_an_ignored_vulnerable_package() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    lock_with(
        &workspace,
        &serde_json::json!({ PINNED_VERSION_HOLDER_PKG: "1.0.0" }),
        &serde_json::json!({ PINNED_VERSION_HOLDER_PKG: "^1.0.0" }),
    );
    append_workspace_settings(&workspace, &ignore_setting(HELD_PKG));

    let audit_registry =
        AuditRegistry::reporting(&workspace, npmrc_info.mock_instance.url(), HELD_PKG, "<1.0.1");
    fix_with_update(&workspace);

    assert_locked(&workspace, &[(PINNED_VERSION_HOLDER_PKG, "1.1.0"), (HELD_PKG, "1.0.1")]);
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

#[test]
fn audit_fix_update_does_not_run_an_ignored_pnpmfile() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    lock_with(
        &workspace,
        &serde_json::json!({ HOLDER_PKG: "1.0.0" }),
        &serde_json::json!({ HOLDER_PKG: "^1.0.0" }),
    );
    append_workspace_settings(&workspace, "ignorePnpmfile: true\n");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        "require('fs').writeFileSync(__dirname + '/pnpmfile-ran', '')\nmodule.exports = {}\n",
    )
    .expect("write pnpmfile");

    let audit_registry =
        AuditRegistry::reporting(&workspace, npmrc_info.mock_instance.url(), HELD_PKG, "<2.0.0");
    fix_with_update(&workspace);

    assert_locked(&workspace, &[(HOLDER_PKG, "1.1.0"), (HELD_PKG, "2.0.1")]);
    assert!(!workspace.join("pnpmfile-ran").exists(), "the pnpmfile must not run");
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

/// Every version of the vulnerable package is vulnerable, so moving its
/// dependents to their newer versions would fix nothing.
#[test]
fn audit_fix_update_leaves_dependents_alone_when_moving_them_fixes_nothing() {
    assert_fix_changes_nothing(
        &serde_json::json!({ HOLDER_RANGE_PKG: "1.0.0", HOLDER_PKG: "1.0.0" }),
        &serde_json::json!({ HOLDER_RANGE_PKG: "1.0.0" }),
        "<3.0.0",
        "",
    );
}

#[test]
fn audit_fix_update_leaves_a_dependent_its_own_dependent_pins() {
    let dependencies = serde_json::json!({ HOLDER_PIN_PKG: "1.0.0" });
    assert_fix_changes_nothing(&dependencies, &dependencies, "<2.0.0", "");
}

#[test]
fn audit_fix_update_leaves_a_dependent_that_reaches_the_vulnerable_version_through_a_new_package() {
    assert_fix_changes_nothing(
        &serde_json::json!({ BRIDGED_HOLDER_PKG: "1.0.0" }),
        &serde_json::json!({ BRIDGED_HOLDER_PKG: "^1.0.0" }),
        "<2.0.0",
        "",
    );
}

#[test]
fn audit_fix_update_does_not_move_an_ignored_dependent() {
    assert_fix_changes_nothing(
        &serde_json::json!({ HOLDER_RANGE_PKG: "1.0.0", HOLDER_PKG: "1.0.0" }),
        &serde_json::json!({ HOLDER_RANGE_PKG: "1.0.0" }),
        "<2.0.0",
        &ignore_setting(HOLDER_PKG),
    );
}

#[test]
fn audit_fix_update_does_not_move_a_dependent_ignored_by_its_alias() {
    assert_fix_changes_nothing(
        &serde_json::json!({ "holder-alias": format!("npm:{HOLDER_PKG}@1.0.0") }),
        &serde_json::json!({ "holder-alias": format!("npm:{HOLDER_PKG}@^1.0.0") }),
        "<2.0.0",
        &ignore_setting("holder-alias"),
    );
}

/// `audit-fix-holder-unpinned@1.1.0` still admits the ignored holder at its
/// locked version, so moving to it would fix nothing.
#[test]
fn audit_fix_update_leaves_a_dependent_that_would_keep_an_ignored_one() {
    assert_fix_changes_nothing(
        &serde_json::json!({ HOLDER_UNPINNED_PKG: "1.0.0" }),
        &serde_json::json!({ HOLDER_UNPINNED_PKG: "^1.0.0" }),
        "<2.0.0",
        &ignore_setting(HOLDER_PKG),
    );
}

#[test]
fn audit_fix_update_reads_dependents_through_the_pnpmfile() {
    let pnpmfile = format!(
        "module.exports = {{ hooks: {{ readPackage (pkg) {{\n  if (pkg.name === '{HOLDER_PKG}') pkg.dependencies['{HELD_PKG}'] = '^1.0.0'\n  return pkg\n}} }} }}\n",
    );
    assert_fix_changes_nothing_with(
        |workspace| fs::write(workspace.join(".pnpmfile.cjs"), pnpmfile).expect("write pnpmfile"),
        &serde_json::json!({ HOLDER_PKG: "1.0.0" }),
        &serde_json::json!({ HOLDER_PKG: "^1.0.0" }),
        "<2.0.0",
        "",
    );
}

fn ignore_setting(pattern: &str) -> String {
    format!("updateConfig:\n  ignoreDependencies:\n    - '{pattern}'\n")
}

fn assert_fix_changes_nothing(
    pinned: &serde_json::Value,
    declared: &serde_json::Value,
    vulnerable_versions: &str,
    settings: &str,
) {
    assert_fix_changes_nothing_with(|_| {}, pinned, declared, vulnerable_versions, settings);
}

/// Lock `pinned` and then `declared` in a workspace `prepare` set up, and
/// assert that a fix for `vulnerable_versions` of [`HELD_PKG`] reports the
/// vulnerability as remaining and leaves the lockfile as it was.
fn assert_fix_changes_nothing_with(
    prepare: impl FnOnce(&Path),
    pinned: &serde_json::Value,
    declared: &serde_json::Value,
    vulnerable_versions: &str,
    settings: &str,
) {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    prepare(&workspace);
    lock_with(&workspace, pinned, declared);
    append_workspace_settings(&workspace, settings);
    let lockfile = read_lockfile(&workspace);
    assert_locked(&workspace, &[(HELD_PKG, "1.0.1")]);

    let audit_registry = AuditRegistry::reporting(
        &workspace,
        npmrc_info.mock_instance.url(),
        HELD_PKG,
        vulnerable_versions,
    );
    let output = pnpm_cmd(&workspace, ["audit", "--fix", "update"])
        .output()
        .expect("run audit --fix update");

    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("STDOUT:\n{stdout}\nSTDERR:\n{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout.contains("1 vulnerability remains"));
    assert_eq!(read_lockfile(&workspace), lockfile);
    audit_registry.mock.assert();
    drop((root, npmrc_info));
}

/// Install `pinned` and then `declared`, which keeps the pinned versions
/// locked where its ranges admit them.
fn lock_with(workspace: &Path, pinned: &serde_json::Value, declared: &serde_json::Value) {
    install_with(workspace, pinned);
    install_with(workspace, declared);
}

fn install_with(workspace: &Path, dependencies: &serde_json::Value) {
    let manifest = serde_json::json!({
        "name": "audit-fix-update",
        "version": "1.0.0",
        "dependencies": dependencies,
    });
    fs::write(workspace.join("package.json"), manifest.to_string()).expect("write package.json");
    pnpm_cmd(workspace, ["install"]).assert().success();
}

/// Assert the lockfile holds each package at the given version alone.
fn assert_locked(workspace: &Path, expected: &[(&str, &str)]) {
    let lockfile = read_lockfile(workspace);
    eprintln!("LOCKFILE:\n{lockfile}");
    for (name, version) in expected {
        let marker = format!("  '{name}@");
        let versions: std::collections::BTreeSet<&str> = lockfile
            .lines()
            .filter_map(|line| {
                line.strip_prefix(&marker)?
                    .split('\'')
                    .next()
            })
            .collect();
        assert_eq!(versions, [*version].into(), "{name}");
    }
}

/// A registry that reports a package as vulnerable, with the project's
/// `.npmrc` pointing the audit request at it.
struct AuditRegistry {
    mock: mockito::Mock,
    _server: mockito::ServerGuard,
}

impl AuditRegistry {
    fn start(workspace: &Path, pnpr_url: &str) -> Self {
        Self::reporting(workspace, pnpr_url, VULNERABLE_PKG, ">=2.0.0 <2.1.0")
    }

    fn reporting(
        workspace: &Path,
        pnpr_url: &str,
        package: &str,
        vulnerable_versions: &str,
    ) -> Self {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/-/npm/v1/security/advisories/bulk")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(advisory_response(
                package,
                9001,
                "high",
                vulnerable_versions,
                "vulnerable versions",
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

/// Put the workspace on the `feat/login` branch with `gitBranchLockfile` on.
fn enable_branch_lockfile(workspace: &Path) {
    let git_dir = workspace.join(".git");
    fs::create_dir_all(&git_dir).expect("create .git");
    fs::write(git_dir.join("HEAD"), "ref: refs/heads/feat/login\n").expect("write .git/HEAD");
    append_workspace_settings(workspace, "gitBranchLockfile: true\n");
}

fn read_branch_lockfile(workspace: &Path) -> String {
    fs::read_to_string(workspace.join("pnpm-lock.feat!login.yaml")).expect("read branch lockfile")
}

fn assert_branch_lockfile_is_fixed(workspace: &Path) {
    let lockfile = read_branch_lockfile(workspace);
    eprintln!("BRANCH LOCKFILE:\n{lockfile}");
    assert!(lockfile.contains("multi-version-a@2.1.0"));
    assert!(!lockfile.contains("multi-version-a@2.0.0"));
}

fn enable_update_changesets(workspace: &Path) {
    fs::create_dir_all(workspace.join(".changeset")).expect("create .changeset");
    append_workspace_settings(workspace, "updateConfig:\n  changeset: true\n");
}

fn append_workspace_settings(workspace: &Path, settings: &str) {
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let mut contents = fs::read_to_string(&workspace_yaml).unwrap_or_default();
    if !contents.is_empty() && !contents.ends_with('\n') {
        contents.push('\n');
    }
    contents.push_str(settings);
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
