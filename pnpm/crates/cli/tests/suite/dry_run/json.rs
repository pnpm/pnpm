mod add;

use super::{
    installed_project,
    pnpm_at,
};
use crate::_utils::{
    ManifestDeps,
    WorkspaceFixture,
    append_workspace_yaml_key,
    assert_failure,
    assert_success,
    set_dependency,
    walk_files,
    write_manifest_value,
    write_project_manifest,
};
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::{
    Value,
    json,
};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::Output,
};

const PREVIEW: [&str; 3] = ["install", "--dry-run", "--json"];

fn preview(workspace: &Path, args: &[&str]) -> Output {
    run_preview(workspace, PREVIEW, args)
}

fn run_preview(workspace: &Path, command: [&str; 3], args: &[&str]) -> Output {
    let files = || {
        walk_files(workspace)
            .into_iter()
            .map(|path| {
                let bytes = fs::read(&path).expect("read fixture file");
                (path, bytes)
            })
            .collect::<BTreeMap<_, _>>()
    };
    let before = files();
    let output = pnpm_at(workspace)
        .with_args(command)
        .with_args(args)
        .output()
        .expect("run preview");
    assert_eq!(files(), before, "preview changed the workspace");
    output
}

fn document(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&output.stdout)))
}

#[test]
fn fresh_install_reports_specifiers_and_snapshots_separately() {
    let project = CommandTempCwd::init().add_mocked_registry();
    write_manifest_value(
        &project.workspace,
        &json!({
            "dependencies": { "@pnpm.e2e/foo": "1.0.0" },
            "pnpm": { "overrides": {} }
        }),
    );
    let output = preview(&project.workspace, &[]);
    assert_success(&output);
    assert_eq!(
        document(&output),
        json!({
            "schemaVersion": 1,
            "hasChanges": true,
            "lockfiles": {
                ".": {
                    "importers": { ".": {
                        "added": { "@pnpm.e2e/foo": "1.0.0" }, "removed": {}, "updated": {}
                    }},
                    "resolvedImporters": { ".": {
                        "added": { "@pnpm.e2e/foo": "1.0.0" }, "removed": {}, "updated": {}
                    }},
                    "packages": { "added": ["@pnpm.e2e/foo@1.0.0"], "removed": [], "updated": [] }
                }
            }
        }),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("pnpm.overrides"), "{stderr}");
    assert!(!project.workspace.join("node_modules").exists());
    let ndjson = preview(&project.workspace, &["--reporter=ndjson"]);
    assert_success(&ndjson);
    assert_eq!(ndjson.stdout, output.stdout);
    let events = String::from_utf8(ndjson.stderr).unwrap();
    assert!(events.contains("pnpm.overrides"), "{events}");
    assert!(
        events
            .lines()
            .map(serde_json::from_str::<Value>)
            .filter_map(Result::ok)
            .any(|event| event["name"] == "pnpm:summary"),
        "{events}",
    );
}

#[test]
fn up_to_date_then_changed_range_then_removal() {
    let project = installed_project();
    let workspace = &project.workspace;
    let output = preview(workspace, &[]);
    assert_success(&output);
    assert_eq!(
        document(&output),
        json!({
            "schemaVersion": 1, "hasChanges": false,
            "lockfiles": { ".": {
                "importers": {}, "resolvedImporters": {}, "packages": { "added": [], "removed": [], "updated": [] }
            }}
        }),
    );

    set_dependency(workspace, "dependencies", "@pnpm.e2e/foo", "^1.0.0");
    let output = preview(workspace, &[]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["hasChanges"], true);
    assert_eq!(
        report["lockfiles"]["."],
        json!({
            "importers": { ".": {
                "added": {}, "removed": {},
                "updated": { "@pnpm.e2e/foo": { "from": "1.0.0", "to": "^1.0.0" } }
            }},
            "resolvedImporters": {},
            "packages": { "added": [], "removed": [], "updated": [] }
        }),
    );

    write_manifest_value(workspace, &json!({}));
    let output = preview(workspace, &[]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["hasChanges"], true);
    assert_eq!(
        report["lockfiles"]["."],
        json!({
            "importers": { ".": {
                "added": {}, "removed": { "@pnpm.e2e/foo": "1.0.0" }, "updated": {}
            }},
            "resolvedImporters": { ".": {
                "added": {}, "removed": { "@pnpm.e2e/foo": "1.0.0" }, "updated": {}
            }},
            "packages": { "added": [], "removed": ["@pnpm.e2e/foo@1.0.0"], "updated": [] }
        }),
    );
    assert!(workspace.join("node_modules/@pnpm.e2e/foo/package.json").exists());
}

#[test]
fn filtered_workspace_uses_project_ids() {
    let fixture = WorkspaceFixture::new();
    let first = fixture.project("first", "first", ManifestDeps::default());
    let second = fixture.project("second", "second", ManifestDeps::default());
    fixture.run(["install", "--lockfile-only"]);
    set_dependency(&first, "dependencies", "@pnpm.e2e/foo", "1.0.0");
    let output = preview(&fixture.workspace, &["--filter", "first"]);
    assert_success(&output);
    assert_eq!(
        document(&output)["lockfiles"]["."]["importers"],
        json!({
            "packages/first": {
                "added": { "@pnpm.e2e/foo": "1.0.0" }, "removed": {}, "updated": {}
            }
        }),
    );
    for dir in [&first, &second, &fixture.workspace] {
        assert!(!dir.join("node_modules").exists(), "unexpected node_modules in {dir:?}");
    }
}

#[test]
fn dedicated_lockfiles_produce_one_ordered_document() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("sharedWorkspaceLockfile: false\n");
    for name in ["second", "first"] {
        fixture.project(
            name,
            name,
            ManifestDeps { prod: &[("@pnpm.e2e/foo", "1.0.0")], ..Default::default() },
        );
    }
    let output = preview(&fixture.workspace, &[]);
    assert_success(&output);
    let report = document(&output);
    let lockfiles = report["lockfiles"].as_object().unwrap();
    assert_eq!(lockfiles.len(), 2, "{report}");
    assert_eq!(lockfiles["packages/first"], lockfiles["packages/second"]);
    let repeated = preview(&fixture.workspace, &[]);
    assert_success(&repeated);
    assert_eq!(output.stdout, repeated.stdout);
}

#[test]
fn dedicated_lockfile_previews_reuse_registry_metadata_across_projects() {
    let fixture = CommandTempCwd::init().add_recording_mocked_registry();
    let workspace = &fixture.workspace;
    append_workspace_yaml_key(workspace, "packages", "['packages/*']");
    append_workspace_yaml_key(workspace, "sharedWorkspaceLockfile", false);
    append_workspace_yaml_key(workspace, "workspaceConcurrency", 1);
    for name in ["first", "second"] {
        write_project_manifest(
            &workspace.join("packages").join(name),
            name,
            ManifestDeps { prod: &[("@pnpm.e2e/foo", "1.0.0")], ..Default::default() },
        );
    }
    let output = preview(workspace, &[]);
    assert_success(&output);
    assert_eq!(
        document(&output)["lockfiles"]
            .as_object()
            .unwrap()
            .len(),
        2,
    );
    let requests = fixture.npmrc_info.mock_instance.take_requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
}

#[test]
fn failures_preserve_diagnostic_codes_without_a_preview() {
    let fixture = WorkspaceFixture::new();
    fixture.write_root_manifest(
        "root",
        ManifestDeps { prod: &[("missing-offline-fixture", "1.0.0")], ..Default::default() },
    );
    let empty = preview(&fixture.workspace, &["--filter", "absent"]);
    assert_success(&empty);
    assert_eq!(
        document(&empty),
        json!({ "schemaVersion": 1, "hasChanges": false, "lockfiles": {} }),
    );
    for (args, code) in [
        (["--offline", "--reporter=ndjson"].as_slice(), "ERR_PNPM_NO_OFFLINE_META"),
        (
            &["--pnpr-server", "http://localhost:1"],
            "ERR_PNPM_CONFIG_CONFLICT_DRY_RUN_WITH_PNPR_SERVER",
        ),
        (&["--filter", "absent", "--fail-if-no-match"], "ERR_PNPM_NO_MATCHING_PROJECTS"),
    ] {
        let output = preview(&fixture.workspace, args);
        assert_failure(&output);
        let report = document(&output);
        assert_eq!(report["error"]["code"], code, "{report}");
        assert!(report["error"]["message"].is_string(), "{report}");
        if code == "ERR_PNPM_NO_OFFLINE_META" {
            assert_eq!(report["error"]["hint"]["action"], "fetchMetadata");
            assert!(report["error"]["hint"]["message"].is_string());
        } else {
            assert!(report["error"].get("hint").is_none(), "{report}");
        }
        assert!(report.get("lockfiles").is_none(), "{report}");
        assert!(!fixture.workspace.join("node_modules").exists());
    }
}

#[test]
fn offline_hint_accounts_for_workspace_configuration() {
    let project = CommandTempCwd::init().add_recording_mocked_registry();
    let dir = &project.workspace;
    write_manifest_value(dir, &json!({"dependencies": {"@pnpm.e2e/foo": "1.0.0"}}));
    append_workspace_yaml_key(dir, "offline", true);
    let registry = &project.npmrc_info.mock_instance;
    let output = preview(dir, &[]);
    assert_failure(&output);
    let report = document(&output);
    let error = &report["error"];
    assert_eq!(error["code"], "ERR_PNPM_NO_OFFLINE_META");
    assert_eq!(error["hint"]["action"], "fetchMetadata");
    assert!(
        error["hint"]["message"]
            .as_str()
            .unwrap()
            .contains("--no-offline"),
    );
    assert!(registry.take_requests().is_empty());
    assert_success(&preview(dir, &["--no-offline"]));
    assert!(!registry.take_requests().is_empty());
}

#[test]
fn resolution_hint_stays_in_the_redirected_error_document() {
    let project = CommandTempCwd::init().add_mocked_registry();
    let dir = &project.workspace;
    write_manifest_value(
        dir,
        &json!({"dependencies": {"@pnpm.e2e/foo": "999.0.0"}, "pnpm": {"overrides": {}}}),
    );
    let path = dir.join("failure.json");
    let output = pnpm_at(dir)
        .with_args(PREVIEW)
        .with_arg("--reporter=ndjson")
        .with_stdout(fs::File::create(&path).unwrap().into())
        .output()
        .unwrap();
    assert_failure(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("pnpm.overrides"), "{stderr}");
    assert!(!stderr.contains("checkVersion"), "{stderr}");
    let expected = preview(dir, &[]);
    assert_failure(&expected);
    assert_eq!(fs::read(path).unwrap(), expected.stdout);
    let report = document(&expected);
    let error = &report["error"];
    assert_eq!(error["code"], "ERR_PNPM_NO_MATCHING_VERSION");
    assert!(error["message"].is_string());
    assert_eq!(error["hint"]["action"], "checkVersion");
    assert!(
        error["hint"]["message"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
    );
    assert!(!dir.join("pnpm-lock.yaml").exists());
    assert!(!dir.join("node_modules").exists());
}

#[test]
fn json_requires_dry_run() {
    let project = CommandTempCwd::init();
    write_manifest_value(&project.workspace, &json!({}));
    for args in [
        &["install", "--json"][..],
        &["install", "--json", "--dry-run=false"],
        &["install", "--dry-run", "--json", "--no-dry-run"],
    ] {
        let output = pnpm_at(&project.workspace)
            .with_args(args)
            .output()
            .unwrap();
        assert_failure(&output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--dry-run"), "{stderr}");
        assert!(!project.workspace.join("pnpm-lock.yaml").exists());
    }
}

#[test]
fn override_changes_snapshot_edges_without_changing_direct_dependencies() {
    let fixture = WorkspaceFixture::new();
    fixture.write_root_manifest(
        "root",
        ManifestDeps { prod: &[("@pnpm.e2e/pkg-with-1-dep", "100.0.0")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);
    fixture.append_workspace_yaml("overrides:\n  '@pnpm.e2e/dep-of-pkg-with-1-dep': 100.0.0\n");
    let output = preview(&fixture.workspace, &[]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["hasChanges"], true);
    assert_eq!(
        report["lockfiles"]["."],
        json!({
            "importers": {},
            "resolvedImporters": {},
            "packages": {
                "added": ["@pnpm.e2e/dep-of-pkg-with-1-dep@100.0.0"],
                "removed": ["@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0"],
                "updated": [{
                    "id": "@pnpm.e2e/pkg-with-1-dep@100.0.0",
                    "added": {}, "removed": {},
                    "updated": { "@pnpm.e2e/dep-of-pkg-with-1-dep": { "from": "100.1.0", "to": "100.0.0" } }
                }]
            }
        }),
    );
}

#[test]
fn preview_does_not_save_a_pin_or_create_a_workspace_manifest() {
    let project = CommandTempCwd::init();
    write_manifest_value(
        &project.workspace,
        &json!({
            "workspaces": ["packages/*"],
            "packageManager": format!("pnpm@{}", pnpm_config::PNPM_VERSION),
        }),
    );
    let lib = project.workspace.join("packages/lib");
    fs::create_dir_all(&lib).unwrap();
    write_manifest_value(&lib, &json!({ "name": "lib", "version": "1.0.0" }));
    let child = project.workspace.join("packages/child");
    fs::create_dir_all(&child).unwrap();
    write_manifest_value(
        &child,
        &json!({ "name": "child", "dependencies": { "lib": "workspace:*" } }),
    );
    let output = preview(&project.workspace, &["--offline", "--allow-build", "fixture"]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["hasChanges"], true);
    assert_eq!(
        report["lockfiles"]["."]["importers"]["packages/child"]["added"],
        json!({ "lib": "workspace:*" }),
    );
    assert!(!project.workspace.join("pnpm-workspace.yaml").exists());
    assert!(!project.workspace.join("node_modules").exists());
    assert!(!child.join("node_modules").exists());
}

#[test]
fn preview_never_bootstraps_config_dependencies() {
    let fixture = WorkspaceFixture::new();
    fixture.write_root_manifest("root", ManifestDeps::default());
    fixture.append_workspace_yaml("configDependencies:\n  '@pnpm.e2e/foo': 1.0.0\n");
    let frozen = preview(&fixture.workspace, &["--frozen-lockfile"]);
    assert_failure(&frozen);
    let report = document(&frozen);
    assert_eq!(report["error"]["code"], "ERR_PNPM_FROZEN_LOCKFILE_WITH_OUTDATED_LOCKFILE");
    assert_eq!(report["error"]["hint"]["action"], "updateLockfile");
    let output = preview(&fixture.workspace, &[]);
    assert_failure(&output);
    assert_eq!(document(&output)["error"]["code"], "ERR_PNPM_CONFIG_DEPS_NOT_INSTALLED");
    assert!(!fixture.workspace.join("node_modules").exists());
    fixture.run(["install"]);
    let output = preview(&fixture.workspace, &[]);
    assert_success(&output);
    assert_eq!(document(&output)["hasChanges"], false);

    let modules = fixture.workspace.join("node_modules");
    fs::rename(&modules, fixture.workspace.join("saved_modules")).unwrap();
    let output = preview(&fixture.workspace, &[]);
    assert_failure(&output);
    assert_eq!(document(&output)["error"]["code"], "ERR_PNPM_CONFIG_DEPS_NOT_INSTALLED");
    assert!(!modules.exists());
}

#[test]
fn removed_tarball_secrets_stay_out_of_previews_and_errors() {
    let project = CommandTempCwd::init();
    let workspace = &project.workspace;
    write_manifest_value(workspace, &json!({}));
    let url = "https://user:password@example.invalid/test.tgz?token=Bearer secret";
    let lockfile = workspace.join("pnpm-lock.yaml");
    for integrity in [
        "",
        "integrity: sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==, ",
    ] {
        let yaml = format!(
            r"lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      example:
        specifier: {url}
        version: {url}
packages:
  'example@{url}':
    resolution: {{{integrity}tarball: '{url}'}}
    version: 1.0.0
snapshots:
  'example@{url}': {{}}
",
        );
        fs::write(&lockfile, yaml).unwrap();
        let output = preview(workspace, &["--offline"]);
        let report = document(&output);
        if integrity.is_empty() {
            assert_failure(&output);
            assert_eq!(report["error"]["code"], "ERR_PNPM_MISSING_TARBALL_INTEGRITY");
        } else {
            assert_success(&output);
            let diff = &report["lockfiles"]["."];
            assert_eq!(
                diff["importers"]["."]["removed"]["example"],
                "https://example.invalid/test.tgz",
            );
            assert_eq!(diff["packages"]["removed"][0], "example@https://example.invalid/test.tgz");
        }
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(!stdout.contains("password") && !stdout.contains("secret"), "{stdout}");
    }
}

#[test]
fn catalog_change_switches_between_existing_snapshots() {
    let fixture = WorkspaceFixture::new();
    for (name, specifier) in [("app", "catalog:"), ("first", "1.0.0"), ("second", "2.0.0")] {
        fixture.project(
            name,
            name,
            ManifestDeps { prod: &[("@pnpm.e2e/foo", specifier)], ..Default::default() },
        );
    }
    fixture.append_workspace_yaml("catalog:\n  '@pnpm.e2e/foo': 1.0.0\n");
    fixture.run(["install", "--lockfile-only"]);
    let path = fixture.workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&path).unwrap();
    fs::write(&path, yaml.replace("1.0.0", "2.0.0")).unwrap();
    let output = preview(&fixture.workspace, &[]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["hasChanges"], true, "{report}");
    assert_eq!(
        report["lockfiles"]["."],
        json!({
            "importers": {},
            "resolvedImporters": { "packages/app": {
                "added": {}, "removed": {},
                "updated": { "@pnpm.e2e/foo": { "from": "1.0.0", "to": "2.0.0" } }
            }},
            "packages": { "added": [], "removed": [], "updated": [] }
        }),
    );
}
