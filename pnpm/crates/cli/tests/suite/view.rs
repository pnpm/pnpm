//! `pacquet view` (aliases `info`, `show`, `v`) prints package metadata
//! from the registry: a formatted summary, a JSON dump (`--json`), or
//! selected fields.
//!
//! The registry is a `mockito` server the spawned `pacquet` connects to over
//! loopback, so each test serves a crafted packument and asserts on the exact
//! rendered output. An empty `--npmrc-auth-file` replaces the developer's real
//! `~/.npmrc` so a token or `registry=` already on the machine can't influence
//! the test. Output is captured through a pipe, so `supports-color` is off and
//! the assertions match plain (un-colored) text, the CLI omits styling when
//! stdout is not a TTY.

use crate::_utils::{
    init_registry_workspace,
    pacquet_in,
};
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::Value;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};

/// An empty user-level `.npmrc`, returned for `--npmrc-auth-file`, so the
/// developer's real `~/.npmrc` cannot leak a registry or token into the test.
fn empty_auth_file(root: &Path) -> PathBuf {
    let auth_file = root.join("auth-npmrc");
    fs::write(&auth_file, "").expect("write empty auth .npmrc");
    auth_file
}

fn run_view(workspace: &Path, auth_file: &Path, args: &[&str]) -> std::process::Output {
    pacquet_in(workspace)
        .with_arg("--npmrc-auth-file")
        .with_arg(auth_file)
        .with_arg("view")
        .with_args(args.iter().copied())
        .output()
        .expect("spawn pacquet view")
}

fn stdout_of(output: &std::process::Output) -> String {
    assert!(
        output.status.success(),
        "view must succeed (stderr: {})",
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A full-metadata packument for `is-negative` with two live versions, a
/// licence, description, maintainer, dist block, and per-version publish
/// times, enough to exercise every summary section.
fn is_negative_body() -> String {
    serde_json::json!({
        "name": "is-negative",
        "dist-tags": { "latest": "2.1.0" },
        "versions": {
            "1.0.0": {
                "name": "is-negative",
                "version": "1.0.0",
                "license": "MIT",
                "description": "Check if a number is negative",
                "homepage": "https://github.com/kevva/is-negative#readme",
                "maintainers": [{ "name": "kevva", "email": "kevva@example.com" }],
                "dist": {
                    "shasum": "1d06e1c0aa697471e487f3f32c39ba8a6b485e1e",
                    "tarball": "https://registry.npmjs.org/is-negative/-/is-negative-1.0.0.tgz",
                    "integrity": "sha512-1negative1.0.0integrityplaceholdervaluexxxxxxxxxxxxxxxxxx==",
                    "unpackedSize": 1234
                }
            },
            "2.1.0": {
                "name": "is-negative",
                "version": "2.1.0",
                "license": "MIT",
                "description": "Check if a number is negative",
                "maintainers": [{ "name": "kevva", "email": "kevva@example.com" }],
                "dist": {
                    "shasum": "2c3a6e3e3e3e3e3e3e3e3e3e3e3e3e3e3e3e3e3e",
                    "tarball": "https://registry.npmjs.org/is-negative/-/is-negative-2.1.0.tgz"
                }
            }
        },
        "time": {
            "1.0.0": "2015-01-01T00:00:00.000Z",
            "2.1.0": "2016-01-01T00:00:00.000Z"
        }
    })
    .to_string()
}

/// Serve `body` at `GET /<path>` and return the mock so the test can keep the
/// server alive for the duration of the request.
fn serve(server: &mut mockito::Server, path: &str, body: &str) -> mockito::Mock {
    server
        .mock("GET", path)
        .with_status(200)
        .with_body(body)
        .expect_at_least(1)
        .create()
}

#[test]
fn aliases_are_recognised() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    for alias in ["view", "info", "show", "v"] {
        let output = pacquet_in(&workspace)
            .with_args([alias, "--help"])
            .output()
            .unwrap_or_else(|err| panic!("run pacquet {alias} --help: {err}"));
        assert!(output.status.success(), "{alias} --help should succeed");
    }
    drop(root);
}

#[test]
fn rejects_non_registry_spec() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["github:user/repo"]);

    assert!(!output.status.success(), "a non-registry spec must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_INVALID_PACKAGE_NAME"),
        "stderr must name the invalid-package-name diagnostic; got:\n{stderr}",
    );
    drop(root);
}

#[test]
fn prints_summary_for_a_package() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative"]);

    mock.assert();
    let stdout = stdout_of(&output);
    assert!(stdout.contains("is-negative"), "summary must mention the package: {stdout:?}");
    assert!(
        stdout.contains(&format!("registry: {}/", server.url())),
        "summary must name the registry the metadata came from: {stdout:?}",
    );
    drop((root, server));
}

#[test]
fn package_not_found_is_fetch_404() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = server
        .mock("GET", "/not-a-real-package")
        .with_status(404)
        .create();
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["not-a-real-package"]);

    mock.assert();
    assert!(!output.status.success(), "a 404 must fail the command");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_FETCH_404"),
        "stderr must name the fetch-404 diagnostic; got:\n{stderr}",
    );
    drop((root, server));
}

#[test]
fn registry_flag_overrides_configured_registry() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut configured = mockito::Server::new();
    let configured_mock = configured
        .mock("GET", "/is-negative")
        .expect(0)
        .create();
    init_registry_workspace(&workspace, &format!("{}/", configured.url()));
    let mut overriding = mockito::Server::new();
    let mock = serve(&mut overriding, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output =
        run_view(&workspace, &auth_file, &["is-negative", "--registry", &overriding.url()]);

    mock.assert();
    configured_mock.assert();
    let stdout = stdout_of(&output);
    assert!(stdout.contains("is-negative"), "summary must mention the package: {stdout:?}");
    assert!(
        stdout.contains(&format!("registry: {}", overriding.url())),
        "summary must name the overriding registry: {stdout:?}",
    );
    drop((root, configured, overriding));
}

/// `pnpm view <unpublished> versions --registry <url> --json` must exit with
/// code 1 (not clap's usage-error 2): the TypeScript stack's recursive-publish
/// test drives this exact invocation to probe for an unpublished package.
#[test]
fn registry_flag_404_exits_with_code_1() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let mock = server
        .mock("GET", "/not-a-real-package")
        .with_status(404)
        .create();
    let auth_file = empty_auth_file(root.path());

    let output = run_view(
        &workspace,
        &auth_file,
        &["not-a-real-package", "versions", "--registry", &server.url(), "--json"],
    );

    mock.assert();
    assert_eq!(output.status.code(), Some(1), "a 404 must exit with code 1");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("ERR_PNPM_FETCH_404"),
        "stdout must name the fetch-404 diagnostic; got:\n{stdout}",
    );
    drop((root, server));
}

#[test]
fn json_flag_prints_errors_to_stdout_for_all_aliases() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let mock = server
        .mock("GET", "/not-a-real-package")
        .with_status(404)
        .expect(4)
        .create();
    let auth_file = empty_auth_file(root.path());

    for alias in ["view", "info", "show", "v"] {
        let output = pacquet_in(&workspace)
            .with_arg("--npmrc-auth-file")
            .with_arg(&auth_file)
            .with_args([
                alias,
                "not-a-real-package",
                "versions",
                "--registry",
                &server.url(),
                "--json",
            ])
            .output()
            .expect("spawn pnpm view alias");

        assert_eq!(output.status.code(), Some(1), "a 404 must exit with code 1");
        assert!(
            output.stderr.is_empty(),
            "{alias} --json errors must not be rendered to stderr; stderr: {}",
            String::from_utf8_lossy(&output.stderr),
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let parsed: Value = serde_json::from_str(&stdout)
            .unwrap_or_else(|error| {
                panic!("stdout must be a JSON error envelope: {error}; stdout: {stdout}")
            });
        assert_eq!(
            parsed,
            serde_json::json!({
                "error": {
                    "code": "ERR_PNPM_FETCH_404",
                    "message": format!("GET {}/not-a-real-package: Not Found - 404", server.url()),
                },
            }),
        );
    }
    mock.assert();
    drop((root, server));
}

#[test]
fn info_json_reports_unpublished_package_as_not_found() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let mock = server
        .mock("GET", "/removed-package")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            serde_json::json!({
                "name": "removed-package",
                "time": {
                    "unpublished": {
                        "time": "2025-02-01T00:00:00.000Z",
                        "versions": ["1.0.0"]
                    }
                }
            })
            .to_string(),
        )
        .expect(2)
        .create();
    let auth_file = empty_auth_file(root.path());

    for specifier in ["removed-package", "removed-package@1.0.0"] {
        let output = pacquet_in(&workspace)
            .with_env("PNPM_CONFIG_FETCH_RETRIES", "0")
            .with_arg("--npmrc-auth-file")
            .with_arg(&auth_file)
            .with_args(["info", specifier, "--registry", &server.url(), "--json"])
            .output()
            .expect("spawn pnpm info");

        assert_eq!(output.status.code(), Some(1), "{specifier} must exit with code 1");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let parsed: Value = serde_json::from_str(&stdout)
            .unwrap_or_else(|error| {
                panic!("stdout for {specifier} must be a JSON error envelope: {error}: {stdout}")
            });
        assert_eq!(parsed["error"]["code"], "ERR_PNPM_PACKAGE_NOT_FOUND", "{specifier}: {stdout}");
        let message = parsed["error"]["message"].as_str().expect("error message must be a string");
        assert!(message.contains("unpublished"), "{specifier}: {message}");
        assert!(message.contains("removed-package"), "{specifier}: {message}");
    }
    mock.assert();
    drop((root, server));
}

#[test]
fn no_matching_version_errors() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative@99999.0.0"]);

    mock.assert();
    assert!(!output.status.success(), "an unsatisfiable version must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_PACKAGE_NOT_FOUND"),
        "stderr must name the package-not-found diagnostic; got:\n{stderr}",
    );
    drop((root, server));
}

#[test]
fn json_output_parses_and_carries_name() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative", "--json"]);

    mock.assert();
    let parsed: Value = serde_json::from_str(&stdout_of(&output)).expect("output is valid JSON");
    assert_eq!(parsed["name"], "is-negative");
    drop((root, server));
}

#[test]
fn single_field_prints_plain_value() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative", "name"]);

    mock.assert();
    assert_eq!(stdout_of(&output).trim(), "is-negative");
    drop((root, server));
}

#[test]
fn specific_version_field() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative@1.0.0", "version"]);

    mock.assert();
    assert_eq!(stdout_of(&output).trim(), "1.0.0");
    drop((root, server));
}

#[test]
fn multiple_fields_quote_strings() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative@1.0.0", "name", "version"]);

    mock.assert();
    let stdout = stdout_of(&output);
    assert!(stdout.contains("name = 'is-negative'"), "quoted name expected: {stdout:?}");
    assert!(stdout.contains("version = '1.0.0'"), "quoted version expected: {stdout:?}");
    drop((root, server));
}

#[test]
fn version_range_resolves_to_matching_version() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative@^1.0.0", "version"]);

    mock.assert();
    assert_eq!(stdout_of(&output).trim(), "1.0.0");
    drop((root, server));
}

#[test]
fn dist_tag_resolves() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative@latest", "version"]);

    mock.assert();
    assert_eq!(stdout_of(&output).trim(), "2.1.0");
    drop((root, server));
}

#[test]
fn nested_field_selection() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative@1.0.0", "dist.shasum"]);

    mock.assert();
    assert_eq!(stdout_of(&output).trim(), "1d06e1c0aa697471e487f3f32c39ba8a6b485e1e");
    drop((root, server));
}

#[test]
fn field_selection_with_json() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output =
        run_view(&workspace, &auth_file, &["is-negative@1.0.0", "name", "version", "--json"]);

    mock.assert();
    let parsed: Value = serde_json::from_str(&stdout_of(&output)).expect("valid JSON");
    assert_eq!(parsed["name"], "is-negative");
    assert_eq!(parsed["version"], "1.0.0");
    drop((root, server));
}

#[test]
fn single_field_json_unwraps_value() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative@1.0.0", "name", "--json"]);

    mock.assert();
    let parsed: Value = serde_json::from_str(&stdout_of(&output)).expect("valid JSON");
    assert_eq!(parsed, Value::String("is-negative".to_string()));
    drop((root, server));
}

#[test]
fn object_field_renders_as_json() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative@1.0.0", "dist"]);

    mock.assert();
    let parsed: Value = serde_json::from_str(&stdout_of(&output)).expect("dist renders as JSON");
    assert!(parsed["tarball"].is_string(), "dist.tarball present: {parsed:?}");
    assert!(parsed["shasum"].is_string(), "dist.shasum present: {parsed:?}");
    drop((root, server));
}

#[test]
fn versions_field_returns_array() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative", "versions"]);

    mock.assert();
    let parsed: Value =
        serde_json::from_str(&stdout_of(&output)).expect("versions is a JSON array");
    let versions = parsed.as_array().expect("array");
    assert!(versions.contains(&Value::String("1.0.0".to_string())), "{versions:?}");
    drop((root, server));
}

#[test]
fn dist_tags_field_returns_mapping() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative", "dist-tags", "--json"]);

    mock.assert();
    let parsed: Value = serde_json::from_str(&stdout_of(&output)).expect("valid JSON");
    assert_eq!(parsed["latest"], "2.1.0");
    drop((root, server));
}

#[test]
fn time_field_returns_publish_timestamps() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative", "time", "--json"]);

    mock.assert();
    let parsed: Value = serde_json::from_str(&stdout_of(&output)).expect("valid JSON");
    assert!(parsed["1.0.0"].is_string(), "per-version time present: {parsed:?}");
    drop((root, server));
}

#[test]
fn summary_header_dist_and_published_sections() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative@1.0.0"]);

    mock.assert();
    let stdout = stdout_of(&output);
    let first_line = stdout
        .lines()
        .next()
        .unwrap_or_default();
    assert!(first_line.contains("is-negative@1.0.0"), "header: {first_line:?}");
    assert!(first_line.contains("deps: none"), "no-deps package: {first_line:?}");
    assert!(stdout.contains(".tarball:"), "dist tarball: {stdout:?}");
    assert!(stdout.contains(".shasum:"), "dist shasum: {stdout:?}");
    assert!(stdout.contains("published "), "published line: {stdout:?}");
    assert!(stdout.contains(" ago by "), "published-by line: {stdout:?}");
    drop((root, server));
}

#[test]
fn summary_dist_tags_section() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative"]);

    mock.assert();
    let stdout = stdout_of(&output);
    assert!(stdout.contains("dist-tags:"), "dist-tags section: {stdout:?}");
    assert!(stdout.contains("latest:"), "latest tag: {stdout:?}");
    drop((root, server));
}

#[test]
fn summary_shows_deps_count_and_deprecation() {
    let body = serde_json::json!({
        "name": "demo-pkg",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "demo-pkg",
                "version": "1.0.0",
                "deprecated": "use something else",
                "dependencies": { "left-pad": "^1.0.0" },
                "dist": { "tarball": "https://example.com/demo-pkg-1.0.0.tgz" }
            }
        }
    })
    .to_string();

    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/demo-pkg", &body);
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["demo-pkg@1.0.0"]);

    mock.assert();
    let stdout = stdout_of(&output);
    let first_line = stdout
        .lines()
        .next()
        .unwrap_or_default();
    assert!(first_line.contains("deps: "), "deps count: {first_line:?}");
    assert!(!first_line.contains("deps: none"), "should not be none: {first_line:?}");
    assert!(stdout.contains("DEPRECATED! - use something else"), "deprecation: {stdout:?}");
    drop((root, server));
}

#[test]
fn summary_bin_from_object_and_string() {
    let object_bin = serde_json::json!({
        "name": "demo-bin",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "demo-bin",
                "version": "1.0.0",
                "bin": { "touch-file-one-bin": "index.js" },
                "dist": { "tarball": "https://example.com/demo-bin-1.0.0.tgz" }
            }
        }
    })
    .to_string();
    let string_bin = serde_json::json!({
        "name": "@demo/scoped-bin",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "@demo/scoped-bin",
                "version": "1.0.0",
                "bin": "index.js",
                "dist": { "tarball": "https://example.com/scoped-bin-1.0.0.tgz" }
            }
        }
    })
    .to_string();

    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let object_mock = serve(&mut server, "/demo-bin", &object_bin);
    let string_mock = serve(&mut server, "/@demo%2Fscoped-bin", &string_bin);
    let auth_file = empty_auth_file(root.path());

    let object_output = run_view(&workspace, &auth_file, &["demo-bin@1.0.0"]);
    object_mock.assert();
    assert!(
        stdout_of(&object_output).contains("bin: touch-file-one-bin"),
        "object bin lists its key",
    );

    let string_output = run_view(&workspace, &auth_file, &["@demo/scoped-bin"]);
    string_mock.assert();
    assert!(
        stdout_of(&string_output).contains("bin: scoped-bin"),
        "string bin derives the scope-stripped name",
    );
    drop((root, server));
}

#[test]
fn scoped_package_lookup() {
    let body = serde_json::json!({
        "name": "@demo/pkg",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "@demo/pkg",
                "version": "1.0.0",
                "dist": { "tarball": "https://example.com/pkg-1.0.0.tgz" }
            }
        }
    })
    .to_string();

    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/@demo%2Fpkg", &body);
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["@demo/pkg@1.0.0", "name"]);

    mock.assert();
    assert_eq!(stdout_of(&output).trim(), "@demo/pkg");
    drop((root, server));
}

#[test]
fn uses_manifest_name_when_package_omitted() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    fs::write(workspace.join("package.json"), r#"{"name":"is-negative"}"#)
        .expect("write package.json");
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &[]);

    mock.assert();
    assert!(stdout_of(&output).contains("is-negative"), "summary derived from manifest name");
    drop((root, server));
}

#[test]
fn searches_upward_for_manifest() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    fs::write(workspace.join("package.json"), r#"{"name":"is-negative"}"#)
        .expect("write package.json");
    let nested = workspace.join("a").join("b");
    fs::create_dir_all(&nested).expect("create nested dir");
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&nested, &auth_file, &[]);

    mock.assert();
    assert!(stdout_of(&output).contains("is-negative"), "manifest found by upward search");
    drop((root, server));
}

#[test]
fn manifest_without_name_is_invalid_package_json() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{"version":"1.0.0"}"#)
        .expect("write package.json");
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &[]);

    assert!(!output.status.success(), "a manifest with no name must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_INVALID_PACKAGE_JSON"),
        "stderr must name the invalid-package-json diagnostic; got:\n{stderr}",
    );
    drop(root);
}

#[test]
fn non_object_manifest_is_invalid_package_json() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), "null").expect("write package.json");
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &[]);

    assert!(!output.status.success(), "a non-object manifest must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_INVALID_PACKAGE_JSON"),
        "stderr must name the invalid-package-json diagnostic; got:\n{stderr}",
    );
    drop(root);
}

#[test]
fn versions_field_with_json_returns_array() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative", "versions", "--json"]);

    mock.assert();
    let parsed: Value =
        serde_json::from_str(&stdout_of(&output)).expect("versions is a JSON array");
    let versions = parsed.as_array().expect("array");
    assert!(versions.contains(&Value::String("1.0.0".to_string())), "{versions:?}");
    drop((root, server));
}

#[test]
fn resolves_manifest_from_dir_flag_when_cwd_differs() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    fs::write(workspace.join("package.json"), r#"{"name":"is-negative"}"#)
        .expect("write package.json");
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    // Run from the parent dir but point `-C` at the workspace: the nearest
    // manifest is resolved from `--dir`, not the process cwd.
    let output = pacquet_in(root.path())
        .with_arg("-C")
        .with_arg(&workspace)
        .with_arg("--npmrc-auth-file")
        .with_arg(&auth_file)
        .with_arg("view")
        .output()
        .expect("spawn pacquet view");

    mock.assert();
    assert!(stdout_of(&output).contains("is-negative"), "manifest resolved from --dir");
    drop((root, server));
}

#[test]
fn derives_name_when_engines_pnpm_incompatible() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    fs::write(
        workspace.join("package.json"),
        r#"{"name":"is-negative","engines":{"pnpm":"999.0.0"}}"#,
    )
    .expect("write package.json");
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &[]);

    mock.assert();
    assert!(
        stdout_of(&output).contains("is-negative"),
        "view reads the manifest name without enforcing engines.pnpm",
    );
    drop((root, server));
}

#[test]
#[ignore = "pacquet's project-manifest reader (pnpm_workspace::try_read_project_manifest) \
            reads package.json only; package.yaml / package.json5 are not supported yet"]
fn uses_package_yaml_name_when_package_omitted() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    fs::write(workspace.join("package.yaml"), "name: is-negative\n").expect("write package.yaml");
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &[]);

    mock.assert();
    assert!(stdout_of(&output).contains("is-negative"), "summary derived from package.yaml name");
    drop((root, server));
}

#[test]
fn absent_field_produces_no_output() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/is-negative", &is_negative_body());
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["is-negative", "no-such-field"]);

    mock.assert();
    // An absent field renders as an empty string, so nothing is printed.
    assert_eq!(stdout_of(&output), "");
    drop((root, server));
}

#[test]
fn object_author_collapses_to_its_name() {
    let body = serde_json::json!({
        "name": "authored",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "authored",
                "version": "1.0.0",
                "author": { "name": "Jane Doe", "email": "jane@example.com" },
                "dist": { "tarball": "https://example.com/authored-1.0.0.tgz" }
            }
        }
    })
    .to_string();

    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    init_registry_workspace(&workspace, &format!("{}/", server.url()));
    let mock = serve(&mut server, "/authored", &body);
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["authored@1.0.0", "author"]);

    mock.assert();
    assert_eq!(stdout_of(&output).trim(), "Jane Doe");
    drop((root, server));
}

/// Serve a Node.js release index, newest release first, and point the
/// workspace's `release` channel at it.
fn serve_node_index(workspace: &Path, server: &mut mockito::Server) -> mockito::Mock {
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("nodeDownloadMirrors:\n  release: '{}/'\n", server.url()),
    )
    .expect("write pnpm-workspace.yaml");
    let index = serde_json::json!([
        { "version": "v24.1.0", "date": "2026-05-01", "npm": "11.3.0", "lts": false },
        { "version": "v22.2.0", "date": "2026-04-01", "npm": "10.9.0", "lts": "Iron" },
        { "version": "v22.1.0", "date": "2026-03-01", "npm": "10.8.0", "lts": "Iron" },
    ]);
    serve(server, "/index.json", &index.to_string())
}

#[test]
fn node_lists_versions_from_the_release_index() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let mock = serve_node_index(&workspace, &mut server);
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["node", "versions", "--json"]);

    mock.assert();
    let versions: Value = serde_json::from_str(&stdout_of(&output)).expect("parse JSON");
    assert_eq!(versions, serde_json::json!(["22.1.0", "22.2.0", "24.1.0"]));
    drop((root, server));
}

#[test]
fn node_range_picks_a_release_with_its_index_fields() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let mock = serve_node_index(&workspace, &mut server);
    let auth_file = empty_auth_file(root.path());

    let output =
        run_view(&workspace, &auth_file, &["node@22", "version", "npm", "lts", "dist-tags"]);

    mock.assert();
    assert_eq!(
        stdout_of(&output),
        "version = '22.2.0'\nnpm = '10.9.0'\nlts = 'Iron'\ndist-tags = {\"latest\":\"24.1.0\",\"lts\":\"22.2.0\"}\n",
    );
    drop((root, server));
}

#[test]
fn node_summary_names_the_mirror_as_its_source() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let mock = serve_node_index(&workspace, &mut server);
    let auth_file = empty_auth_file(root.path());

    let output = run_view(&workspace, &auth_file, &["node"]);

    mock.assert();
    let stdout = stdout_of(&output);
    assert!(stdout.starts_with("node@24.1.0 | deps: none | versions: 3\n"), "{stdout}");
    assert!(stdout.contains(&format!("registry: {}/", server.url())), "{stdout}");
    drop((root, server));
}

/// Metadata from the registry is untrusted: terminal escape sequences, BEL,
/// bidi overrides, and zero-width characters must not reach the rendered
/// summary or a plain single-field value, while `--json` stays byte-exact.
#[test]
fn metadata_control_characters_are_stripped_from_text_output() {
    let description = "plain start\nplain end\u{1b}]0;title\u{7}\u{202e}";
    let body = serde_json::json!({
        "name": "hostile-pkg",
        "dist-tags": { "latest": "1.0.0", "next\u{1b}[31m": "2.0.0\u{202e}" },
        "versions": {
            "1.0.0": {
                "name": "hostile-pkg\u{1b}[31m",
                "version": "1.0.0",
                "description": description,
                "homepage": "https://example.test/\u{1b}[2K\u{202e}",
                "deprecated": "gone\u{200b} away",
                "keywords": ["one\u{1b}[31m", "two\u{202e}"],
                "bin": { "hostile\u{1b}[31m": "cli.js" },
                "dependencies": { "left\u{1b}pad": "^1.0.0\u{202e}" },
                "maintainers": [{ "name": "alice\u{1b}[31m", "email": "alice@example.test\u{7}" }],
                "_npmUser": { "name": "bob\u{202e}", "email": "bob@example.test\u{1b}[0m" },
                "dist": {
                    "tarball": "https://example.test/hostile.tgz\u{1b}[2K",
                    "shasum": "abc\u{202e}def",
                    "integrity": "sha512-\u{200b}xyz"
                }
            }
        },
        "time": { "1.0.0": "2015-01-01T00:00:00.000Z" }
    })
    .to_string();

    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    // The workspace marker makes the fixture the project root, so the CLI
    // reads its `.npmrc` instead of the default registry.
    fs::write(workspace.join("pnpm-workspace.yaml"), "{}\n").expect("write workspace marker");
    fs::write(workspace.join(".npmrc"), format!("registry={}/", server.url()))
        .expect("write project .npmrc");
    let mock = serve(&mut server, "/hostile-pkg", &body);
    let auth_file = empty_auth_file(root.path());
    let has_payload = |text: &str| {
        text.chars()
            .any(|ch| matches!(ch, '\u{1b}' | '\u{7}' | '\u{202e}' | '\u{200b}'))
    };

    let summary = stdout_of(&run_view(&workspace, &auth_file, &["hostile-pkg@1.0.0"]));
    assert!(!has_payload(&summary), "summary leaked a terminal payload: {summary:?}");
    assert!(summary.contains("plain start") && summary.contains("plain end"), "{summary:?}");
    assert!(summary.contains("deps: 1"), "{summary:?}");

    // A single field keeps its line breaks, as `view foo readme` should.
    let field = stdout_of(&run_view(&workspace, &auth_file, &["hostile-pkg@1.0.0", "description"]));
    assert!(!has_payload(&field), "single field leaked a terminal payload: {field:?}");
    assert!(field.contains("plain start\nplain end"), "{field:?}");

    // Object and array fields are sanitized in both output shapes.
    let object = stdout_of(&run_view(&workspace, &auth_file, &["hostile-pkg@1.0.0", "dist"]));
    assert!(!has_payload(&object), "object field leaked a terminal payload: {object:?}");
    assert!(
        object.contains(r#""tarball": "https://example.test/hostile.tgz\u001b[2K""#),
        "{object:?}",
    );

    let multi =
        stdout_of(&run_view(&workspace, &auth_file, &["hostile-pkg@1.0.0", "dist", "keywords"]));
    assert!(!has_payload(&multi), "multi field leaked a terminal payload: {multi:?}");
    assert!(multi.contains("dist = {") && multi.contains("keywords = ["), "{multi:?}");

    // `--json` is not a terminal rendering: C0 stays escaped, the value intact.
    let json = stdout_of(&run_view(
        &workspace,
        &auth_file,
        &["hostile-pkg@1.0.0", "description", "--json"],
    ));
    assert!(!json.contains('\u{1b}') && !json.contains('\u{7}'), "{json:?}");
    assert!(json.contains(r"\u001b") && json.contains(r"\u0007"), "{json:?}");
    let parsed: Value = serde_json::from_str(&json).expect("valid JSON");
    assert_eq!(parsed, Value::String(description.to_string()));

    mock.assert();
    drop((root, server));
}
