//! Recursive-publish integration tests. The registry tests drive the real
//! binary against a `mockito` registry (pnpr's `TestRegistry` is proxy-mode
//! and rejects path-less publishes), porting the plain token-auth scenarios
//! from pnpm's `recursivePublish.ts`.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use mockito::Matcher;
use pipe_trait::Pipe;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
};

/// Write a `pnpm-workspace.yaml` listing `names` as packages, plus a
/// `package.json` per name under its own subdirectory of `workspace`.
fn write_workspace(workspace: &Path, manifests: &[(&str, Value)]) {
    let packages = manifests
        .iter()
        .map(|(name, _)| format!("  - {name}"))
        .collect::<Vec<_>>();
    let workspace_yaml = format!("packages:\n{}\n", packages.join("\n"));
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml)
        .expect("write pnpm-workspace.yaml");
    for (name, manifest) in manifests {
        let dir = workspace.join(name);
        fs::create_dir_all(&dir).expect("create project dir");
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    }
}

fn private_pkg(name: &str) -> Value {
    json!({ "name": name, "version": "1.0.0", "private": true })
}

fn public_pkg(name: &str) -> Value {
    json!({ "name": name, "version": "1.0.0" })
}

/// Point the workspace at `registry` for publishing.
fn write_registry_npmrc(workspace: &Path, registry: &str) {
    fs::write(workspace.join(".npmrc"), format!("registry={registry}\n")).expect("write .npmrc");
}

/// Clear the CI / OIDC environment so the spawned publish never attempts an
/// id-token exchange and stays offline against the mocked registry, and pin
/// the config layers below `pnpm-workspace.yaml` to nothing.
///
/// The global `config.yaml` matters here even for the tests that set no publish
/// setting: these projects are unscoped, so a developer's own
/// `access: restricted` would fail them with `ERR_PNPM_UNSCOPED_RESTRICTED`,
/// and a `provenance: true` would send them into the sigstore path.
/// `CommandTempCwd` already strips the `PNPM_CONFIG_*` overlay.
fn clear_ci<Command: CommandExtra>(command: Command, workspace: &Path) -> Command {
    command
        .without_env("GITHUB_ACTIONS")
        .without_env("GITLAB_CI")
        .without_env("NPM_ID_TOKEN")
        .without_env("ACTIONS_ID_TOKEN_REQUEST_TOKEN")
        .without_env("ACTIONS_ID_TOKEN_REQUEST_URL")
        .with_env("XDG_CONFIG_HOME", workspace)
}

/// Under `--no-fail-if-no-match`, a `--filter` that matches no project
/// narrows the workspace to nothing, so recursive publish exits 0 without
/// publishing or writing a summary, an empty selection is a no-op.
#[test]
fn recursive_publish_filter_no_match_is_a_noop() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[("project-1", private_pkg("project-1")), ("project-2", private_pkg("project-2"))],
    );

    pacquet
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--filter=does-not-exist")
        .with_arg("--no-fail-if-no-match")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    assert!(
        !workspace.join("pnpm-publish-summary.json").exists(),
        "an empty selection must not write a publish summary",
    );

    drop(root);
}

/// When every selected package is private there is nothing to publish, so the
/// command succeeds and `--report-summary` records an empty `publishedPackages`
/// list. No registry request is made because private packages are filtered out
/// before the already-published check.
#[test]
fn recursive_publish_all_private_writes_empty_summary() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[("project-1", private_pkg("project-1")), ("project-2", private_pkg("project-2"))],
    );

    pacquet
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--report-summary")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    let summary = workspace
        .join("pnpm-publish-summary.json")
        .pipe(fs::read_to_string)
        .expect("read pnpm-publish-summary.json");
    let value: Value = serde_json::from_str(&summary).expect("parse publish summary");
    assert_eq!(
        value["publishedPackages"]
            .as_array()
            .expect("publishedPackages is an array")
            .len(),
        0,
        "no package should be published when all are private",
    );

    drop(root);
}

/// `publish -r --json` prints the per-package summaries as a JSON array on
/// stdout, an empty array when nothing is published. Exercised on the
/// all-private no-op path so no registry request is made.
#[test]
fn recursive_publish_json_prints_empty_array_when_nothing_published() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[("project-1", private_pkg("project-1")), ("project-2", private_pkg("project-2"))],
    );

    let assert = pacquet
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--json")
        .with_arg("--no-git-checks")
        .assert()
        .success();
    // The global "no new packages" info line shares stdout with the reporter
    // (matching pnpm's `logger.info`), so assert on the JSON array line itself
    // rather than the whole stream: it is present only because `--json` prints
    // `publishedPackages`, and disappears if that print is dropped.
    let stdout = assert.get_output().stdout.pipe_as_ref(String::from_utf8_lossy);
    assert!(
        stdout
            .lines()
            .any(|line| line.trim() == "[]"),
        "recursive --json must print the published-packages array (empty here) on stdout, got: {stdout:?}",
    );

    drop(root);
}

/// `--batch` packs every selected package and sends their publish documents to
/// pnpr's endpoint in one request instead of falling back to per-package PUTs.
#[test]
fn recursive_publish_batches_selected_packages() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("project-1")), ("project-2", public_pkg("project-2"))],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));
    let batch = server
        .mock("PUT", "/-/pnpr/v0/publish")
        .match_body(Matcher::PartialJson(serde_json::json!({
            "packages": [
                { "name": "project-1", "dist-tags": { "next": "1.0.0" } },
                { "name": "project-2", "dist-tags": { "next": "1.0.0" } },
            ],
        })))
        .with_status(201)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();
    let individual = server
        .mock("PUT", Matcher::Regex(r"^/project-[12]$".to_string()))
        .expect(0)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--batch")
        .with_arg("--config.tag=next")
        .with_arg("--force")
        .with_arg("--no-git-checks")
        .assert()
        .success();
    batch.assert();
    individual.assert();

    drop(root);
}

#[test]
fn recursive_batch_publish_runs_completed_group_postpublish_scripts_before_a_later_failure() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut first_registry = mockito::Server::new();
    let mut second_registry = mockito::Server::new();
    write_workspace(
        &workspace,
        &[
            (
                "project-1",
                json!({
                    "name": "project-1",
                    "version": "1.0.0",
                    "publishConfig": { "registry": format!("{}/", first_registry.url()) },
                    "scripts": {
                        "postpublish": r#"node -e "require('fs').writeFileSync('post-published', '')""#,
                    },
                }),
            ),
            (
                "project-2",
                json!({
                    "name": "project-2",
                    "version": "1.0.0",
                    "dependencies": { "project-1": "1.0.0" },
                    "publishConfig": { "registry": format!("{}/", second_registry.url()) },
                    "scripts": {
                        "postpublish": r#"node -e "require('fs').writeFileSync('post-published', '')""#,
                    },
                }),
            ),
        ],
    );
    let workspace_manifest =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace manifest");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("{workspace_manifest}linkWorkspacePackages: true\n"),
    )
    .expect("enable workspace linking");
    write_registry_npmrc(&workspace, &format!("{}/", first_registry.url()));
    let first_batch = first_registry
        .mock("PUT", "/-/pnpr/v0/publish")
        .with_status(201)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();
    let second_batch = second_registry
        .mock("PUT", "/-/pnpr/v0/publish")
        .with_status(500)
        .with_body(r#"{"error":"publish failed"}"#)
        .expect(1)
        .create();

    let assert = clear_ci(pacquet, &workspace)
        .with_args(["-r", "publish", "--batch", "--force", "--no-git-checks"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(first_batch.matched(), "the first registry was not published: {stderr}");
    first_batch.assert();
    second_batch.assert();
    assert!(workspace.join("project-1/post-published").exists());
    assert!(!workspace.join("project-2/post-published").exists());

    drop(root);
}

/// Whether every package in a batch body has attachments, and every one of
/// them names a staged archive by integrity rather than carrying `data`.
fn references_staged_archives(body: &Value) -> bool {
    body["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .all(|package| {
            package["_attachments"]
                .as_object()
                .is_some_and(|attachments| {
                    !attachments.is_empty() && attachments.values().all(names_staged_archive)
                })
        })
}

/// Whether `attachment` names a staged archive by integrity rather than
/// carrying `data`.
fn names_staged_archive(attachment: &Value) -> bool {
    attachment.get("data").is_none()
        && attachment["integrity"]
            .as_str()
            .is_some_and(|integrity| integrity.starts_with("sha512-"))
}

/// A batch bound for a registry declared `serverType: pnpr` uploads each
/// archive on its own request first, and the commit names them by
/// integrity. An archive the registry holds staged already is not sent again.
#[test]
fn recursive_batch_publish_to_pnpr_stages_archives_before_the_commit() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("project-1")), ("project-2", public_pkg("project-2"))],
    );
    let registry = format!("{}/", server.url());
    write_registry_npmrc(&workspace, &registry);
    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("{workspace_yaml}registries:\n  '{registry}':\n    serverType: pnpr\n"),
    )
    .expect("declare the registry pnpr");
    let lookups = server
        .mock("HEAD", Matcher::Regex("^/-/pnpr/v0/publish/archives/sha512-".to_string()))
        .with_status(404)
        .expect(2)
        .create();
    let uploads = server
        .mock("PUT", Matcher::Regex("^/-/pnpr/v0/publish/archives/sha512-".to_string()))
        .match_header("content-type", "application/octet-stream")
        .with_status(201)
        .expect(2)
        .create();
    let batch = server
        .mock("PUT", "/-/pnpr/v0/publish")
        .match_request(|request| {
            let body: Value =
                serde_json::from_str(&request.utf8_lossy_body().expect("body")).expect("JSON body");
            body["packages"]
                .as_array()
                .is_some_and(|packages| packages.len() == 2)
                && references_staged_archives(&body)
        })
        .with_status(201)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_args(["-r", "publish", "--batch", "--force", "--no-git-checks"])
        .assert()
        .success();
    lookups.assert();
    uploads.assert();
    batch.assert();

    drop(root);
}

/// A registry not declared `serverType: pnpr` gets today's batch: every
/// archive inline, and no staging requests.
#[test]
fn recursive_batch_publish_to_another_registry_carries_archives_inline() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(&workspace, &[("project-1", public_pkg("project-1"))]);
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));
    let staging = ["HEAD", "PUT"].map(|method| {
        server
            .mock(method, Matcher::Regex("^/-/pnpr/v0/publish/archives/sha512-".to_string()))
            .expect(0)
            .create()
    });
    let batch = server
        .mock("PUT", "/-/pnpr/v0/publish")
        .match_request(|request| {
            let body: Value =
                serde_json::from_str(&request.utf8_lossy_body().expect("body")).expect("JSON body");
            body["packages"][0]["_attachments"]["project-1-1.0.0.tgz"]["data"].is_string()
        })
        .with_status(201)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_args(["-r", "publish", "--batch", "--force", "--no-git-checks"])
        .assert()
        .success();
    for mock in staging {
        mock.assert();
    }
    batch.assert();

    drop(root);
}

#[test]
fn recursive_batch_publish_rejects_mixed_credentials_for_one_registry() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("@scope/project-1")), ("project-2", public_pkg("project-2"))],
    );
    let registry = format!("{}/", server.url());
    let host = registry.strip_prefix("http://").unwrap_or(&registry);
    fs::write(
        workspace.join(".npmrc"),
        format!(
            "registry={registry}\n//{host}:_authToken=registry-token\n//{host}:@scope:_authToken=scoped-token\n",
        ),
    )
    .expect("write .npmrc");
    let batch = server
        .mock("PUT", "/-/pnpr/v0/publish")
        .expect(0)
        .create();

    let assert = clear_ci(pacquet, &workspace)
        .with_args(["-r", "publish", "--batch", "--force", "--no-git-checks"])
        .assert()
        .failure();
    batch.assert();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_BATCH_PUBLISH_CONFLICTING_CREDENTIALS"), "stderr: {stderr}");

    drop(root);
}

#[test]
fn recursive_batch_publish_accepts_one_scope_credential_for_every_package() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[
            ("project-1", public_pkg("@scope/project-1")),
            ("project-2", public_pkg("@scope/project-2")),
        ],
    );
    let registry = format!("{}/", server.url());
    let host = registry.strip_prefix("http://").unwrap_or(&registry);
    fs::write(
        workspace.join(".npmrc"),
        format!("registry={registry}\n//{host}:@scope:_authToken=scoped-token\n"),
    )
    .expect("write .npmrc");
    let batch = server
        .mock("PUT", "/-/pnpr/v0/publish")
        .match_header("authorization", "Bearer scoped-token")
        .with_status(201)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_args(["-r", "publish", "--batch", "--force", "--no-git-checks"])
        .assert()
        .success();
    batch.assert();

    drop(root);
}

#[test]
fn recursive_batch_publish_reports_an_unsupported_registry() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(&workspace, &[("project-1", public_pkg("project-1"))]);
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));
    let batch = server
        .mock("PUT", "/-/pnpr/v0/publish")
        .with_status(404)
        .expect(1)
        .create();

    let assert = clear_ci(pacquet, &workspace)
        .with_args(["-r", "publish", "--batch", "--force", "--no-git-checks"])
        .assert()
        .failure();
    batch.assert();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_BATCH_PUBLISH_UNSUPPORTED"), "stderr: {stderr}");

    drop(root);
}

/// A bare `--filter` (no `-r`) puts `publish` into recursive mode, the shape
/// `release.yml` drives
/// publishing with (`pn publish --filter=<pkg>`). Under
/// `--no-fail-if-no-match`, a filter that matches no project is then a
/// recursive no-op (exit 0); without the promotion this would fall through
/// to the single-package path and fail for lack of a `package.json` in the
/// workspace-root cwd.
#[test]
fn filter_without_recursive_flag_enters_recursive_publish() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[("project-1", private_pkg("project-1")), ("project-2", private_pkg("project-2"))],
    );

    pacquet
        .with_arg("publish")
        .with_arg("--filter=does-not-exist")
        .with_arg("--no-fail-if-no-match")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    assert!(
        !workspace.join("pnpm-publish-summary.json").exists(),
        "an empty selection must not write a publish summary",
    );

    drop(root);
}

/// The exact shape `release.yml` publishes the monorepo with, an exclusion
/// selector and no `-r` (`pn publish --filter=!<pkg> ...`). The promotion
/// enters recursive mode, the exclusion narrows the set, and because every
/// remaining package is private the run is a successful no-op that records an
/// empty `publishedPackages` list.
#[test]
fn filter_exclusion_without_recursive_flag_publishes_nothing() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[("project-1", private_pkg("project-1")), ("project-2", private_pkg("project-2"))],
    );

    pacquet
        .with_arg("publish")
        .with_arg("--filter=!project-1")
        .with_arg("--report-summary")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    let summary = workspace
        .join("pnpm-publish-summary.json")
        .pipe(fs::read_to_string)
        .expect("read pnpm-publish-summary.json");
    let value: Value = serde_json::from_str(&summary).expect("parse publish summary");
    assert_eq!(
        value["publishedPackages"]
            .as_array()
            .expect("publishedPackages is an array")
            .len(),
        0,
        "every selected package is private, so nothing is published",
    );

    drop(root);
}

/// The global `-r` short flag works *after* the `publish` subcommand, not only
/// before it, `pnpm publish -r` is the canonical recursive-publish ordering.
/// (`publish` must not declare its own `--recursive` arg, which would strip the
/// global `-r` short from the subcommand.)
#[test]
fn recursive_publish_short_flag_after_subcommand() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[("project-1", private_pkg("project-1")), ("project-2", private_pkg("project-2"))],
    );

    pacquet
        .with_arg("publish")
        .with_arg("-r")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    drop(root);
}

/// A workspace that enumerates no project is a recursive no-op that writes no
/// summary, publishing returns before the handler when there are no
/// projects, so no empty `pnpm-publish-summary.json` is emitted.
#[test]
fn recursive_publish_empty_workspace_writes_no_summary() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages: []\n")
        .expect("write pnpm-workspace.yaml");

    pacquet
        .with_arg("publish")
        .with_arg("-r")
        .with_arg("--report-summary")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    assert!(
        !workspace.join("pnpm-publish-summary.json").exists(),
        "an empty workspace must not write a publish summary",
    );

    drop(root);
}

/// Each eligible workspace package is probed (a 404 means "not yet published")
/// and then pushed with its own `PUT`.
#[test]
fn recursive_publish_pushes_each_eligible_package() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("project-1")), ("project-2", public_pkg("project-2"))],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    let probe_1 = server
        .mock("GET", "/project-1")
        .with_status(404)
        .create();
    let probe_2 = server
        .mock("GET", "/project-2")
        .with_status(404)
        .create();
    let put_1 = server
        .mock("PUT", "/project-1")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();
    let put_2 = server
        .mock("PUT", "/project-2")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    probe_1.assert();
    probe_2.assert();
    put_1.assert();
    put_2.assert();
    drop(root);
}

/// The recursive path builds its publish options from the same resolver as the
/// single-package one, so a configured `tag` has to reach every package's
/// `PUT`. Upstream re-derives `opts.tag ?? 'latest'` separately here.
#[test]
fn recursive_publish_applies_the_configured_dist_tag() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("project-1")), ("project-2", public_pkg("project-2"))],
    );
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let existing = fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml");
    fs::write(&workspace_yaml, format!("{existing}tag: next\n")).expect("append the tag setting");
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    server
        .mock("GET", Matcher::Any)
        .with_status(404)
        .create();
    let put_1 = server
        .mock("PUT", "/project-1")
        .match_body(Matcher::PartialJsonString(r#"{"dist-tags":{"next":"1.0.0"}}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();
    let put_2 = server
        .mock("PUT", "/project-2")
        .match_body(Matcher::PartialJsonString(r#"{"dist-tags":{"next":"1.0.0"}}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    put_1.assert();
    put_2.assert();
    drop(root);
}

/// A package whose current version is already on the registry is skipped; only
/// the not-yet-published package is pushed.
#[test]
fn recursive_publish_skips_already_published_packages() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("project-1")), ("project-2", public_pkg("project-2"))],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    // project-1 already has 1.0.0 published (an abbreviated packument that lists
    // the version), so it is skipped; project-2 is absent (404) and published.
    let packument = json!({
        "name": "project-1",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "project-1",
                "version": "1.0.0",
                "dist": {
                    "tarball": "http://example.test/project-1-1.0.0.tgz",
                    "integrity": "sha512-deadbeef",
                },
            },
        },
    });
    server
        .mock("GET", "/project-1")
        .with_status(200)
        .with_body(packument.to_string())
        .create();
    server
        .mock("GET", "/project-2")
        .with_status(404)
        .create();
    let put_1 = server
        .mock("PUT", "/project-1")
        .expect(0)
        .create();
    let put_2 = server
        .mock("PUT", "/project-2")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    put_1.assert();
    put_2.assert();
    drop(root);
}

/// The already-published probe addresses the registry, so a project renamed by
/// `publishConfig.name` is probed (and published) under the name the registry
/// knows. Probing the workspace name would 404 and republish a version already
/// out.
#[test]
fn recursive_publish_probes_a_renamed_project_under_its_published_name() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[(
            "project-1",
            json!({
                "name": "workspace-only-name",
                "version": "1.0.0",
                "publishConfig": { "name": "published-name" },
            }),
        )],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    let packument = json!({
        "name": "published-name",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "published-name",
                "version": "1.0.0",
                "dist": {
                    "tarball": "http://example.test/published-name-1.0.0.tgz",
                    "integrity": "sha512-deadbeef",
                },
            },
        },
    });
    let probe = server
        .mock("GET", "/published-name")
        .with_status(200)
        .with_body(packument.to_string())
        .create();
    let workspace_name_probe = server
        .mock("GET", "/workspace-only-name")
        .expect(0)
        .create();
    let put = server
        .mock("PUT", Matcher::Any)
        .expect(0)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    probe.assert();
    workspace_name_probe.assert();
    put.assert();
    drop(root);
}

/// `--force` skips the already-published probe entirely and republishes, so no
/// `GET` is issued.
#[test]
fn recursive_publish_force_republishes_without_probing() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(&workspace, &[("project-1", public_pkg("project-1"))]);
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    let probe = server
        .mock("GET", Matcher::Any)
        .expect(0)
        .create();
    let put = server
        .mock("PUT", "/project-1")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--force")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    probe.assert();
    put.assert();
    drop(root);
}

/// `--report-summary` records every published package under `publishedPackages`
/// with the per-package summary shape (`name` / `version`).
#[test]
fn recursive_publish_report_summary_lists_the_published_packages() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("project-1")), ("project-2", public_pkg("project-2"))],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    server
        .mock("GET", Matcher::Any)
        .with_status(404)
        .create();
    server
        .mock("PUT", Matcher::Any)
        .with_status(200)
        .with_body("{}")
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--report-summary")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    let summary = workspace
        .join("pnpm-publish-summary.json")
        .pipe(fs::read_to_string)
        .expect("read pnpm-publish-summary.json");
    let value: Value = serde_json::from_str(&summary).expect("parse publish summary");
    let published = value["publishedPackages"].as_array().expect("publishedPackages is an array");
    assert_eq!(published.len(), 2, "both packages should be recorded");
    let mut names: Vec<&str> = published
        .iter()
        .map(|entry| entry["name"].as_str().expect("name"))
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["project-1", "project-2"]);
    assert_eq!(published[0]["version"], "1.0.0");

    drop(root);
}

/// `--json` prints the array of per-package summaries on stdout.
#[test]
fn recursive_publish_json_prints_the_published_array() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("project-1")), ("project-2", public_pkg("project-2"))],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    server
        .mock("GET", Matcher::Any)
        .with_status(404)
        .create();
    server
        .mock("PUT", Matcher::Any)
        .with_status(200)
        .with_body("{}")
        .create();

    let assert = clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--json")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    let stdout = assert.get_output().stdout.pipe_as_ref(String::from_utf8_lossy);
    assert!(
        stdout.contains(r#""id": "project-1@1.0.0""#)
            && stdout.contains(r#""id": "project-2@1.0.0""#),
        "--json must print both per-package summaries, got: {stdout}",
    );

    drop(root);
}

#[test]
fn recursive_publish_filter_uses_workspace_root_npmrc_registry() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("project-1")), ("project-2", public_pkg("project-2"))],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    let probe = server
        .mock("GET", "/project-1")
        .with_status(404)
        .expect(1)
        .create();
    let put = server
        .mock("PUT", "/project-1")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("--filter=project-1")
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    probe.assert();
    put.assert();
    drop(root);
}

#[test]
fn recursive_publish_uses_the_publish_config_scoped_registry() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut npmrc_scoped_registry = mockito::Server::new();
    let mut publish_registry = mockito::Server::new();
    write_workspace(
        &workspace,
        &[(
            "project-1",
            json!({
                "name": "@scope/project-1",
                "version": "1.0.0",
                "publishConfig": { "@scope:registry": format!("{}/", publish_registry.url()) },
            }),
        )],
    );
    fs::write(
        workspace.join(".npmrc"),
        format!("@scope:registry={}/\n", npmrc_scoped_registry.url()),
    )
    .expect("write .npmrc");

    let wrong_probe = npmrc_scoped_registry
        .mock("GET", Matcher::Any)
        .expect(0)
        .create();
    let wrong_put = npmrc_scoped_registry
        .mock("PUT", Matcher::Any)
        .expect(0)
        .create();
    let probe = publish_registry
        .mock("GET", Matcher::Any)
        .with_status(404)
        .expect(1)
        .create();
    let put = publish_registry
        .mock("PUT", "/@scope%2fproject-1")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    wrong_probe.assert();
    wrong_put.assert();
    probe.assert();
    put.assert();
    drop(root);
}

#[test]
fn recursive_publish_resolves_workspace_protocol_without_node_modules() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[
            ("project-1", json!({ "name": "project-1", "version": "1.0.0" })),
            (
                "project-2",
                json!({
                    "name": "project-2",
                    "version": "1.0.0",
                    "dependencies": {
                        "project-1": "workspace:^",
                    },
                }),
            ),
        ],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    let _probe1 = server
        .mock("GET", "/project-1")
        .with_status(404)
        .create();
    let put1 = server
        .mock("PUT", "/project-1")
        .with_status(200)
        .with_body("{}")
        .create();
    let _probe2 = server
        .mock("GET", "/project-2")
        .with_status(404)
        .create();
    let put2 = server
        .mock("PUT", "/project-2")
        .match_body(Matcher::Regex(r#""project-1":\s*"\^1\.0\.0""#.to_string()))
        .with_status(200)
        .with_body("{}")
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    put1.assert();
    put2.assert();
    drop(root);
}

mod eligibility;
mod new_version;
mod wait;
