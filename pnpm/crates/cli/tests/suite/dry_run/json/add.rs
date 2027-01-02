use super::{
    super::{
        installed_project,
        pnpm_at,
    },
    document,
    run_preview,
};
use crate::_utils::{
    ManifestDeps,
    WorkspaceFixture,
    assert_failure,
    assert_success,
    write_manifest_value,
};
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::json;
use std::{
    path::Path,
    process::Output,
};

const FOO: &str = "@pnpm.e2e/foo@1.0.0";

fn preview(workspace: &Path, args: &[&str]) -> Output {
    run_preview(workspace, ["add", "--dry-run", "--json"], args)
}

#[test]
fn fresh_add_proposes_manifest_and_install_without_scaffolding() {
    let project = CommandTempCwd::init().add_mocked_registry();
    let dir = &project.workspace;
    let output = preview(dir, &[FOO, "-DE"]);
    assert_success(&output);
    assert_eq!(
        document(&output),
        json!({
            "schemaVersion": 1, "hasChanges": true,
            "manifests": { "package.json": [
                {"path":["devDependencies","@pnpm.e2e/foo"],"from":null,"to":"1.0.0"}
            ] },
            "catalogs": {},
            "lockfiles": { ".": {
                "importers": { ".": {"added":{"@pnpm.e2e/foo":"1.0.0"},"removed":{},"updated":{}} },
                "resolvedImporters": { ".": {"added":{"@pnpm.e2e/foo":"1.0.0"},"removed":{},"updated":{}} },
                "packages":{"added":["@pnpm.e2e/foo@1.0.0"],"removed":[],"updated":[]}
            }}
        }),
    );
    assert!(!dir.join("package.json").exists());
    assert!(!dir.join("node_modules").exists());
    let repeated = preview(dir, &[FOO, "-DE", "--reporter=ndjson", "--allow-build=example"]);
    assert_success(&repeated);
    assert_eq!(output.stdout, repeated.stdout);
    assert!(String::from_utf8_lossy(&repeated.stderr).contains("pnpm:summary"));
}

#[test]
fn group_change_is_visible_even_with_unchanged_specifier_and_resolution() {
    let project = installed_project();
    let dir = &project.workspace;
    let unchanged = preview(dir, &[FOO, "-E"]);
    assert_success(&unchanged);
    let report = document(&unchanged);
    assert_eq!(report["hasChanges"], false);
    assert_eq!(report["manifests"], json!({}));
    let moved = preview(dir, &[FOO, "-DE"]);
    assert_success(&moved);
    let report = document(&moved);
    assert_eq!(report["hasChanges"], true);
    assert_eq!(
        report["manifests"]["package.json"],
        json!([
            {"path":["dependencies","@pnpm.e2e/foo"],"from":"1.0.0","to":null},
            {"path":["devDependencies","@pnpm.e2e/foo"],"from":null,"to":"1.0.0"}
        ]),
    );
    write_manifest_value(dir, &json!({"devDependencies":{"@pnpm.e2e/foo":"1.0.0"}}));
    let install = super::preview(dir, &[]);
    assert_success(&install);
    assert_eq!(report["lockfiles"], document(&install)["lockfiles"]);
}

#[test]
fn filtered_add_proposes_only_selected_manifests_and_catalog_entries() {
    let fixture = WorkspaceFixture::new();
    fixture.project("first", "first", ManifestDeps::default());
    fixture.project("second", "second", ManifestDeps::default());
    fixture.run(["install", "--lockfile-only"]);
    let output = preview(&fixture.workspace, &["--filter", "first", FOO, "-E", "--save-catalog"]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(
        report["manifests"],
        json!({
            "packages/first/package.json":[{"path":["dependencies","@pnpm.e2e/foo"],"from":null,"to":"catalog:"}]
        }),
    );
    assert_eq!(report["catalogs"], json!({"default":{"@pnpm.e2e/foo":"1.0.0"}}));
    assert_eq!(
        report["lockfiles"]["."]["resolvedImporters"]["packages/first"]["added"],
        json!({"@pnpm.e2e/foo":"1.0.0"}),
    );
}

#[test]
fn recursive_add_with_dedicated_lockfiles_orders_results_by_path() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("sharedWorkspaceLockfile: false\n");
    for name in ["second", "first"] {
        fixture.project(name, name, ManifestDeps::default());
    }
    let output = preview(&fixture.workspace, &["-r", FOO, "-E"]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(
        report["manifests"]
            .as_object()
            .unwrap()
            .len(),
        2,
    );
    for name in ["first", "second"] {
        let path = format!("packages/{name}");
        assert_eq!(report["manifests"][format!("{path}/package.json")][0]["to"], "1.0.0");
        assert_eq!(report["lockfiles"][path]["packages"]["added"], json!(["@pnpm.e2e/foo@1.0.0"]));
    }
    assert_eq!(output.stdout, preview(&fixture.workspace, &["-r", FOO, "-E"]).stdout);
}

#[test]
fn failure_leaves_the_project_untouched_and_reports_the_resolution_error() {
    let project = CommandTempCwd::init().add_mocked_registry();
    write_manifest_value(
        &project.workspace,
        &json!({"dependencies":{"missing-offline-fixture":"1.0.0"}}),
    );
    let output = preview(
        &project.workspace,
        &["example@link:./example", "--offline", "--reporter=ndjson", "--allow-build=example"],
    );
    assert_failure(&output);
    let report = document(&output);
    assert_eq!(report["error"]["code"], "ERR_PNPM_NO_OFFLINE_META");
    assert_eq!(report["error"]["hint"]["action"], "fetchMetadata");
    assert!(!project.workspace.join("node_modules").exists());
}

#[test]
fn an_incomplete_preview_request_cannot_write() {
    let project = CommandTempCwd::init().add_mocked_registry();
    for flags in [
        &["--json"][..],
        &["--dry-run"],
        &["--json", "--no-dry-run"],
        &["--dry-run", "--json=false"],
        &["--dry-run", "--json", "--config"],
        &["--dry-run", "--json", "-g"],
    ] {
        let output = pnpm_at(&project.workspace)
            .with_args(["add", FOO])
            .with_args(flags)
            .output()
            .unwrap();
        assert_failure(&output);
        assert!(String::from_utf8_lossy(&output.stderr).contains("--dry-run"), "{output:?}");
        assert!(!project.workspace.join("package.json").exists());
    }
}

#[test]
fn redirected_stdout_contains_only_the_preview_even_with_warnings_and_tracing() {
    let project = CommandTempCwd::init().add_mocked_registry();
    let dir = &project.workspace;
    write_manifest_value(
        dir,
        &json!({"pnpm": {"overrides":{}}, "scripts":{"preinstall":"exit 1"}}),
    );
    let path = dir.join("preview.json");
    let output = pnpm_at(dir)
        .with_args(["add", FOO, "-E", "--dry-run", "--json", "--reporter=ndjson"])
        .with_env("TRACE", "pnpm_diagnostics=trace")
        .with_stdout(std::fs::File::create(&path).unwrap().into())
        .output()
        .unwrap();
    assert_success(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("pnpm.overrides"), "{stderr}");
    assert!(stderr.contains("enable_tracing_by_env"), "{stderr}");
    let expected = preview(dir, &[FOO, "-E"]);
    assert_success(&expected);
    assert_eq!(std::fs::read(path).unwrap(), expected.stdout);
}

#[test]
fn an_empty_selection_reports_no_changes_or_the_requested_error() {
    let fixture = WorkspaceFixture::new();
    fixture.project("first", "first", ManifestDeps::default());
    let empty = preview(&fixture.workspace, &[FOO, "--filter", "absent"]);
    assert_success(&empty);
    assert_eq!(
        document(&empty),
        json!({"schemaVersion":1,"hasChanges":false,"manifests":{},"catalogs":{},"lockfiles":{}}),
    );
    let failed = preview(&fixture.workspace, &[FOO, "--filter", "absent", "--fail-if-no-match"]);
    assert_failure(&failed);
    assert_eq!(document(&failed)["error"]["code"], "ERR_PNPM_NO_MATCHING_PROJECTS");
}

#[test]
fn changing_an_existing_specifier_redacts_the_old_url() {
    let project = CommandTempCwd::init().add_mocked_registry();
    let dir = &project.workspace;
    for old in [
        "https://user:secret@example.invalid/lib.tgz?secret#secret",
        "git+https://example.invalid/lib.tgz?token=secret#secret",
        "git+https://[::1]/lib.tgz?token=secret",
        "git+https://example.invalid/dir)/lib.tgz?token=secret",
        "file:./éhttps://example.invalid/lib.tgz",
    ] {
        write_manifest_value(dir, &json!({"dependencies":{"example":old}}));
        let output = preview(dir, &["example@link:./fixture", "--reporter=ndjson"]);
        assert_success(&output);
        assert!(!String::from_utf8_lossy(&output.stdout).contains("secret"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("secret"));
        let changes = &document(&output)["manifests"]["package.json"][0];
        assert_eq!(changes["path"], json!(["dependencies", "example"]));
        assert_eq!(changes["to"], "link:./fixture");
        assert!(
            changes["from"]
                .as_str()
                .unwrap()
                .ends_with("/lib.tgz"),
        );
    }
}

#[test]
fn preview_resolves_a_package_manager_range_without_caching_its_metadata() {
    let project = CommandTempCwd::init().add_mocked_registry();
    let dir = &project.workspace;
    write_manifest_value(dir, &json!({}));
    let output = pnpm_at(dir)
        .with_env("PNPM_CONFIG_REGISTRY", project.npmrc_info.mock_instance.url())
        .with_args(["add", "yarn@1", "--dry-run", "--json", "--cache-dir=./cache"])
        .output()
        .unwrap();
    assert_success(&output);
    assert!(
        document(&output)["manifests"]["package.json"][0]["to"]
            .as_str()
            .unwrap()
            .starts_with("yarn@1."),
    );
    assert!(!dir.join("cache").exists());
    assert_eq!(std::fs::read_to_string(dir.join("package.json")).unwrap().trim(), "{}");
}

#[test]
fn pin_only_and_mixed_adds_keep_package_manager_edits_in_memory() {
    let project = CommandTempCwd::init();
    let dir = &project.workspace;
    let pin = preview(dir, &["npm@11.0.0"]);
    assert_success(&pin);
    let pin = document(&pin);
    assert_eq!(pin["hasChanges"], true);
    assert_eq!(pin["lockfiles"], json!({}));
    let edits = |report: &serde_json::Value| {
        report["manifests"]["package.json"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|edit| edit["path"][0] == "devEngines")
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(pin["manifests"]["package.json"][0]["path"], json!(["author"]));
    assert_eq!(
        json!(edits(&pin)),
        json!([
            {"path":["devEngines","packageManager","name"],"from":null,"to":"npm"},
            {"path":["devEngines","packageManager","version"],"from":null,"to":"11.0.0"}
        ]),
    );
    let mixed = preview(dir, &["npm@11.0.0", "example@link:./fixture", "--offline"]);
    assert_success(&mixed);
    let mixed = document(&mixed);
    assert!(
        mixed["manifests"]["package.json"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edit| edit["to"] == "link:./fixture"),
    );
    assert_eq!(edits(&mixed), edits(&pin));
    assert!(!dir.join("package.json").exists());
    assert!(!dir.join("node_modules").exists());
}

#[test]
fn a_single_add_resolves_a_new_catalog_without_creating_workspace_files() {
    let project = CommandTempCwd::init().add_mocked_registry();
    let dir = &project.workspace;
    std::fs::remove_file(dir.join("pnpm-workspace.yaml")).unwrap();
    let output = preview(dir, &[FOO, "--save-catalog-name=testing", "-E"]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["catalogs"], json!({"testing":{"@pnpm.e2e/foo":"1.0.0"}}));
    assert!(
        report["manifests"]["package.json"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edit| edit["to"] == "catalog:testing"),
    );
    assert_eq!(report["lockfiles"]["."]["packages"]["added"], json!(["@pnpm.e2e/foo@1.0.0"]));
    assert!(!dir.join("pnpm-workspace.yaml").exists());
    assert!(!dir.join("node_modules").exists());
}

#[test]
fn preview_refuses_to_install_configuration_dependencies_or_use_a_server() {
    let fixture = WorkspaceFixture::new();
    fixture.project("first", "first", ManifestDeps::default());
    fixture.append_workspace_yaml("pnprServer: http://localhost:1\n");
    let server = preview(&fixture.workspace, &[FOO, "--filter", "first"]);
    assert_failure(&server);
    assert_eq!(
        document(&server)["error"]["code"],
        "ERR_PNPM_CONFIG_CONFLICT_DRY_RUN_WITH_PNPR_SERVER",
    );

    let fixture = WorkspaceFixture::new();
    fixture.project("first", "first", ManifestDeps::default());
    fixture.append_workspace_yaml("configDependencies:\n  '@pnpm.e2e/foo': 1.0.0\n");
    let config = preview(&fixture.workspace, &[FOO, "--filter", "first"]);
    assert_failure(&config);
    assert_eq!(document(&config)["error"]["code"], "ERR_PNPM_CONFIG_DEPS_NOT_INSTALLED");
    assert!(!fixture.workspace.join("node_modules").exists());
}

#[test]
fn converted_workspace_keeps_the_add_target_and_can_resolve_members() {
    let project = CommandTempCwd::init();
    let dir = &project.workspace;
    write_manifest_value(dir, &json!({"workspaces":["packages/*"]}));
    let member = dir.join("packages/member");
    std::fs::create_dir_all(&member).unwrap();
    write_manifest_value(&member, &json!({"name":"member","version":"1.0.0"}));
    let output = preview(dir, &["member@workspace:*", "--offline"]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(
        report["manifests"],
        json!({"package.json":[{"path":["dependencies","member"],"from":null,"to":"workspace:*"}]}),
    );
    assert_eq!(
        report["lockfiles"]["."]["resolvedImporters"]["."]["added"]["member"],
        "link:packages/member",
    );
    assert!(!dir.join("pnpm-workspace.yaml").exists());
    let recursive = preview(dir, &["-r", "example@link:./fixture", "--offline"]);
    assert_success(&recursive);
    assert_eq!(
        document(&recursive)["manifests"],
        json!({"packages/member/package.json":[{"path":["dependencies","example"],"from":null,"to":"link:./fixture"}]}),
    );
}

#[test]
fn removing_empty_dependency_metadata_is_a_manifest_change() {
    let project = installed_project();
    let dir = &project.workspace;
    write_manifest_value(
        dir,
        &json!({
            "dependencies":{"@pnpm.e2e/foo":"1.0.0"},
            "dependenciesMeta":{"@pnpm.e2e/foo":{}}
        }),
    );
    let output = preview(dir, &[FOO, "-E"]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["hasChanges"], true);
    assert_eq!(
        report["manifests"]["package.json"],
        json!([{"path":["dependenciesMeta","@pnpm.e2e/foo"],"from":{},"to":null}]),
    );
}

#[test]
fn pin_changes_redact_removed_field_names() {
    let project = CommandTempCwd::init();
    let dir = &project.workspace;
    write_manifest_value(
        dir,
        &json!({
            "devEngines":{"packageManager":{"name":"npm","version":"10.0.0","https://user:secret@example.invalid/id":"test"}}
        }),
    );
    let output = preview(dir, &["npm@11.0.0"]);
    assert_success(&output);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("secret"));
    assert_eq!(document(&output)["hasChanges"], true);
}

#[test]
fn pin_preview_compares_the_runtime_declaration_with_the_saved_file() {
    let project = CommandTempCwd::init();
    let dir = &project.workspace;
    write_manifest_value(
        dir,
        &json!({
            "devDependencies":{"node":"runtime:22"},
            "devEngines":{"packageManager":{"name":"npm","version":"11.0.0"}}
        }),
    );
    let output = preview(dir, &["npm@11.0.0", "--pm-on-fail=ignore"]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["hasChanges"], true);
    assert_eq!(
        report["manifests"]["package.json"][0],
        json!({"path":["devDependencies","node"],"from":"runtime:22","to":null}),
    );
}

#[test]
fn catalog_pruning_counts_even_without_a_dependency_change() {
    let project = installed_project();
    let dir = &project.workspace;
    let path = dir.join("pnpm-workspace.yaml");
    let mut yaml = std::fs::read_to_string(&path).unwrap();
    yaml.push_str("\ncatalog:\n  unused: prune\n  entries:\n    unused-lib: 1.0.0\n");
    std::fs::write(path, yaml).unwrap();
    let output = preview(dir, &[FOO, "-E"]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["manifests"], json!({}));
    assert_eq!(report["catalogs"], json!({"default":{"unused-lib":null}}));
    assert_eq!(report["hasChanges"], true);
}

#[test]
fn preview_keeps_project_local_metadata_and_archive_caches_clean() {
    let project = CommandTempCwd::init().add_mocked_registry();
    let dir = &project.workspace;
    let url = format!("{}@pnpm.e2e/foo/-/foo-1.0.0.tgz", project.npmrc_info.mock_instance.url());
    for (selector, mode) in
        [(FOO, "--save-exact"), (url.as_str(), "--save-exact"), (&url, "--frozen-store")]
    {
        let output = preview(dir, &[selector, mode, "--store-dir=./store", "--cache-dir=./cache"]);
        assert_success(&output);
        assert_eq!(
            document(&output)["manifests"]["package.json"][0]["path"],
            json!(["dependencies", "@pnpm.e2e/foo"]),
        );
        assert!(!dir.join("store").exists());
        assert!(!dir.join("cache").exists());
    }
}

#[test]
fn verifying_an_installed_dependency_keeps_the_preview_cache_clean() {
    let project = installed_project();
    let dir = &project.workspace;
    let output = preview(dir, &["example@link:./fixture", "--cache-dir=./cache"]);
    assert_success(&output);
    assert!(!dir.join("cache").exists());
}

#[test]
fn catalog_pruning_redacts_url_keys() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("catalog:\n  unused: prune\n  entries:\n    'https://user:secret@example.invalid/archive?secret': 1.0.0\n    'https://example.invalid/archive?other-secret': 1.0.0\n    'https://example.invalid/archive (1)': 1.0.0\n");
    fixture.project("first", "first", ManifestDeps::default());
    let output = preview(&fixture.workspace, &["--filter", "first", FOO]);
    assert_success(&output);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("secret"));
    assert_eq!(
        document(&output)["catalogs"],
        json!({"default":{
            "https://example.invalid/archive (1)":null,
            "https://example.invalid/archive (2)":null,
            "https://example.invalid/archive (3)":null
        }}),
    );
}

#[test]
fn preview_excludes_proposals_that_catalog_pruning_discards() {
    let project = CommandTempCwd::init().add_mocked_registry();
    let dir = &project.workspace;
    let path = dir.join("pnpm-workspace.yaml");
    let mut yaml = std::fs::read_to_string(&path).unwrap();
    yaml.push_str("\ncatalog:\n  unused: prune\n  entries: {}\n");
    std::fs::write(&path, yaml).unwrap();
    write_manifest_value(dir, &json!({"peerDependencies":{"@pnpm.e2e/foo":"1.0.0"}}));
    let output = preview(dir, &[FOO, "--save-catalog"]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["catalogs"], json!({}));
    assert_eq!(report["manifests"], json!({}));
    let added = pnpm_at(dir)
        .with_args(["add", FOO, "--save-catalog", "--lockfile-only"])
        .output()
        .unwrap();
    assert_success(&added);
    assert!(!std::fs::read_to_string(path).unwrap().contains("@pnpm.e2e/foo"));
}

#[test]
fn dedicated_projects_prune_after_the_last_reference_is_removed() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("sharedWorkspaceLockfile: false\ncatalog:\n  unused: prune\n  entries:\n    example: 1.0.0\n");
    for name in ["first", "second"] {
        fixture.project(
            name,
            name,
            ManifestDeps { prod: &[("example", "catalog:")], ..Default::default() },
        );
    }
    let dir = &fixture.workspace;
    let one = preview(dir, &["--filter", "first", "example@link:./local"]);
    assert_success(&one);
    assert_eq!(document(&one)["catalogs"], json!({}));
    let both = preview(dir, &["-r", "example@link:./local"]);
    assert_success(&both);
    assert_eq!(document(&both)["catalogs"], json!({"default":{"example":null}}));
}

#[test]
fn dedicated_projects_see_catalog_proposals_in_workspace_order() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("sharedWorkspaceLockfile: false\nworkspaceConcurrency: 1\n");
    for (name, version) in [("first", "1.0.0"), ("second", "100.0.0")] {
        fixture.project(
            name,
            name,
            ManifestDeps { prod: &[("@pnpm.e2e/foo", version)], ..Default::default() },
        );
    }
    let dir = &fixture.workspace;
    let output = preview(dir, &["-r", "--save-catalog", "@pnpm.e2e/foo"]);
    assert_success(&output);
    let report = document(&output);
    assert_eq!(report["catalogs"], json!({"default":{"@pnpm.e2e/foo":"1.0.0"}}));
    assert_eq!(
        report["manifests"],
        json!({"packages/first/package.json":[{"path":["dependencies","@pnpm.e2e/foo"],"from":"1.0.0","to":"catalog:"}]}),
    );
    assert_eq!(
        report["lockfiles"]["packages/second"]["importers"]["."]["added"]["@pnpm.e2e/foo"],
        "100.0.0",
    );
}
