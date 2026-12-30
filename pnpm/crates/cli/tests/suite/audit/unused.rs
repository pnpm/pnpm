use super::{
    advisory_response,
    assert_success,
    audit_mock,
    pnpm_cmd,
    stderr,
    stdout,
    write_audit_workspace,
    write_two_project_audit_workspace,
};
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::fs;

#[test]
fn audit_unused_warn_reports_only_stale_ids_without_editing_the_list() {
    let CommandTempCwd { workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &advisory_response("vulnerable", 123, "high", "<2.0.0", "test", "GHSA-test-1111-2222"),
    )
    .expect(2)
    .create();
    let yaml = r#"audit:
  unused: warn
  ignorePrune: true
  ignore:
    - ghsa-TEST-1111-2222 # still applies
    - "GHSA-test-9999-9999\e[31m"
"#;
    write_audit_workspace(&workspace, &registry.url(), yaml);

    for flag in ["--json", "--fix"] {
        let output = pnpm_cmd(&workspace, ["audit", flag]).output().unwrap();
        assert_success(&output);
        let warnings = stderr(&output);
        assert!(
            warnings.contains("Unused entries in audit.ignore: GHSA-test-9999-9999[31m"),
            "{warnings}",
        );
        assert!(!warnings.contains('\u{1b}'));
        assert!(!warnings.contains("1111-2222"));
        if flag == "--json" {
            serde_json::from_slice::<serde_json::Value>(&output.stdout).expect("valid JSON");
        }
        let manifest = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
        assert_eq!(manifest, format!("fetchRetries: 0\n{yaml}"));
    }
    mock.assert();
}

#[test]
fn audit_unused_prune_only_edits_the_list_with_fix() {
    let CommandTempCwd { workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &advisory_response("vulnerable", 123, "high", "<2.0.0", "test", "GHSA-test-1111-2222"),
    )
    .expect(2)
    .create();
    let retained = "audit:\n  unused: prune\n  ignorePrune: false\n  ignore:\n    - GHSA-test-1111-2222 # still applies\n";
    let yaml = format!("{retained}    # stale\n    - GHSA-test-9999-9999\n");
    write_audit_workspace(&workspace, &registry.url(), &yaml);
    let path = workspace.join("pnpm-workspace.yaml");

    assert_success(&pnpm_cmd(&workspace, ["audit"]).output().unwrap());
    assert_eq!(fs::read_to_string(&path).unwrap(), format!("fetchRetries: 0\n{yaml}"));

    let output = pnpm_cmd(&workspace, ["audit", "--fix"]).output().unwrap();
    assert_success(&output);
    assert!(stdout(&output).contains("Removed 1 unused ignored GHSA: GHSA-test-9999-9999"));
    assert_eq!(fs::read_to_string(&path).unwrap(), format!("fetchRetries: 0\n{retained}"));
    mock.assert();
}

#[test]
fn config_set_validates_audit_unused_before_writing() {
    let CommandTempCwd { workspace, root: _root, .. } = CommandTempCwd::init();
    let path = workspace.join("pnpm-workspace.yaml");
    fs::write(&path, "audit:\n  ignorePrune: true\n").unwrap();
    let set = |mode: &str| {
        pnpm_cmd(&workspace, ["config", "set", "--location=project", "audit.unused", mode])
            .output()
            .unwrap()
    };
    assert_success(&set("ignore"));
    let get = pnpm_cmd(&workspace, ["config", "get", "audit.unused"]).output().unwrap();
    assert_success(&get);
    assert_eq!(stdout(&get).trim(), "ignore");

    let before = fs::read_to_string(&path).unwrap();
    let invalid = set("remove");
    assert!(!invalid.status.success());
    assert!(stderr(&invalid).contains("unknown variant `remove`"));
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
}

#[test]
fn audit_unused_skips_dependency_and_project_filters() {
    let mut registry = mockito::Server::new();
    let mock = audit_mock(&mut registry, "{}").expect(4).create();
    for mode in ["warn", "prune"] {
        let CommandTempCwd { workspace, root: _root, .. } = CommandTempCwd::init();
        let path = workspace.join("pnpm-workspace.yaml");
        let policy = format!("audit:\n  unused: {mode}\n  ignore: [GHSA-devv-1111-2222]\n");
        let check = |filters: &[&str]| {
            let before = fs::read_to_string(&path).unwrap();
            let output = pnpm_cmd(&workspace, ["audit", "--fix"])
                .with_args(filters)
                .output()
                .unwrap();
            assert_success(&output);
            assert!(!stderr(&output).contains("GHSA-devv-1111-2222"));
            assert_eq!(fs::read_to_string(&path).unwrap(), before);
        };

        write_audit_workspace(&workspace, &registry.url(), &policy);
        check(&["--prod"]);
        write_two_project_audit_workspace(&workspace, &registry.url());
        let workspace_yaml = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{workspace_yaml}{policy}")).unwrap();
        check(&["--filter", "project-b"]);
    }
    mock.assert();
}
