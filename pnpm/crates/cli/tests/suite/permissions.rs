use crate::_utils::{
    WorkspaceFixture,
    assert_failure,
    assert_success,
    pnpm_in,
    write_manifest_value,
};
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
};

fn list(dir: &Path, args: &[&str]) -> Value {
    let output = pnpm_in(dir)
        .with_args(["permissions", "list", "--json"])
        .with_args(args)
        .with_env("CI", "true")
        .output()
        .unwrap();
    assert_success(&output);
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn separates_decisions_from_pending_capabilities_without_approving_them() {
    let project = CommandTempCwd::init();
    let dir = &project.workspace;
    write_manifest_value(
        dir,
        &json!({"packageManager": format!("pnpm@{}", pnpm_config::PNPM_VERSION)}),
    );
    let policy = "permissions:\n  decided:\n    build: true\n    skills: [guide, hints]\n  denied:\n    build: false\n    skills: false\n";
    fs::write(dir.join("pnpm-workspace.yaml"), policy).unwrap();
    fs::create_dir(dir.join("node_modules")).unwrap();
    let modules = json!({
        "layoutVersion": 5, "packageManager": "pnpm@test", "storeDir": "/store", "virtualStoreDir": ".pnpm",
        "ignoredBuilds": ["waiting@1.0.0", "decided@1.0.0", "denied@1.0.0", "waiting@2.0.0"],
        "pendingBuilds": ["deferred@1.0.0"],
        "pendingSkills": ["waiting@1.0.0", "decided@1.0.0", "denied@1.0.0"],
    }).to_string();
    let path = dir.join("node_modules/.modules.yaml");
    fs::write(&path, &modules).unwrap();
    assert_eq!(
        list(dir, &[]),
        json!({
            "schemaVersion": 1,
            "granted": [
                {"selector":"decided","capability":"build"},
                {"selector":"decided","capability":"skills","skills":["guide","hints"]}
            ],
            "denied": [
                {"selector":"denied","capability":"build"},
                {"selector":"denied","capability":"skills"}
            ],
            "pending": [
                {"selector":"deferred","capability":"build"},
                {"selector":"waiting","capability":"build"},
                {"selector":"waiting","capability":"skills"}
            ]
        }),
    );
    assert_eq!(
        list(dir, &["--status=pending,denied", "--capability=skills"]),
        json!({
            "schemaVersion":1, "granted":[],
            "denied":[{"selector":"denied","capability":"skills"}],
            "pending":[{"selector":"waiting","capability":"skills"}]
        }),
    );
    assert_eq!(fs::read_to_string(path).unwrap(), modules);
    assert_eq!(fs::read_to_string(dir.join("pnpm-workspace.yaml")).unwrap(), policy);
    assert!(!dir.join("pnpm-lock.yaml").exists());
}

#[test]
fn redirected_alias_keeps_warnings_and_trace_output_on_stderr() {
    let project = CommandTempCwd::init();
    let dir = &project.workspace;
    fs::write(dir.join("pnpm-workspace.yaml"), "unrecognizedExampleSetting: true\n").unwrap();
    let path = dir.join("list.json");
    let output = pnpm_in(dir)
        .with_args(["permissions", "ls", "--json", "--reporter=ndjson"])
        .with_env("TRACE", "pnpm_diagnostics=trace")
        .with_stdout(fs::File::create(&path).unwrap().into())
        .output()
        .unwrap();
    assert_success(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unrecognizedExampleSetting"), "{stderr}");
    assert!(stderr.contains("enable_tracing_by_env"), "{stderr}");
    let bytes = fs::read(path).unwrap();
    let report: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report, json!({"schemaVersion":1, "granted":[], "denied":[], "pending":[]}));
    let repeated = pnpm_in(dir)
        .with_args(["permissions", "list", "--json"])
        .output()
        .unwrap();
    assert_success(&repeated);
    assert_eq!(bytes, repeated.stdout);
    assert!(!dir.join("node_modules").exists());
}

#[test]
fn reports_missing_config_dependencies_without_installing_them() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("configDependencies:\n  '@pnpm.e2e/foo': 1.0.0\n");
    let output = fixture.command_at(&fixture.workspace, ["permissions", "list", "--json"]);
    assert_failure(&output);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["error"]["code"], "ERR_PNPM_CONFIG_DEPS_NOT_INSTALLED", "{report}");
    assert!(report["error"]["message"].is_string(), "{report}");
    assert!(!fixture.workspace.join("node_modules").exists());
    assert!(!fixture.workspace.join("pnpm-lock.yaml").exists());
}

#[test]
fn redacts_sensitive_selectors_without_merging_distinct_rules() {
    let project = CommandTempCwd::init();
    let dir = &project.workspace;
    fs::write(
        dir.join("pnpm-workspace.yaml"),
        r"permissions:
  'sample@https://user:secret@example.invalid/example.tgz':
    build: true
  'sample@https://example.invalid/example.tgz?token=secret':
    build: true
  'sample@file:../sample':
    skills: false
",
    )
    .unwrap();
    assert_eq!(
        list(dir, &[]),
        json!({
            "schemaVersion":1,
            "granted":[{"selector":null,"capability":"build"},{"selector":null,"capability":"build"}],
            "denied":[{"selector":"sample@file:../sample","capability":"skills"}],
            "pending":[]
        }),
    );
}

#[test]
fn listing_errors_keep_their_diagnostic_codes_and_only_read_required_files() {
    let project = CommandTempCwd::init();
    let dir = &project.workspace;
    let policy = dir.join("pnpm-workspace.yaml");
    fs::write(&policy, "permissions:\n  'sample@^1.0.0':\n    build: true\n").unwrap();
    let failure = || {
        let output = pnpm_in(dir)
            .with_args(["permissions", "list", "--json", "--reporter=ndjson"])
            .output()
            .unwrap();
        assert_failure(&output);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        report["error"].clone()
    };
    assert_eq!(failure()["code"], "ERR_PNPM_INVALID_VERSION_UNION");
    fs::write(policy, "permissions:\n  sample:\n    build: true\n").unwrap();
    let modules = dir.join("node_modules");
    fs::create_dir_all(modules.join(".pnpm")).unwrap();
    fs::write(modules.join(".modules.yaml"), "invalid: [").unwrap();
    assert_eq!(failure()["code"], "ERR_PNPM_MODULES_YAML_PARSE_YAML");
    assert_eq!(
        list(dir, &["--status=granted"])["granted"],
        json!([{"selector":"sample","capability":"build"}]),
    );
    fs::write(
        modules.join(".modules.yaml"),
        "layoutVersion: 5\npackageManager: pnpm@test\nstoreDir: /store\nvirtualStoreDir: .pnpm\n",
    )
    .unwrap();
    fs::write(modules.join(".pnpm/lock.yaml"), "invalid: [").unwrap();
    assert_eq!(failure()["code"], "ERR_PNPM_BROKEN_LOCKFILE");
    assert_eq!(list(dir, &["--capability=build"])["pending"], json!([]));
}
