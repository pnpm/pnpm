//! Single-package `pnpm publish` integration tests: drive the real binary
//! against a `mockito` registry. The pnpr `TestRegistry` runs in proxy mode and
//! rejects path-less publishes ("routes to an upstream registry"), so a mocked
//! `PUT` is the portable harness here; it exercises the whole
//! pack → build-document → `PUT /:pkg` path, mirroring pnpm's
//! `test/publish/publish.ts` scenarios that don't need OIDC / provenance / OTP.
//!
//! The harness clears ambient CI credentials. OIDC tests supply their own mock endpoints.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use mockito::Matcher;
use pnpm_testing_utils_registry::command_env::CommandTestExt;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
    process::Command,
};

fn pacquet(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .without_env("GITHUB_ACTIONS")
        .without_env("GITLAB_CI")
        .without_env("NPM_ID_TOKEN")
        .without_env("ACTIONS_ID_TOKEN_REQUEST_TOKEN")
        .without_env("ACTIONS_ID_TOKEN_REQUEST_URL")
        // These tests turn on publish settings a developer may also have set
        // globally, so pin every layer below `pnpm-workspace.yaml` to nothing.
        // `XDG_CONFIG_HOME` points at the workspace, which has no `pnpm/`
        // subdirectory to read a global `config.yaml` from.
        .with_env("XDG_CONFIG_HOME", workspace)
        .without_ambient_pnpm_config()
}

/// Run `pnpm publish --no-git-checks` in `workspace` with `args` appended.
fn publish(workspace: &Path, args: &[&str]) -> std::process::Output {
    pacquet(workspace)
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .with_args(args)
        .output()
        .expect("spawn pacquet publish")
}

fn write_project(dir: &Path, registry: &str, manifest: &Value) {
    fs::write(dir.join(".npmrc"), format!("registry={registry}\n")).expect("write .npmrc");
    fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
}

fn assert_success(output: &std::process::Output) {
    assert!(
        output.status.success(),
        "publish must succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn publish_puts_the_package_document_with_dist_tag_and_attachment() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-pkg", "version": "1.0.0" }),
    );

    let mock = server
        .mock("PUT", "/test-publish-pkg")
        .match_body(Matcher::AllOf(vec![
            Matcher::PartialJsonString(
                r#"{"name":"test-publish-pkg","dist-tags":{"latest":"1.0.0"}}"#.to_owned(),
            ),
            // The tarball rides along base64-encoded under `_attachments`.
            Matcher::PartialJsonString(
                r#"{"_attachments":{"test-publish-pkg-1.0.0.tgz":{"content_type":"application/octet-stream"}}}"#
                    .to_owned(),
            ),
        ]))
        .with_status(200)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &[]));
    mock.assert();
}

#[test]
fn skipped_oidc_is_only_reported_at_debug_level() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let registry = server.url();
    write_project(dir.path(), &registry, &json!({ "name": "pkg", "version": "1.0.0" }));
    let auth_file = tempfile::NamedTempFile::new().unwrap();
    let host = registry.strip_prefix("http:").unwrap();
    fs::write(auth_file.path(), format!("{host}/:_authToken=configured-token\n")).unwrap();
    let identity = server
        .mock("GET", "/identity")
        .match_query(Matcher::Any)
        .with_body(r#"{"value":"identity-token"}"#)
        .expect(2)
        .create();
    let exchange = server
        .mock("POST", "/-/npm/v1/oidc/token/exchange/package/pkg")
        .with_status(404)
        .expect(2)
        .create();
    let upload = server
        .mock("PUT", "/pkg")
        .match_header("authorization", "Bearer configured-token")
        .with_status(201)
        .expect(4)
        .create();

    for level in ["info", "debug"] {
        for has_permissions in [false, true] {
            let mut command = pacquet(dir.path())
                .with_arg("--npmrc-auth-file")
                .with_arg(auth_file.path())
                .with_arg(format!("--loglevel={level}"))
                .with_args(["publish", "--no-git-checks"])
                .with_env("GITHUB_ACTIONS", "true");
            let code = if has_permissions {
                command = command
                    .with_env("ACTIONS_ID_TOKEN_REQUEST_URL", format!("{registry}/identity"))
                    .with_env("ACTIONS_ID_TOKEN_REQUEST_TOKEN", "request-token");
                "ERR_PNPM_AUTH_TOKEN_EXCHANGE"
            } else {
                "ERR_PNPM_ID_TOKEN_GITHUB_WORKFLOW_INCORRECT_PERMISSIONS"
            };
            let output = command.output().unwrap();
            assert_success(&output);
            let log = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
            assert_eq!(log.contains(&format!("Skipped OIDC: {code}")), level == "debug", "{log}");
        }
    }
    identity.assert();
    exchange.assert();
    upload.assert();
}

#[test]
fn publish_sends_the_readme_to_the_registry_as_metadata() {
    for filename in ["README.md", "README", "readme.markdown"] {
        let dir = tempfile::tempdir().expect("workspace");
        let mut server = mockito::Server::new();
        let registry = format!("{}/", server.url());
        write_project(
            dir.path(),
            &registry,
            &json!({ "name": "test-publish-readme", "version": "1.0.0" }),
        );
        fs::write(dir.path().join(filename), "# Hello").expect("write README");

        // The readme rides the version metadata even though `embed-readme` defaults to false.
        let mock = server
            .mock("PUT", "/test-publish-readme")
            .match_body(Matcher::PartialJsonString(
                r##"{"versions":{"1.0.0":{"readme":"# Hello"}}}"##.to_owned(),
            ))
            .with_status(200)
            .with_body(r#"{"ok":true}"#)
            .expect(1)
            .create();

        assert_success(&publish(dir.path(), &[]));
        mock.assert();
    }
}

#[test]
fn dry_run_uploads_nothing() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({
            "name": "test-publish-dry",
            "version": "1.0.0",
            "devDependencies": { "is-odd": "catalog:" },
        }),
    );
    fs::write(
        dir.path().join(".pnpmfile.cjs"),
        "module.exports = { hooks: { updateConfig: config => ({ ...config, catalogs: { default: { 'is-odd': '3.0.1' } } }) } }",
    )
    .expect("write .pnpmfile.cjs");

    // Any PUT during a dry run is a failure: the mock expects zero hits.
    let mock = server
        .mock("PUT", Matcher::Any)
        .expect(0)
        .create();

    let output = publish(dir.path(), &["--dry-run"]);
    assert_success(&output);
    // The dry-run notice rides the `pnpm` reporter channel, which shares stdout.
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(combined.contains("dry run"), "a dry run should announce itself; output: {combined}");
    mock.assert();
}

#[test]
fn publish_config_registry_overrides_the_default() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut default_registry = mockito::Server::new();
    let mut publish_registry = mockito::Server::new();
    write_project(
        dir.path(),
        &format!("{}/", default_registry.url()),
        &json!({
            "name": "test-publish-override",
            "version": "1.0.0",
            "publishConfig": { "registry": format!("{}/", publish_registry.url()) },
        }),
    );

    let default_mock = default_registry
        .mock("PUT", Matcher::Any)
        .expect(0)
        .create();
    let publish_mock = publish_registry
        .mock("PUT", "/test-publish-override")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &[]));
    default_mock.assert();
    publish_mock.assert();
}

#[test]
fn publish_config_scoped_registry_overrides_the_npmrc_scoped_registry() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut default_registry = mockito::Server::new();
    let mut npmrc_scoped_registry = mockito::Server::new();
    let mut unscoped_publish_registry = mockito::Server::new();
    let mut publish_registry = mockito::Server::new();
    fs::write(
        dir.path().join(".npmrc"),
        format!(
            "registry={}/\n@scope:registry={}/\n//{}/:_authToken=t\n",
            default_registry.url(),
            npmrc_scoped_registry.url(),
            publish_registry.host_with_port(),
        ),
    )
    .expect("write .npmrc");
    let manifest = json!({
        "name": "@scope/pkg",
        "version": "1.0.0",
        "publishConfig": {
            "registry": format!("{}/", unscoped_publish_registry.url()),
            "@other:registry": format!("{}/", default_registry.url()),
            "@scope:registry": format!("{}/", publish_registry.url()),
        },
    });
    fs::write(dir.path().join("package.json"), manifest.to_string()).expect("write package.json");

    let unexpected =
        [&mut default_registry, &mut npmrc_scoped_registry, &mut unscoped_publish_registry].map(
            |server| {
                server
                    .mock("PUT", Matcher::Any)
                    .expect(0)
                    .create()
            },
        );
    let publish_mock = publish_registry
        .mock("PUT", "/@scope%2fpkg")
        .match_header("authorization", "Bearer t")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &[]));
    for mock in unexpected {
        mock.assert();
    }
    publish_mock.assert();
}

#[test]
fn tag_flag_registers_the_version_under_that_dist_tag() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-tag", "version": "2.3.4" }),
    );

    let mock = server
        .mock("PUT", "/test-publish-tag")
        .match_body(Matcher::PartialJsonString(r#"{"dist-tags":{"next":"2.3.4"}}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &["--tag", "next"]));
    mock.assert();
}

#[test]
fn workspace_yaml_supplies_the_dist_tag_and_access() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "@scope/from-yaml", "version": "2.3.4" }),
    );
    fs::write(dir.path().join("pnpm-workspace.yaml"), "tag: next\naccess: restricted\n")
        .expect("write pnpm-workspace.yaml");

    let mock = server
        .mock("PUT", "/@scope%2ffrom-yaml")
        .match_body(Matcher::AllOf(vec![
            Matcher::PartialJsonString(r#"{"dist-tags":{"next":"2.3.4"}}"#.to_owned()),
            Matcher::PartialJsonString(r#"{"access":"restricted"}"#.to_owned()),
        ]))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &[]));
    mock.assert();
}

#[test]
fn the_tag_flag_outranks_the_workspace_yaml_tag() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-tag-flag", "version": "1.2.3" }),
    );
    fs::write(dir.path().join("pnpm-workspace.yaml"), "tag: from-yaml\n")
        .expect("write pnpm-workspace.yaml");

    let mock = server
        .mock("PUT", "/test-publish-tag-flag")
        .match_body(Matcher::PartialJsonString(r#"{"dist-tags":{"from-flag":"1.2.3"}}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &["--tag", "from-flag"]));
    mock.assert();
}

#[test]
fn pnpm_config_tag_env_var_outranks_the_workspace_yaml_tag() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-tag-env", "version": "1.2.3" }),
    );
    fs::write(dir.path().join("pnpm-workspace.yaml"), "tag: from-yaml\n")
        .expect("write pnpm-workspace.yaml");

    let mock = server
        .mock("PUT", "/test-publish-tag-env")
        .match_body(Matcher::PartialJsonString(r#"{"dist-tags":{"from-env":"1.2.3"}}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    let output = pacquet(dir.path())
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .with_env("PNPM_CONFIG_TAG", "from-env")
        .output()
        .expect("spawn pacquet publish");
    assert_success(&output);
    mock.assert();
}

/// The manifest's `publishConfig.access` is the fallback for an *unset*
/// access level, so a configured one has to win over it.
#[test]
fn the_configured_access_outranks_publish_config_access() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({
            "name": "@scope/access-precedence",
            "version": "1.0.0",
            "publishConfig": { "access": "public" },
        }),
    );
    fs::write(dir.path().join("pnpm-workspace.yaml"), "access: restricted\n")
        .expect("write pnpm-workspace.yaml");

    let mock = server
        .mock("PUT", "/@scope%2faccess-precedence")
        .match_body(Matcher::PartialJsonString(r#"{"access":"restricted"}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &[]));
    mock.assert();
}

/// `--config.<key>=<value>` is applied after the whole config chain, so it has
/// to beat both `pnpm-workspace.yaml` and `PNPM_CONFIG_*`.
#[test]
fn the_config_override_outranks_the_workspace_yaml_and_the_env_var() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-config-override", "version": "1.2.3" }),
    );
    fs::write(dir.path().join("pnpm-workspace.yaml"), "tag: from-yaml\n")
        .expect("write pnpm-workspace.yaml");

    let mock = server
        .mock("PUT", "/test-publish-config-override")
        .match_body(Matcher::PartialJsonString(r#"{"dist-tags":{"from-cli":"1.2.3"}}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    let output = pacquet(dir.path())
        .with_arg("--config.tag=from-cli")
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .with_env("PNPM_CONFIG_TAG", "from-env")
        .output()
        .expect("spawn pacquet publish");
    assert_success(&output);
    mock.assert();
}

/// The OTP rides on the first `PUT` rather than waiting for a 2FA challenge,
/// so whichever channel supplies it is observable as a header. A one-time
/// password is not a file setting: `pnpm-workspace.yaml` supplies nothing,
/// `PNPM_CONFIG_OTP` supplies the header.
#[test]
fn the_otp_comes_from_the_environment_and_never_from_the_workspace_yaml() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-otp", "version": "1.0.0" }),
    );
    fs::write(dir.path().join("pnpm-workspace.yaml"), "otp: '135791'\n")
        .expect("write pnpm-workspace.yaml");

    let from_yaml = server
        .mock("PUT", "/test-publish-otp")
        .match_header("npm-otp", "135791")
        .expect(0)
        .create();
    let without_otp = server
        .mock("PUT", "/test-publish-otp")
        .match_header("npm-otp", Matcher::Missing)
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &[]));
    from_yaml.assert();
    without_otp.assert();

    let from_env = server
        .mock("PUT", "/test-publish-otp")
        .match_header("npm-otp", "246810")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    let output = pacquet(dir.path())
        .with_arg("publish")
        .with_arg("--no-git-checks")
        .with_env("PNPM_CONFIG_OTP", "246810")
        .output()
        .expect("spawn pacquet publish");
    assert_success(&output);
    from_env.assert();
}

#[test]
fn scoped_package_publishes_to_the_slash_escaped_path() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(dir.path(), &registry, &json!({ "name": "@scope/pkg", "version": "1.0.0" }));

    // npm publishes a scoped package to the `%2f`-escaped path.
    let mock = server
        .mock("PUT", "/@scope%2fpkg")
        .match_body(Matcher::PartialJsonString(r#"{"access":"public"}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &["--access", "public"]));
    mock.assert();
}

#[test]
fn publish_from_a_prebuilt_tarball() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-tgz", "version": "1.0.0" }),
    );

    let pack = pacquet(dir.path())
        .with_arg("pack")
        .output()
        .expect("spawn pacquet pack");
    assert!(pack.status.success(), "pack stderr: {}", String::from_utf8_lossy(&pack.stderr));
    let tarball = "test-publish-tgz-1.0.0.tgz";
    assert!(dir.path().join(tarball).exists(), "pack should write {tarball}");

    let mock = server
        .mock("PUT", "/test-publish-tgz")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &[tarball]));
    mock.assert();
}

#[test]
fn publish_a_directory_argument_publishes_that_package() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    fs::write(dir.path().join(".npmrc"), format!("registry={registry}\n")).expect("write .npmrc");
    let package_dir = dir.path().join("subpkg");
    fs::create_dir(&package_dir).expect("create package dir");
    fs::write(
        package_dir.join("package.json"),
        json!({ "name": "test-publish-subdir", "version": "1.0.0" }).to_string(),
    )
    .expect("write package.json");

    let mock = server
        .mock("PUT", "/test-publish-subdir")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &["subpkg"]));
    mock.assert();
}

/// A registry that rejects the `PUT` with a 5xx makes `pnpm publish` fail
/// with the failed-to-publish error, the response completed, so this is not a
/// transport error.
#[test]
fn errors_when_the_registry_rejects_the_publish() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-rejected", "version": "1.0.0" }),
    );
    server
        .mock("PUT", "/test-publish-rejected")
        .with_status(500)
        .with_body("boom")
        .create();

    let output = publish(dir.path(), &[]);
    assert!(!output.status.success(), "a 5xx registry response must fail the publish");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("test-publish-rejected"),
        "the failure should name the package; stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn errors_when_publishing_a_nonexistent_tarball() {
    let dir = tempfile::tempdir().expect("workspace");
    let registry = "https://registry.example/";
    fs::write(dir.path().join(".npmrc"), format!("registry={registry}\n")).expect("write .npmrc");

    let output = publish(dir.path(), &["does-not-exist.tgz"]);
    assert!(!output.status.success(), "publishing a missing tarball must fail");
}

#[test]
fn json_flag_prints_the_per_package_summary() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-json", "version": "1.0.0" }),
    );
    server
        .mock("PUT", "/test-publish-json")
        .with_status(200)
        .with_body("{}")
        .create();

    let output = publish(dir.path(), &["--json"]);
    assert_success(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(r#""id": "test-publish-json@1.0.0""#),
        "--json must print the per-package summary; stdout: {stdout}",
    );
}

#[test]
fn json_flag_suppresses_explicit_reporter_output() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-json-reporter", "version": "1.0.0" }),
    );
    server
        .mock("PUT", "/test-publish-json-reporter")
        .with_status(200)
        .with_body("{}")
        .create();

    let output = publish(dir.path(), &["--json", "--reporter=ndjson"]);
    assert_success(&output);
    assert!(
        output.stderr.is_empty(),
        "--json must suppress explicit reporter output; stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|error| {
            panic!(
                "stdout is one JSON value: {error}; stdout: {stdout}; stderr: {}",
                String::from_utf8_lossy(&output.stderr),
            )
        });
    assert_eq!(parsed["id"], "test-publish-json-reporter@1.0.0");
}

#[test]
fn json_flag_prints_errors_to_stdout() {
    let dir = tempfile::tempdir().expect("workspace");
    write_project(
        dir.path(),
        "https://registry.example/",
        &json!({ "name": "test-publish-no-version" }),
    );

    let output = publish(dir.path(), &["--dry-run", "--json"]);
    assert!(!output.status.success(), "publish without a version must fail");
    assert!(
        output.stderr.is_empty(),
        "--json errors must not be rendered to stderr; stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str::<Value>(&stdout)
        .unwrap_or_else(|error| {
            panic!(
                "stdout is a JSON error envelope: {error}; stdout: {stdout}; stderr: {}",
                String::from_utf8_lossy(&output.stderr),
            )
        });
    assert_eq!(
        stdout,
        "{\n  \"error\": {\n    \"code\": \"ERR_PNPM_PACKAGE_VERSION_NOT_FOUND\",\n    \"message\": \"Package version is not defined in the package.json.\"\n  }\n}\n",
    );
}

#[test]
fn json_flag_preserves_webauth_urls_on_noninteractive_otp_errors() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-otp-json", "version": "1.0.0" }),
    );
    let mock = server
        .mock("PUT", "/test-publish-otp-json")
        .with_status(401)
        .with_body(
            json!({
                "error": "one-time pass required",
                "authUrl": "https://auth.example/login?token=abc",
                "doneUrl": "https://auth.example/done?token=abc",
            })
            .to_string(),
        )
        .expect(1)
        .create();

    let output = publish(dir.path(), &["--json"]);
    assert!(!output.status.success(), "publish requiring OTP must fail without a TTY");
    assert!(
        output.stderr.is_empty(),
        "--json errors must not be rendered to stderr; stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|error| {
            panic!(
                "stdout is a JSON error envelope: {error}; stdout: {stdout}; stderr: {}",
                String::from_utf8_lossy(&output.stderr),
            )
        });
    assert_eq!(parsed["error"]["code"], "ERR_PNPM_OTP_NON_INTERACTIVE");
    assert_eq!(
        parsed["error"]["message"],
        "The registry requires additional authentication, but pnpm is not running in an interactive terminal",
    );
    assert_eq!(parsed["error"]["authUrl"], "https://auth.example/login?token=abc");
    assert_eq!(parsed["error"]["doneUrl"], "https://auth.example/done?token=abc");
    mock.assert();
}

/// `prepublishOnly` runs through `sh -c` before packing, so a script that writes
/// a file leaves it in the package dir; the publish `PUT` still happens.
#[cfg(unix)]
#[test]
fn runs_the_publish_lifecycle_scripts() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({
            "name": "test-publish-scripts",
            "version": "1.0.0",
            "scripts": { "prepublishOnly": "echo ok > prepublish-ran.txt" },
        }),
    );
    let mock = server
        .mock("PUT", "/test-publish-scripts")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &[]));
    assert!(
        dir.path()
            .join("prepublish-ran.txt")
            .exists(),
        "prepublishOnly should have run and written its marker",
    );
    mock.assert();
}

/// `--ignore-scripts` suppresses the publish-lifecycle scripts, but the publish
/// `PUT` still happens.
#[cfg(unix)]
#[test]
fn ignore_scripts_skips_the_publish_lifecycle_scripts() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({
            "name": "test-publish-noscripts",
            "version": "1.0.0",
            "scripts": { "prepublishOnly": "echo ok > prepublish-ran.txt" },
        }),
    );
    let mock = server
        .mock("PUT", "/test-publish-noscripts")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &["--ignore-scripts"]));
    assert!(
        !dir.path()
            .join("prepublish-ran.txt")
            .exists(),
        "prepublishOnly must not run under --ignore-scripts",
    );
    mock.assert();
}

/// A positional package path is resolved against the command directory
/// before the pack reads it. Left relative, it cannot be related to the
/// absolute workspace directory, and a `file:` / `link:` catalog entry
/// re-anchored against it would fall back to this machine's absolute
/// path and ship inside the published manifest.
#[test]
fn publishing_a_nested_project_by_relative_path_keeps_catalog_entries_relative() {
    let workspace = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let project_dir = workspace.path().join("projects/nested/bar");
    fs::create_dir_all(&project_dir).expect("create the project directory");
    fs::write(workspace.path().join(".npmrc"), format!("registry={}/\n", server.url()))
        .expect("write .npmrc");
    fs::write(
        workspace.path().join("pnpm-workspace.yaml"),
        "packages:\n  - projects/*/*\ncatalog:\n  \
         pkg-from-tarball: file:./tarballs/pkg-from-tarball-1.0.0.tgz\n  \
         local-lib: link:./libs/local-lib\n",
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(
        project_dir.join("package.json"),
        json!({
            "name": "test-publish-nested",
            "version": "1.0.0",
            "dependencies": { "pkg-from-tarball": "catalog:", "local-lib": "catalog:" },
        })
        .to_string(),
    )
    .expect("write package.json");

    let mock = server
        .mock("PUT", "/test-publish-nested")
        .match_body(Matcher::PartialJsonString(
            r#"{"versions":{"1.0.0":{"dependencies":{
                "pkg-from-tarball":"file:../../../tarballs/pkg-from-tarball-1.0.0.tgz",
                "local-lib":"link:../../../libs/local-lib"}}}}"#
                .to_owned(),
        ))
        .with_status(200)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();

    assert_success(&publish(workspace.path(), &["./projects/nested/bar"]));
    mock.assert();
}

#[test]
fn detached_tag_publish_in_ci_preserves_git_checks() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    write_project(
        dir.path(),
        &format!("{}/", server.url()),
        &json!({
            "name": "test-detached-publish", "version": "1.0.0",
        }),
    );
    pnpm_testing_utils_registry::git_repo::init_isolated_repo(dir.path());
    for args in [
        vec!["add", "."],
        vec!["commit", "-m", "init"],
        vec!["tag", "-a", "v1.0.0", "-m", "release", "--no-sign"],
        vec!["checkout", "v1.0.0"],
    ] {
        Command::new("git")
            .with_current_dir(dir.path())
            .with_args(args)
            .assert()
            .success();
    }

    let rejected = pacquet(dir.path())
        .with_env("CI", "false")
        .with_env("PNPM_CONFIG_CI", "false")
        .with_args(["publish", "--dry-run"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&rejected.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_GIT_UNKNOWN_BRANCH"), "stderr: {stderr}");

    let uploaded = server
        .mock("PUT", "/test-detached-publish")
        .match_body(Matcher::PartialJson(json!({"dist-tags": {"latest": "1.0.0"}})))
        .with_status(200)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();
    pacquet(dir.path())
        .with_env("CI", "true")
        .without_env("PNPM_CONFIG_CI")
        .with_args(["publish", "--publish-branch", "release"])
        .assert()
        .success();
    uploaded.assert();

    fs::write(dir.path().join("LICENSE"), "uncommitted").unwrap();
    let rejected = pacquet(dir.path())
        .with_env("CI", "true")
        .without_env("PNPM_CONFIG_CI")
        .with_args(["publish", "--dry-run"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&rejected.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_GIT_UNCLEAN"), "stderr: {stderr}");
}

#[test]
fn publish_branch_setting_allows_publishing_from_that_branch() {
    let dir = tempfile::tempdir().unwrap();
    write_project(
        dir.path(),
        "http://127.0.0.1:1/",
        &json!({
            "name": "test-publish-branch-setting", "version": "1.0.0",
        }),
    );
    fs::write(dir.path().join("pnpm-workspace.yaml"), "publishBranch: production\n").unwrap();
    pnpm_testing_utils_registry::git_repo::init_isolated_repo(dir.path());
    for args in
        [vec!["add", "."], vec!["commit", "-m", "init"], vec!["checkout", "-b", "production"]]
    {
        Command::new("git")
            .with_current_dir(dir.path())
            .with_args(args)
            .assert()
            .success();
    }

    pacquet(dir.path())
        .with_args(["publish", "--dry-run"])
        .assert()
        .success();

    let rejected = pacquet(dir.path())
        .with_args(["publish", "--dry-run", "--publish-branch", "release"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&rejected.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_GIT_NOT_CORRECT_BRANCH"), "stderr: {stderr}");
}

#[cfg(unix)]
#[test]
fn publish_rejects_refused_head_metadata_in_ci() {
    let dir = tempfile::tempdir().unwrap();
    write_project(
        dir.path(),
        "http://127.0.0.1:1/",
        &json!({
            "name": "test-refused-head", "version": "1.0.0",
        }),
    );
    pnpm_testing_utils_registry::git_repo::init_isolated_repo(dir.path());
    for args in [vec!["add", "."], vec!["commit", "-m", "init"], vec!["checkout", "-b", "blocked"]]
    {
        Command::new("git")
            .with_current_dir(dir.path())
            .with_args(args)
            .assert()
            .success();
    }
    let git_dir = dir.path().join(".git");
    fs::remove_file(git_dir.join("HEAD")).unwrap();
    std::os::unix::fs::symlink("refs/heads/blocked", git_dir.join("HEAD")).unwrap();

    let rejected = pacquet(dir.path())
        .with_env("CI", "true")
        .without_env("PNPM_CONFIG_CI")
        .with_args(["publish", "--dry-run"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&rejected.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_GIT_UNKNOWN_BRANCH"), "stderr: {stderr}");
}

#[test]
fn workspace_npmrc_registry_is_effective_for_package_publish() {
    let workspace = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let project_dir = workspace.path().join("packages/pkg-a");
    fs::create_dir_all(&project_dir).expect("create project directory");
    fs::write(workspace.path().join(".npmrc"), format!("registry={}/\n", server.url()))
        .expect("write .npmrc");
    fs::write(workspace.path().join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(
        project_dir.join("package.json"),
        json!({
            "name": "test-publish-workspace-pkg",
            "version": "1.0.0",
        })
        .to_string(),
    )
    .expect("write package.json");

    let mock = server
        .mock("PUT", "/test-publish-workspace-pkg")
        .match_body(Matcher::PartialJsonString(
            r#"{"name":"test-publish-workspace-pkg","dist-tags":{"latest":"1.0.0"}}"#.to_owned(),
        ))
        .with_status(200)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();

    assert_success(&publish(&project_dir, &[]));
    mock.assert();
}

#[test]
fn new_version_flag_sets_the_manifest_version_and_publishes_it() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-new-version", "version": "1.0.0" }),
    );

    let mock = server
        .mock("PUT", "/test-publish-new-version")
        .match_body(Matcher::AllOf(vec![
            Matcher::PartialJsonString(
                r#"{"versions":{"2.0.0-alpha.1":{"version":"2.0.0-alpha.1"}}}"#.to_owned(),
            ),
            Matcher::PartialJsonString(r#"{"dist-tags":{"alpha":"2.0.0-alpha.1"}}"#.to_owned()),
        ]))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &["--new-version", "2.0.0-alpha.1", "--tag", "alpha"]));
    mock.assert();

    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("package.json")).expect("read"))
            .expect("parse package.json");
    assert_eq!(manifest["version"], "2.0.0-alpha.1", "--new-version must update package.json");
    assert_eq!(manifest["name"], "test-publish-new-version");
}

/// The version write is part of what `publish --new-version` does; `--dry-run`
/// only suppresses the upload.
#[test]
fn new_version_with_dry_run_updates_the_manifest_but_uploads_nothing() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-new-version-dry", "version": "1.0.0" }),
    );
    let mock = server
        .mock("PUT", Matcher::Any)
        .expect(0)
        .create();

    assert_success(&publish(dir.path(), &["--dry-run", "--new-version", "2.0.0"]));
    mock.assert();

    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("package.json")).expect("read"))
            .expect("parse package.json");
    assert_eq!(manifest["version"], "2.0.0");
}

#[test]
fn new_version_flag_rejects_an_invalid_version() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({ "name": "test-publish-bad-version", "version": "1.0.0" }),
    );
    let mock = server
        .mock("PUT", Matcher::Any)
        .expect(0)
        .create();

    let output = publish(dir.path(), &["--new-version", "not-a-version"]);
    assert!(!output.status.success(), "an invalid --new-version must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_INVALID_VERSION_BUMP"), "stderr: {stderr}");
    mock.assert();

    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("package.json")).expect("read"))
            .expect("parse package.json");
    assert_eq!(manifest["version"], "1.0.0", "a rejected run must not touch package.json");
}

#[test]
fn new_version_flag_rejects_a_tarball_argument() {
    let dir = tempfile::tempdir().expect("workspace");
    let registry = "https://registry.example/";
    fs::write(dir.path().join(".npmrc"), format!("registry={registry}\n")).expect("write .npmrc");
    fs::write(dir.path().join("package.json"), r#"{"name":"pkg","version":"1.0.0"}"#)
        .expect("write package.json");

    let output = publish(dir.path(), &["pkg-1.0.0.tgz", "--new-version", "2.0.0"]);
    assert!(!output.status.success(), "--new-version with a tarball must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_NEW_VERSION_WITH_TARBALL"), "stderr: {stderr}");
}

/// `--new-version` bumps only the published package: an unbumped workspace
/// dependency keeps the installed-copy-first resolution a plain publish
/// uses, even when the workspace source manifest disagrees with what
/// `node_modules` holds.
#[test]
fn publish_new_version_keeps_installed_workspace_dep_versions() {
    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());

    // A workspace of two: the package being published, and the dependency
    // it consumes over the workspace protocol.
    fs::write(dir.path().join("pnpm-workspace.yaml"), "packages:\n  - pkg\n  - dep\n")
        .expect("write pnpm-workspace.yaml");
    // A workspace reads its registry from the root .npmrc, not the
    // publishing project's.
    fs::write(dir.path().join(".npmrc"), format!("registry={registry}\n"))
        .expect("write the workspace .npmrc");
    fs::create_dir_all(dir.path().join("dep")).expect("create the dep dir");
    fs::create_dir_all(dir.path().join("pkg")).expect("create the pkg dir");
    write_project(
        &dir.path().join("dep"),
        &registry,
        &json!({ "name": "dep", "version": "2.0.0" }),
    );
    write_project(
        &dir.path().join("pkg"),
        &registry,
        &json!({
            "name": "test-publish-ws-pkg",
            "version": "1.0.0",
            "dependencies": { "dep": "workspace:*" },
        }),
    );
    // The installed copy predates the dependency's source manifest.
    let installed = dir.path().join("pkg/node_modules/dep");
    fs::create_dir_all(&installed).expect("create the installed copy");
    fs::write(installed.join("package.json"), r#"{"name":"dep","version":"1.0.0"}"#)
        .expect("write the stale installed manifest");

    let mock = server
        .mock("PUT", "/test-publish-ws-pkg")
        .match_body(Matcher::PartialJsonString(
            r#"{"versions":{"3.0.0":{"dependencies":{"dep":"1.0.0"}}}}"#.to_owned(),
        ))
        .with_status(200)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();

    let pkg = dir.path().join("pkg");
    assert_success(&publish(&pkg, &["--new-version", "3.0.0"]));
    mock.assert();
}

#[test]
fn publish_emits_packument_only_git_head() {
    use base64::Engine as _;
    use flate2::read::GzDecoder;
    use std::io::Read as _;
    use tar::Archive;

    let dir = tempfile::tempdir().expect("workspace");
    let mut server = mockito::Server::new();
    let registry = format!("{}/", server.url());
    write_project(
        dir.path(),
        &registry,
        &json!({
            "name": "test-publish-githead",
            "version": "1.0.0",
        }),
    );
    pnpm_testing_utils_registry::git_repo::init_isolated_repo(dir.path());
    for args in [vec!["add", "."], vec!["commit", "-m", "init"]] {
        Command::new("git")
            .with_current_dir(dir.path())
            .with_args(args)
            .assert()
            .success();
    }
    let head = String::from_utf8(
        Command::new("git")
            .with_current_dir(dir.path())
            .with_args(["rev-parse", "HEAD"])
            .output()
            .expect("rev-parse HEAD")
            .stdout,
    )
    .expect("utf8 sha")
    .trim()
    .to_owned();

    let captured = std::sync::Arc::new(std::sync::Mutex::new(None::<Value>));
    let captured_ref = std::sync::Arc::clone(&captured);
    let mock = server
        .mock("PUT", "/test-publish-githead")
        .match_request(move |request| {
            let body: Value = serde_json::from_slice(request.body().expect("body")).expect("json");
            *captured_ref.lock().unwrap() = Some(body);
            true
        })
        .with_status(200)
        .with_body(r#"{"ok":true}"#)
        .expect(1)
        .create();

    assert_success(&publish(dir.path(), &[]));
    mock.assert();

    let doc = captured
        .lock()
        .unwrap()
        .take()
        .expect("captured publish body");
    assert!(doc.get("gitHead").is_none());
    let version = &doc["versions"]["1.0.0"];
    assert_eq!(version["gitHead"], head);

    let encoded_tgz = doc["_attachments"]["test-publish-githead-1.0.0.tgz"]["data"]
        .as_str()
        .expect("tarball base64");
    let tgz_bytes =
        base64::engine::general_purpose::STANDARD.decode(encoded_tgz).expect("decode tarball");
    let mut archive = Archive::new(GzDecoder::new(tgz_bytes.as_slice()));
    let mut packed_manifest = None;
    for entry in archive.entries().expect("tar entries") {
        let mut entry = entry.expect("entry");
        if entry.path().expect("path").as_os_str() == "package/package.json" {
            let mut text = String::new();
            entry.read_to_string(&mut text).expect("read package.json");
            packed_manifest = Some(serde_json::from_str::<Value>(&text).expect("parse manifest"));
            break;
        }
    }
    let packed_manifest = packed_manifest.expect("tarball has package/package.json");
    assert!(packed_manifest.get("gitHead").is_none(), "tarball must not include gitHead");
}

mod dir_flag;
mod publish_directory;
mod wait;
