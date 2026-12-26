use super::{
    add,
    manifest,
    serve_package,
    setup,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
    process::Command,
};

const WORKSPACE_YAML: &str = "packages:\n  - 'packages/*'\nminimumReleaseAge: 0\nstoreDir: .store\ncacheDir: .cache\nfetchRetries: 0\n";

fn create_project(workspace: &Path, name: &str) -> std::path::PathBuf {
    let dir = workspace.join("packages").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("package.json"), json!({"name": name, "version": "1.0.0"}).to_string())
        .unwrap();
    dir
}

#[test]
fn a_workspace_root_tsconfig_turns_on_save_types_in_a_member_project() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let _package = serve_package(&mut server, "example", &json!({}));
    let _types = serve_package(&mut server, "@types/example", &json!({}));
    setup(&workspace, &server.url());
    fs::write(workspace.join("pnpm-workspace.yaml"), WORKSPACE_YAML).unwrap();
    fs::write(workspace.join("tsconfig.json"), "{}").unwrap();
    let app_dir = create_project(&workspace, "app");
    add(&app_dir, &["example"]).assert().success();
    assert_eq!(manifest(&app_dir)["devDependencies"]["@types/example"], "^1.0.0");
    drop(root);
}

#[test]
fn a_filtered_add_checks_each_project_for_a_tsconfig() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let _package = serve_package(&mut server, "example", &json!({}));
    let _types = serve_package(&mut server, "@types/example", &json!({}));
    setup(&workspace, &server.url());
    fs::write(workspace.join("pnpm-workspace.yaml"), WORKSPACE_YAML).unwrap();
    let typescript_dir = create_project(&workspace, "app-ts");
    fs::write(typescript_dir.join("tsconfig.json"), "{}").unwrap();
    let javascript_dir = create_project(&workspace, "app-js");
    Command::cargo_bin("pnpm")
        .unwrap()
        .with_current_dir(&workspace)
        .with_args(["--filter", "app-*", "add", "example", "--lockfile-only", "--ignore-scripts"])
        .assert()
        .success();
    let typescript = manifest(&typescript_dir);
    assert_eq!(typescript["dependencies"]["example"], "^1.0.0");
    assert_eq!(typescript["devDependencies"]["@types/example"], "^1.0.0");
    let javascript = manifest(&javascript_dir);
    assert_eq!(javascript["dependencies"]["example"], "^1.0.0");
    assert_eq!(javascript["devDependencies"], Value::Null);
    drop(root);
}

#[test]
fn local_catalog_packages_do_not_trigger_a_registry_types_lookup() {
    for status in [404, 500] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        let mut server = mockito::Server::new();
        setup(&workspace, &server.url());
        fs::write(
            workspace.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\nminimumReleaseAge: 0\nstoreDir: .store\ncacheDir: .cache\nfetchRetries: 0\nlinkWorkspacePackages: true\ncatalog:\n  '@scope/ws-lib': '^1.0.0'\n",
        )
        .unwrap();
        let lib_dir = workspace.join("packages/lib");
        let app_dir = workspace.join("packages/app");
        fs::create_dir_all(&lib_dir).unwrap();
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(
            lib_dir.join("package.json"),
            json!({"name": "@scope/ws-lib", "version": "1.2.3"}).to_string(),
        )
        .unwrap();
        fs::write(
            app_dir.join("package.json"),
            json!({"name": "app", "version": "1.0.0"}).to_string(),
        )
        .unwrap();
        let _unpublished = server
            .mock("GET", mockito::Matcher::Regex("(?i)^/@scope%2fws-lib$".to_string()))
            .with_status(status)
            .expect_at_least(0)
            .create();
        let types_lookup = server
            .mock("GET", mockito::Matcher::Regex("(?i)^/@types".to_string()))
            .expect(0)
            .create();
        add(&app_dir, &["@scope/ws-lib@catalog:", "--save-types"]).assert().success();
        let result = manifest(&app_dir);
        assert_eq!(result["dependencies"]["@scope/ws-lib"], "catalog:");
        assert_eq!(result["devDependencies"], Value::Null);
        types_lookup.assert();
        drop(root);
    }
}

#[test]
fn disabled_linking_does_not_skip_types_for_matching_local_version() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let _package = serve_package(&mut server, "@scope/ws-lib", &json!({}));
    let _types = serve_package(&mut server, "@types/scope__ws-lib", &json!({}));
    setup(&workspace, &server.url());
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\nminimumReleaseAge: 0\nstoreDir: .store\ncacheDir: .cache\nfetchRetries: 0\nlinkWorkspacePackages: false\ncatalog:\n  '@scope/ws-lib': '^1.0.0'\n",
    )
    .unwrap();
    let lib_dir = workspace.join("packages/lib");
    let app_dir = workspace.join("packages/app");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        lib_dir.join("package.json"),
        json!({"name": "@scope/ws-lib", "version": "1.0.0"}).to_string(),
    )
    .unwrap();
    fs::write(app_dir.join("package.json"), json!({"name": "app", "version": "1.0.0"}).to_string())
        .unwrap();
    add(&app_dir, &["@scope/ws-lib@catalog:", "--save-types"]).assert().success();
    let result = manifest(&app_dir);
    assert_eq!(result["dependencies"]["@scope/ws-lib"], "catalog:");
    assert_eq!(result["devDependencies"]["@types/scope__ws-lib"], "^1.0.0");
    drop(root);
}

#[test]
fn alias_collision_with_local_package_still_saves_types() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let _package = serve_package(&mut server, "example", &json!({}));
    let _types = serve_package(&mut server, "@types/example", &json!({}));
    setup(&workspace, &server.url());
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\nminimumReleaseAge: 0\nstoreDir: .store\ncacheDir: .cache\nfetchRetries: 0\nlinkWorkspacePackages: true\n",
    )
    .unwrap();
    let lib_dir = workspace.join("packages/lib");
    let app_dir = workspace.join("packages/app");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        lib_dir.join("package.json"),
        json!({"name": "renamed", "version": "1.0.0"}).to_string(),
    )
    .unwrap();
    fs::write(app_dir.join("package.json"), json!({"name": "app", "version": "1.0.0"}).to_string())
        .unwrap();
    add(&app_dir, &["renamed@npm:example@1", "--save-types"]).assert().success();
    let result = manifest(&app_dir);
    assert_eq!(result["dependencies"]["renamed"], "npm:example@^1.0.0");
    assert_eq!(result["devDependencies"]["@types/renamed"], "npm:@types/example@^1.0.0");
    drop(root);
}

#[test]
fn catalog_package_newer_on_registry_than_local_saves_types() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let tarball = pnpm_testing_utils_registry::fixtures::minimal_tarball("@scope/ws-lib", "1.1.0");
    let integrity = ssri::Integrity::from(tarball.as_slice()).to_string();
    let version = json!({
        "name": "@scope/ws-lib", "version": "1.1.0",
        "dist": {"tarball": format!("{}/@scope/ws-lib/-/package.tgz", server.url()), "integrity": integrity}
    });
    let packument = json!({
        "name": "@scope/ws-lib", "dist-tags": {"latest": "1.1.0"},
        "versions": {"1.1.0": version},
        "time": {"1.1.0": "2020-01-01T00:00:00.000Z"}
    });
    let _package = server
        .mock("GET", mockito::Matcher::Regex("(?i)^/@scope%2fws-lib$".to_string()))
        .with_header("content-type", "application/json")
        .with_body(packument.to_string())
        .expect_at_least(1)
        .create();
    let _types = serve_package(&mut server, "@types/scope__ws-lib", &json!({}));
    setup(&workspace, &server.url());
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\nminimumReleaseAge: 0\nstoreDir: .store\ncacheDir: .cache\nfetchRetries: 0\nlinkWorkspacePackages: true\ncatalog:\n  '@scope/ws-lib': '^1.0.0'\n",
    )
    .unwrap();
    let lib_dir = workspace.join("packages/lib");
    let app_dir = workspace.join("packages/app");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        lib_dir.join("package.json"),
        json!({"name": "@scope/ws-lib", "version": "1.0.0"}).to_string(),
    )
    .unwrap();
    fs::write(app_dir.join("package.json"), json!({"name": "app", "version": "1.0.0"}).to_string())
        .unwrap();
    add(&app_dir, &["@scope/ws-lib@catalog:", "--save-types"]).assert().success();
    let result = manifest(&app_dir);
    assert_eq!(result["dependencies"]["@scope/ws-lib"], "catalog:");
    assert_eq!(result["devDependencies"]["@types/scope__ws-lib"], "^1.0.0");
    drop(root);
}

#[test]
fn local_alias_target_falls_back_when_registry_is_unavailable() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    setup(&workspace, &server.url());
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\nminimumReleaseAge: 0\nstoreDir: .store\ncacheDir: .cache\nfetchRetries: 0\nlinkWorkspacePackages: true\n",
    )
    .unwrap();
    let lib_dir = workspace.join("packages/lib");
    let app_dir = workspace.join("packages/app");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        lib_dir.join("package.json"),
        json!({"name": "example", "version": "1.0.0"}).to_string(),
    )
    .unwrap();
    fs::write(
        app_dir.join("package.json"),
        json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": {
                "renamed": "npm:example@^1.0.0"
            }
        })
        .to_string(),
    )
    .unwrap();
    let unavailable = server
        .mock("GET", mockito::Matcher::Regex("(?i)^/example$".to_string()))
        .with_status(404)
        .expect_at_least(1)
        .create();
    let types_lookup = server
        .mock("GET", mockito::Matcher::Regex("(?i)^/@types".to_string()))
        .expect(0)
        .create();
    add(&app_dir, &["renamed", "--save-types"]).assert().success();
    let result = manifest(&app_dir);
    assert_eq!(result["dependencies"]["renamed"], "npm:example@^1.0.0");
    assert_eq!(result["devDependencies"], Value::Null);
    unavailable.assert();
    types_lookup.assert();
    drop(root);
}

#[test]
fn revision_qualified_specifier_still_saves_types_despite_matching_local_version() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let tarball = pnpm_testing_utils_registry::fixtures::minimal_tarball("@scope/ws-lib", "1.0.0");
    let integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha512)
        .chain(&tarball)
        .result()
        .to_string();
    let version = json!({
        "name": "@scope/ws-lib",
        "version": "1.0.0",
        "dist": {
            "tarball": format!("{}/@scope/ws-lib@1.0.0+r2", server.url()),
            "integrity": integrity,
            "revision": 2,
            "revisions": [
                {"revision": 0, "tarball": format!("{}/@scope/ws-lib@1.0.0+r0", server.url()), "integrity": integrity, "manifest": {}},
                {"revision": 1, "tarball": format!("{}/@scope/ws-lib@1.0.0+r1", server.url()), "integrity": integrity, "manifest": {}},
                {"revision": 2, "tarball": format!("{}/@scope/ws-lib@1.0.0+r2", server.url()), "integrity": integrity, "manifest": {}}
            ]
        }
    });
    let packument = json!({
        "name": "@scope/ws-lib",
        "dist-tags": {"latest": "1.0.0"},
        "versions": {"1.0.0": version},
        "time": {"1.0.0": "2020-01-01T00:00:00.000Z"}
    });
    let _package = server
        .mock("GET", mockito::Matcher::Regex("(?i)^/@scope%2fws-lib$".to_string()))
        .with_header("content-type", "application/json")
        .with_body(packument.to_string())
        .expect_at_least(1)
        .create();
    let _types = serve_package(&mut server, "@types/scope__ws-lib", &json!({}));
    setup(&workspace, &server.url());
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\nminimumReleaseAge: 0\nstoreDir: .store\ncacheDir: .cache\nfetchRetries: 0\nlinkWorkspacePackages: true\npreferWorkspacePackages: true\ncatalog:\n  '@scope/ws-lib': '1.0.0+r2'\n",
    )
    .unwrap();
    let lib_dir = workspace.join("packages/lib");
    let app_dir = workspace.join("packages/app");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        lib_dir.join("package.json"),
        json!({"name": "@scope/ws-lib", "version": "1.0.0"}).to_string(),
    )
    .unwrap();
    fs::write(app_dir.join("package.json"), json!({"name": "app", "version": "1.0.0"}).to_string())
        .unwrap();
    add(&app_dir, &["@scope/ws-lib@catalog:", "--save-types"]).assert().success();
    let result = manifest(&app_dir);
    assert_eq!(result["dependencies"]["@scope/ws-lib"], "catalog:");
    assert_eq!(result["devDependencies"]["@types/scope__ws-lib"], "^1.0.0");
    drop(root);
}

#[test]
fn prefer_workspace_packages_with_no_downgrade_skips_types_when_registry_is_newer() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let tarball = pnpm_testing_utils_registry::fixtures::minimal_tarball("@scope/ws-lib", "1.1.0");
    let integrity = ssri::Integrity::from(tarball.as_slice()).to_string();
    let version = json!({
        "name": "@scope/ws-lib", "version": "1.1.0",
        "dist": {"tarball": format!("{}/@scope/ws-lib/-/package.tgz", server.url()), "integrity": integrity}
    });
    let packument = json!({
        "name": "@scope/ws-lib", "dist-tags": {"latest": "1.1.0"},
        "versions": {"1.1.0": version},
        "time": {"1.1.0": "2020-01-01T00:00:00.000Z"}
    });
    let package = server
        .mock("GET", mockito::Matcher::Regex("(?i)^/@scope%2fws-lib$".to_string()))
        .with_header("content-type", "application/json")
        .with_body(packument.to_string())
        .expect_at_least(1)
        .create();
    let types_lookup = server
        .mock("GET", mockito::Matcher::Regex("(?i)^/@types".to_string()))
        .expect(0)
        .create();
    setup(&workspace, &server.url());
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\nminimumReleaseAge: 0\nstoreDir: .store\ncacheDir: .cache\nfetchRetries: 0\nlinkWorkspacePackages: true\npreferWorkspacePackages: true\ntrustPolicy: no-downgrade\ncatalog:\n  '@scope/ws-lib': '^1.0.0'\n",
    )
    .unwrap();
    let lib_dir = workspace.join("packages/lib");
    let app_dir = workspace.join("packages/app");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        lib_dir.join("package.json"),
        json!({"name": "@scope/ws-lib", "version": "1.0.0"}).to_string(),
    )
    .unwrap();
    fs::write(app_dir.join("package.json"), json!({"name": "app", "version": "1.0.0"}).to_string())
        .unwrap();
    add(&app_dir, &["@scope/ws-lib@catalog:", "--save-types"]).assert().success();
    let result = manifest(&app_dir);
    assert_eq!(result["dependencies"]["@scope/ws-lib"], "catalog:");
    assert_eq!(result["devDependencies"], Value::Null);
    package.assert();
    types_lookup.assert();
    drop(root);
}
