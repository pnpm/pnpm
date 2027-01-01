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

fn serve_downgraded_package(server: &mut mockito::Server, name: &str) -> mockito::Mock {
    let manifest = |version: &str| {
        let tarball = pnpm_testing_utils_registry::fixtures::minimal_tarball(name, version);
        json!({
            "name": name,
            "version": version,
            "dist": {
                "tarball": format!("{}/{name}/-/{version}.tgz", server.url()),
                "integrity": ssri::Integrity::from(tarball.as_slice()).to_string(),
            },
        })
    };
    let mut trusted = manifest("4.0.1");
    trusted["_npmUser"] = json!({
        "name": "alice",
        "trustedPublisher": { "id": "github", "oidcConfigId": "release" },
    });
    trusted["dist"]["attestations"] =
        json!({ "provenance": { "predicateType": "https://slsa.dev/provenance/v1" } });
    let packument = json!({
        "name": name,
        "dist-tags": { "latest": "4.0.3" },
        "versions": { "4.0.1": trusted, "4.0.3": manifest("4.0.3") },
        "time": {
            "4.0.1": "2020-01-01T00:00:00.000Z",
            "4.0.3": "2020-02-01T00:00:00.000Z",
        },
    });
    let encoded = name.replace('/', "%2f");
    server
        .mock("GET", mockito::Matcher::Regex(format!("(?i)^/{encoded}$")))
        .with_header("content-type", "application/json")
        .with_body(packument.to_string())
        .expect_at_least(1)
        .create()
}

fn setup(workspace: &Path, registry: &str, settings: &str) {
    fs::write(workspace.join("package.json"), "{}").unwrap();
    fs::write(
        workspace.join(".npmrc"),
        format!("registry={registry}/\n@jsr:registry={registry}/\n"),
    )
    .unwrap();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!(
            "minimumReleaseAge: 0\nstoreDir: .store\ncacheDir: .cache\nfetchRetries: 0\ntrustPolicy: no-downgrade\n{settings}",
        ),
    )
    .unwrap();
}

fn add(workspace: &Path, args: &[&str]) -> Command {
    Command::cargo_bin("pnpm")
        .unwrap()
        .with_current_dir(workspace)
        .with_args(["add", "--lockfile-only", "--ignore-scripts"])
        .with_args(args)
}

fn manifest(workspace: &Path) -> Value {
    serde_json::from_slice(&fs::read(workspace.join("package.json")).unwrap()).unwrap()
}

fn lockfile(workspace: &Path) -> String {
    fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap()
}

#[test]
fn saves_the_newest_version_that_is_not_a_trust_downgrade() {
    for (selector, alias, saved) in [
        ("example@4", "example", "^4.0.1"),
        ("example@latest", "example", "^4.0.1"),
        ("example", "example", "^4.0.1"),
        ("renamed@npm:example@4", "renamed", "npm:example@^4.0.1"),
    ] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        let mut server = mockito::Server::new();
        let _package = serve_downgraded_package(&mut server, "example");
        setup(&workspace, &server.url(), "");

        let assert = add(&workspace, &[selector]).assert().success();

        assert_eq!(manifest(&workspace)["dependencies"][alias], saved, "{selector}");
        let lockfile = lockfile(&workspace);
        assert!(lockfile.contains("example@4.0.1:"), "{selector}: {lockfile}");
        assert!(!lockfile.contains("4.0.3"), "{selector}: {lockfile}");
        assert_warns_once(assert.get_output(), "example", selector);
        drop(root);
    }
}

fn assert_warns_once(output: &std::process::Output, name: &str, context: &str) {
    let printed = [&output.stdout[..], &output.stderr[..]].concat();
    let printed = String::from_utf8_lossy(&printed);
    let warning = format!(
        "Skipped trust downgrades rejected by trustPolicy: {name}@4.0.3. Resolved {name}@4.0.1 instead.",
    );
    assert_eq!(printed.matches(&warning).count(), 1, "{context}: {printed}");
}

#[test]
fn install_warns_about_the_trust_downgrades_it_skips() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let _package = serve_downgraded_package(&mut server, "example");
    setup(&workspace, &server.url(), "");
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"example":"4"}}"#).unwrap();

    let assert = pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    assert_warns_once(assert.get_output(), "example", "install");
    drop(root);
}

#[test]
fn saves_companion_types_that_are_not_a_trust_downgrade() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let _package = serve_downgraded_package(&mut server, "example");
    let _types = serve_downgraded_package(&mut server, "@types/example");
    setup(&workspace, &server.url(), "");

    add(&workspace, &["example", "--save-types"]).assert().success();

    let manifest = manifest(&workspace);
    assert_eq!(manifest["dependencies"]["example"], "^4.0.1");
    assert_eq!(manifest["devDependencies"]["@types/example"], "^4.0.1");
    drop(root);
}

#[test]
fn fails_when_only_a_trust_downgrade_satisfies_the_request() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let _package = serve_downgraded_package(&mut server, "example");
    setup(&workspace, &server.url(), "");

    let assert = add(&workspace, &["example@4.0.3"]).assert().failure();

    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(stderr.contains(r#"trust downgrade for "example@4.0.3""#), "{stderr}");
    assert_eq!(manifest(&workspace), json!({}));
    drop(root);
}

#[test]
fn saves_a_version_the_trust_policy_excludes() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let _package = serve_downgraded_package(&mut server, "example");
    setup(&workspace, &server.url(), "trustPolicyExclude:\n  - example@4.0.3\n");

    add(&workspace, &["example@4"]).assert().success();

    assert_eq!(manifest(&workspace)["dependencies"]["example"], "^4.0.3");
    drop(root);
}

#[test]
fn saves_a_jsr_version_that_is_not_a_trust_downgrade() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let _package = serve_downgraded_package(&mut server, "@jsr/scope__example");
    setup(&workspace, &server.url(), "");

    let assert = add(&workspace, &["jsr:@scope/example@4"]).assert().success();

    assert_eq!(manifest(&workspace)["dependencies"]["@scope/example"], "jsr:^4.0.1");
    assert_warns_once(assert.get_output(), "@jsr/scope__example", "jsr");
    drop(root);
}

/// The second install has no cache, so it verifies the lockfile itself.
#[test]
fn a_fresh_install_locks_a_version_that_passes_verification() {
    for (alias, served, declared) in [
        ("@scope/example", "@jsr/scope__example", "jsr:^4.0.0"),
        ("@scope/example", "@scope/example", "work:^4.0.0"),
    ] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        let mut server = mockito::Server::new();
        let _package = serve_downgraded_package(&mut server, served);
        setup(&workspace, &server.url(), &format!("namedRegistries:\n  work: {}/\n", server.url()));
        let declaring = json!({ "dependencies": { alias: declared } });
        fs::write(workspace.join("package.json"), declaring.to_string()).unwrap();
        let install = |args: &[&str]| {
            Command::cargo_bin("pnpm")
                .unwrap()
                .with_current_dir(&workspace)
                .with_args(["install", "--lockfile-only"])
                .with_args(args)
                .assert()
                .success()
        };

        let assert = install(&[]);

        assert_warns_once(assert.get_output(), served, declared);
        let lockfile = lockfile(&workspace);
        assert!(lockfile.contains("4.0.1"), "{declared}: {lockfile}");
        assert!(!lockfile.contains("4.0.3"), "{declared}: {lockfile}");
        fs::remove_dir_all(workspace.join(".cache")).unwrap();
        install(&["--frozen-lockfile"]);
        drop(root);
    }
}

#[test]
fn pins_a_declared_range_to_the_version_the_install_would_resolve() {
    for (name, served, declared, saved) in [
        ("example", "example", "^4.0.0", "4.0.1"),
        ("@scope/example", "@jsr/scope__example", "jsr:^4.0.0", "jsr:4.0.1"),
    ] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        let mut server = mockito::Server::new();
        let _package = serve_downgraded_package(&mut server, served);
        setup(&workspace, &server.url(), "");
        let declaring = json!({ "dependencies": { name: declared } });
        fs::write(workspace.join("package.json"), declaring.to_string()).unwrap();

        add(&workspace, &[name, "--save-exact"]).assert().success();

        assert_eq!(manifest(&workspace)["dependencies"][name], saved, "{declared}");
        drop(root);
    }
}
