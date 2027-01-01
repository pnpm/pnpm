use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use mockito::Matcher;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::{
    ffi::OsStr,
    fs,
    path::Path,
    process::{
        Command,
        Output,
    },
};

#[test]
fn audit_json_posts_bulk_request_and_exits_on_vulnerability() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = registry
        .mock("POST", "/-/npm/v1/security/advisories/bulk")
        .match_body(mockito::Matcher::PartialJsonString(r#"{"vulnerable":["1.0.0"]}"#.to_string()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{
  "vulnerable": [
    {
      "id": 123,
      "url": "https://github.com/advisories/GHSA-test-1111-2222",
      "title": "test vulnerability",
      "severity": "high",
      "vulnerable_versions": "<2.0.0",
      "cwe": "CWE-79"
    }
  ]
}"#,
        )
        .create();

    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .with_arg("--json")
        .output()
        .expect("run pacquet audit");

    assert_eq!(output.status.code(), Some(1), "vulnerability should produce exit code 1");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.ends_with('\n'), "JSON report should end with a newline:\n{stdout}");
    let report: serde_json::Value = serde_json::from_str(&stdout).expect("audit JSON output");
    assert_eq!(report["advisories"]["123"]["title"], "test vulnerability");
    assert_eq!(report["advisories"]["123"]["module_name"], "vulnerable");
    assert_eq!(report["advisories"]["123"]["findings"][0]["paths"][0], ".>vulnerable");
    assert_eq!(report["metadata"]["vulnerabilities"]["high"], 1);
    mock.assert();
}

#[test]
fn audit_no_vulnerabilities_exits_successfully() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(&mut registry, "{}").create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_success(&output);
    assert_eq!(stdout(&output), "No known vulnerabilities found\n");
    mock.assert();
}

#[test]
fn audit_dev_reports_only_dev_dependencies() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = registry
        .mock("POST", "/-/npm/v1/security/advisories/bulk")
        .match_body(Matcher::PartialJsonString(r#"{"dev-vulnerable":["1.0.0"]}"#.to_string()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(advisory_response(
            "dev-vulnerable",
            124,
            "high",
            "<2.0.0",
            "dev vulnerability",
            "GHSA-devv-1111-2222",
        ))
        .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .with_arg("--dev")
        .with_arg("--json")
        .output()
        .expect("run pacquet audit");

    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(report["advisories"]["124"]["module_name"], "dev-vulnerable");
    assert_eq!(report["advisories"]["124"]["findings"][0]["dev"], true);
    assert_eq!(report["advisories"]["124"]["findings"][0]["paths"][0], ".>dev-vulnerable");
    mock.assert();
}

#[test]
fn audit_exits_zero_when_every_vulnerability_is_below_audit_level() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &advisory_response(
            "vulnerable",
            125,
            "moderate",
            "<2.0.0",
            "moderate vulnerability",
            "GHSA-modr-1111-2222",
        ),
    )
    .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .with_arg("--audit-level")
        .with_arg("high")
        .output()
        .expect("run pacquet audit");

    assert_success(&output);
    assert_eq!(stdout(&output), "1 vulnerabilities found\nSeverity: 1 moderate\n");
    mock.assert();
}

#[test]
fn audit_json_filters_advisories_by_audit_level() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        r#"{
  "vulnerable": [
    {
      "id": 201,
      "url": "https://github.com/advisories/GHSA-loww-1111-2222",
      "title": "low vulnerability",
      "severity": "low",
      "vulnerable_versions": "<2.0.0"
    },
    {
      "id": 202,
      "url": "https://github.com/advisories/GHSA-high-1111-2222",
      "title": "high vulnerability",
      "severity": "high",
      "vulnerable_versions": "<2.0.0"
    },
    {
      "id": 203,
      "url": "https://github.com/advisories/GHSA-crit-1111-2222",
      "title": "critical vulnerability",
      "severity": "critical",
      "vulnerable_versions": "<2.0.0"
    }
  ]
}"#,
    )
    .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .with_arg("--json")
        .with_arg("--audit-level")
        .with_arg("high")
        .output()
        .expect("run pacquet audit");

    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let advisories = report["advisories"].as_object().unwrap();
    assert!(!advisories.contains_key("201"));
    assert_eq!(advisories["202"]["severity"], "high");
    assert_eq!(advisories["203"]["severity"], "critical");
    mock.assert();
}

#[test]
fn audit_ignore_registry_errors_keeps_exit_code_zero() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = registry
        .mock("POST", "/-/npm/v1/security/advisories/bulk")
        .with_status(500)
        .with_header("content-type", "application/json")
        .with_body("Something bad happened \u{1b}[31m\n")
        .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .with_arg("--ignore-registry-errors")
        .output()
        .expect("run pacquet audit");

    assert_success(&output);
    assert_eq!(stdout(&output), "");
    let stderr = stderr(&output);
    eprintln!("STDERR:\n{stderr}\n");
    assert!(stderr.contains("responded with 500"));
    assert!(stderr.contains(r"Something bad happened \u{1b}[31m\u{a}"));
    assert!(!stderr.contains('\u{1b}'));
    mock.assert();
}

#[test]
fn audit_json_ignore_registry_errors_keeps_stdout_parseable() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = registry
        .mock("POST", "/-/npm/v1/security/advisories/bulk")
        .with_status(500)
        .with_header("content-type", "application/json")
        .with_body("bad \u{1b}[31m")
        .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .with_arg("--json")
        .with_arg("--ignore-registry-errors")
        .output()
        .expect("run pacquet audit");

    assert_success(&output);
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(
        report["advisories"]
            .as_object()
            .unwrap()
            .len(),
        0,
    );
    assert_eq!(report["metadata"]["vulnerabilities"]["high"], 0);
    assert_eq!(report["metadata"]["dependencies"], 3);
    assert_eq!(report["metadata"]["devDependencies"], 1);
    assert_eq!(report["metadata"]["optionalDependencies"], 1);
    assert_eq!(report["metadata"]["totalDependencies"], 5);
    let stderr = stderr(&output);
    eprintln!("STDERR:\n{stderr}\n");
    assert!(stderr.contains(r"bad \u{1b}[31m"));
    assert!(!stderr.contains('\u{1b}'));
    mock.assert();
}

#[test]
fn audit_sends_auth_token() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = registry
        .mock("POST", "/-/npm/v1/security/advisories/bulk")
        .match_header("authorization", "Bearer 123")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body("{}")
        .create();
    write_audit_workspace_with_npmrc(
        &workspace,
        &format!("registry={}/\n{}/:_authToken=123\n", registry.url(), nerf(&registry.url())),
        "",
    );

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_success(&output);
    assert_eq!(stdout(&output), "No known vulnerabilities found\n");
    mock.assert();
}

#[test]
fn audit_omits_authorization_header_without_credentials() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = registry
        .mock("POST", "/-/npm/v1/security/advisories/bulk")
        .match_header("authorization", Matcher::Missing)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body("{}")
        .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_success(&output);
    mock.assert();
}

#[test]
fn audit_endpoint_not_exists_reports_dedicated_error() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = registry
        .mock("POST", "/-/npm/v1/security/advisories/bulk")
        .with_status(404)
        .with_header("content-type", "application/json")
        .with_body("{}")
        .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_failure(&output);
    assert!(stderr(&output).contains("ERR_PNPM_AUDIT_ENDPOINT_NOT_EXISTS"));
    assert!(stderr(&output).contains("doesn't exist"));
    mock.assert();
}

#[test]
fn audit_invalid_json_reports_bad_response() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(&mut registry, "not json <html>").create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_failure(&output);
    assert!(stderr(&output).contains("ERR_PNPM_AUDIT_BAD_RESPONSE"));
    assert!(stderr(&output).contains("invalid JSON"));
    assert!(stderr(&output).contains("not json <html>"));
    mock.assert();
}

#[test]
fn audit_unexpected_json_body_reports_bad_response() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(&mut registry, "[]").create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_failure(&output);
    assert!(stderr(&output).contains("ERR_PNPM_AUDIT_BAD_RESPONSE"));
    assert!(stderr(&output).contains("unexpected body"));
    mock.assert();
}

#[test]
fn audit_ignores_configured_ghsas_in_text_report() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &advisory_response(
            "vulnerable",
            301,
            "high",
            "<2.0.0",
            "ignored vulnerability",
            "GHSA-ignr-1111-2222",
        ),
    )
    .create();
    write_audit_workspace(
        &workspace,
        &registry.url(),
        "auditConfig:\n  ignoreGhsas:\n    - GHSA-ignr-1111-2222\n",
    );

    let output = pacquet
        .with_arg("audit")
        .with_arg("--audit-level")
        .with_arg("moderate")
        .output()
        .expect("run pacquet");

    assert_success(&output);
    let stdout = stdout(&output);
    eprintln!("STDOUT:\n{stdout}\n");
    assert_eq!(
        stdout,
        "All found vulnerabilities were already reviewed and decided to be ignored\n\
         1 ignored: 1 high\n",
    );
    mock.assert();
}

#[test]
fn audit_keeps_reporting_advisories_that_are_not_ignored() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &format!(
            "{{\n{},\n{}\n}}",
            advisory_entry(
                "vulnerable",
                301,
                "high",
                "<2.0.0",
                "ignored vulnerability",
                "GHSA-ignr-1111-2222",
            ),
            advisory_entry(
                "moderate-pkg",
                302,
                "moderate",
                "<2.0.0",
                "visible vulnerability",
                "GHSA-visi-1111-2222",
            ),
        ),
    )
    .create();
    write_audit_workspace(
        &workspace,
        &registry.url(),
        "auditConfig:\n  ignoreGhsas:\n    - GHSA-ignr-1111-2222\n",
    );

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_eq!(output.status.code(), Some(1));
    let stdout = stdout(&output);
    eprintln!("STDOUT:\n{stdout}\n");
    assert!(!stdout.contains("ignored vulnerability"));
    assert!(stdout.ends_with("1 vulnerabilities found\nSeverity: 1 moderate\n1 ignored: 1 high\n"));
    mock.assert();
}

#[test]
fn audit_ignores_configured_ghsas_in_json_report() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        r#"{
  "vulnerable": [
    {
      "id": 401,
      "url": "https://github.com/advisories/GHSA-ignr-1111-2222",
      "title": "ignored vulnerability",
      "severity": "high",
      "vulnerable_versions": "<2.0.0"
    },
    {
      "id": 402,
      "url": "https://github.com/advisories/GHSA-visi-1111-2222",
      "title": "visible vulnerability",
      "severity": "critical",
      "vulnerable_versions": "<2.0.0"
    }
  ]
}"#,
    )
    .create();
    write_audit_workspace(
        &workspace,
        &registry.url(),
        "auditConfig:\n  ignoreGhsas:\n    - GHSA-ignr-1111-2222\n",
    );

    let output = pacquet
        .with_arg("audit")
        .with_arg("--json")
        .output()
        .expect("run pacquet audit");

    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let advisories = report["advisories"].as_object().unwrap();
    assert!(!advisories.contains_key("401"));
    assert_eq!(advisories["402"]["title"], "visible vulnerability");
    assert_eq!(report["metadata"]["vulnerabilities"]["high"], 1);
    mock.assert();
}

#[test]
fn audit_level_info_includes_info_advisories() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &advisory_response("info-pkg", 501, "info", "*", "just some info", "GHSA-info-info-info"),
    )
    .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .with_arg("--audit-level")
        .with_arg("info")
        .output()
        .expect("run pacquet audit");

    assert_eq!(output.status.code(), Some(1));
    let stdout = stdout(&output);
    assert!(stdout.contains("just some info"));
    assert!(stdout.contains("info"));
    mock.assert();
}

#[test]
fn audit_fails_on_advisories_without_an_id() {
    let CommandTempCwd { workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let response = serde_json::json!({
        "vulnerable": [
            { "title": "first issue", "severity": "high", "vulnerable_versions": "*" },
            { "id": null, "title": "second issue", "severity": "high", "vulnerable_versions": "*" },
        ],
    });
    let mock = audit_mock(&mut registry, &response.to_string()).create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pnpm_cmd(&workspace, ["audit"]).output().expect("run pacquet audit");

    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    eprintln!("{text}");
    assert!(text.contains("first issue"));
    assert!(text.contains("second issue"));
    assert!(text.contains("Severity: 2 high"));
    mock.assert();
}

#[test]
fn audit_fails_on_an_unknown_severity_at_any_audit_level() {
    let CommandTempCwd { workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &advisory_response("vulnerable", 502, "severe", "*", "odd severity", "GHSA-xxxx-yyyy-zzzz"),
    )
    .expect(2)
    .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let text = pnpm_cmd(&workspace, ["audit", "--audit-level", "critical"])
        .output()
        .expect("run pacquet audit");
    let json = pnpm_cmd(&workspace, ["audit", "--audit-level", "critical", "--json"])
        .output()
        .expect("run pacquet audit --json");

    assert_eq!(text.status.code(), Some(1));
    let text = stdout(&text);
    eprintln!("{text}");
    assert!(text.contains("odd severity"));
    assert!(text.contains("Severity: 1 unknown"));
    assert_eq!(json.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_str(&stdout(&json)).expect("parse report");
    assert_eq!(report["advisories"]["502"]["severity"], "unknown");
    assert_eq!(report["metadata"]["vulnerabilities"]["unknown"], 1);
    mock.assert();
}

#[test]
fn audit_reports_the_lowest_non_deprecated_published_patch() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &advisory_response("vulnerable", 123, "high", "<2.0.0", "test", "GHSA-test-1111-2222"),
    )
    .create();
    // 2.0.0 is deprecated, so the inferred >=2.0.0 patch resolves to 2.0.1.
    let packument_mock = registry
        .mock("GET", "/vulnerable")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{"time":{"2.0.0":"2020-01-01T00:00:00.000Z","2.0.1":"2020-02-01T00:00:00.000Z"},"versions":{"2.0.0":{"deprecated":"do not use"},"2.0.1":{}}}"#,
        )
        .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_eq!(output.status.code(), Some(1));
    let stdout = stdout(&output);
    assert!(
        stdout.contains(">=2.0.1"),
        "the report should name the lowest non-deprecated published patch:\n{stdout}",
    );
    mock.assert();
    packument_mock.assert();
}

#[test]
fn audit_reports_the_published_patch_when_the_time_map_has_an_unpublished_marker() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &advisory_response("vulnerable", 123, "high", "<2.0.0", "test", "GHSA-test-1111-2222"),
    )
    .create();
    let packument_mock = registry
        .mock("GET", "/vulnerable")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"time":{"2.1.0":"2020-01-01T00:00:00.000Z","unpublished":null}}"#)
        .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_eq!(output.status.code(), Some(1));
    let stdout = stdout(&output);
    assert!(stdout.contains(">=2.1.0"), "the report should name the published patch:\n{stdout}");
    mock.assert();
    packument_mock.assert();
}

#[test]
fn audit_reports_no_patched_version_when_none_was_published() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &advisory_response("vulnerable", 123, "high", "<2.0.0", "test", "GHSA-test-1111-2222"),
    )
    .create();
    let packument_mock = registry
        .mock("GET", "/vulnerable")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"time":{"1.0.0":"2020-01-01T00:00:00.000Z","unpublished":null}}"#)
        .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_eq!(output.status.code(), Some(1));
    let stdout = stdout(&output);
    assert!(
        stdout.contains("Patched versions") && stdout.contains("None"),
        "an unpublished patch renders as None:\n{stdout}",
    );
    assert!(
        !stdout.contains("(unknown)"),
        "unpublished must not render as the inference-failed fallback:\n{stdout}",
    );
    mock.assert();
    packument_mock.assert();
}

#[test]
fn audit_defaults_to_low_and_ignores_info_for_exit_code() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(
        &mut registry,
        &advisory_response("info-pkg", 502, "info", "*", "just some info", "GHSA-info-info-info"),
    )
    .create();
    write_audit_workspace(&workspace, &registry.url(), "");

    let output = pacquet
        .with_arg("audit")
        .output()
        .expect("run pacquet audit");

    assert_success(&output);
    assert_eq!(stdout(&output), "1 vulnerabilities found\nSeverity: 1 info\n");
    mock.assert();
}

#[test]
fn audit_rejects_unknown_subcommands() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    write_minimal_manifest(&workspace);

    let output = pacquet
        .with_arg("audit")
        .with_arg("unknown")
        .output()
        .expect("run pacquet audit");

    assert_failure(&output);
    assert!(stderr(&output).contains("ERR_PNPM_AUDIT_UNKNOWN_SUBCOMMAND"));
    assert!(stderr(&output).contains("Unknown audit subcommand: unknown"));
}

#[test]
fn audit_filter_audits_only_the_selected_projects() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(&mut registry, "{}")
        .match_body(Matcher::Json(serde_json::json!({ "minimist": ["1.2.0"] })))
        .create();
    write_two_project_audit_workspace(&workspace, &registry.url());

    let output = pacquet
        .with_arg("audit")
        .with_arg("--filter")
        .with_arg("project-b")
        .output()
        .expect("run pacquet audit");

    assert_success(&output);
    mock.assert();
}

#[test]
fn audit_filter_matching_no_project_skips_the_audit() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(&mut registry, "{}").expect(0).create();
    write_two_project_audit_workspace(&workspace, &registry.url());

    let output = pacquet
        .with_arg("audit")
        .with_arg("--filter")
        .with_arg("no-such-project")
        .output()
        .expect("run pacquet audit");

    assert_success(&output);
    assert!(
        stdout(&output).starts_with("No projects matched the filters in "),
        "stdout:\n{}",
        stdout(&output),
    );
    mock.assert();
}

#[test]
fn audit_filter_fails_when_a_selected_project_is_missing_from_the_lockfile() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let mut registry = mockito::Server::new();
    let mock = audit_mock(&mut registry, "{}").expect(0).create();
    write_two_project_audit_workspace(&workspace, &registry.url());
    let project_dir = workspace.join("packages/project-c");
    fs::create_dir_all(&project_dir).expect("create project dir");
    fs::write(project_dir.join("package.json"), r#"{"name":"project-c","version":"1.0.0"}"#)
        .expect("write project package.json");

    let output = pacquet
        .with_arg("audit")
        .with_arg("--filter")
        .with_arg("project-c")
        .output()
        .expect("run pacquet audit");

    assert_failure(&output);
    assert!(stderr(&output).contains("ERR_PNPM_AUDIT_MISSING_IMPORTERS"), "{}", stderr(&output));
    assert!(stderr(&output).contains("packages/project-c"), "{}", stderr(&output));
    mock.assert();
}

/// Build a fresh single-shot `pacquet` command bound to `workspace`, for
/// multi-step tests (install, then audit) that can't reuse the one-shot
/// command from [`CommandTempCwd`].
fn pnpm_cmd(workspace: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Command {
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .with_args(args)
}

fn audit_mock(registry: &mut mockito::Server, body: &str) -> mockito::Mock {
    registry
        .mock("POST", "/-/npm/v1/security/advisories/bulk")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
}

fn advisory_response(
    package: &str,
    id: u64,
    severity: &str,
    vulnerable_versions: &str,
    title: &str,
    ghsa: &str,
) -> String {
    let entry = advisory_entry(package, id, severity, vulnerable_versions, title, ghsa);
    format!("{{\n{entry}\n}}")
}

/// One `"<package>": [ … ]` member of a bulk-advisory response body, so a
/// test can serve advisories for several packages at once.
fn advisory_entry(
    package: &str,
    id: u64,
    severity: &str,
    vulnerable_versions: &str,
    title: &str,
    ghsa: &str,
) -> String {
    format!(
        r#"  "{package}": [
    {{
      "id": {id},
      "url": "https://github.com/advisories/{ghsa}",
      "title": "{title}",
      "severity": "{severity}",
      "vulnerable_versions": "{vulnerable_versions}",
      "cwe": []
    }}
  ]"#,
    )
}

/// Parse `workspace`'s `pnpm-workspace.yaml` and return the exact ignore
/// list: `audit.ignore` when it is set, as the reader prefers it, otherwise
/// `auditConfig.ignoreGhsas` (empty when both are absent).
fn saved_ignored_ghsas(workspace: &Path) -> Vec<String> {
    #[derive(Default, serde::Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    struct AuditLists {
        audit: Option<Audit>,
        audit_config: AuditConfig,
    }
    #[derive(Default, serde::Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    struct Audit {
        ignore: Option<Vec<String>>,
    }
    #[derive(Default, serde::Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    struct AuditConfig {
        ignore_ghsas: Vec<String>,
    }

    let text =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace manifest");
    let lists = serde_saphyr::from_str::<AuditLists>(&text).expect("parse pnpm-workspace.yaml");
    lists.audit.and_then(|audit| audit.ignore).unwrap_or(lists.audit_config.ignore_ghsas)
}

fn write_audit_workspace(workspace: &Path, registry_url: &str, workspace_yaml: &str) {
    write_audit_workspace_with_npmrc(
        workspace,
        &format!("registry={registry_url}/\n"),
        workspace_yaml,
    );
}

fn write_audit_workspace_with_npmrc(workspace: &Path, npmrc: &str, workspace_yaml: &str) {
    fs::write(workspace.join(".npmrc"), npmrc).expect("write .npmrc");
    fs::write(workspace.join("pnpm-workspace.yaml"), format!("fetchRetries: 0\n{workspace_yaml}"))
        .expect("write workspace manifest");
    fs::write(
        workspace.join("package.json"),
        r#"{"name":"audit-test","version":"1.0.0","dependencies":{"vulnerable":"1.0.0","moderate-pkg":"1.0.0","info-pkg":"1.0.0"},"devDependencies":{"dev-vulnerable":"1.0.0"},"optionalDependencies":{"optional-vulnerable":"1.0.0"}}"#,
    )
    .expect("write package.json");
    fs::write(
        workspace.join("pnpm-lock.yaml"),
        r"
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      vulnerable:
        specifier: '1.0.0'
        version: '1.0.0'
      moderate-pkg:
        specifier: '1.0.0'
        version: '1.0.0'
      info-pkg:
        specifier: '1.0.0'
        version: '1.0.0'
    devDependencies:
      dev-vulnerable:
        specifier: '1.0.0'
        version: '1.0.0'
    optionalDependencies:
      optional-vulnerable:
        specifier: '1.0.0'
        version: '1.0.0'

snapshots:

  vulnerable@1.0.0: {}

  moderate-pkg@1.0.0: {}

  info-pkg@1.0.0: {}

  dev-vulnerable@1.0.0: {}

  optional-vulnerable@1.0.0: {}
",
    )
    .expect("write lockfile");
}

/// A workspace whose `project-a` depends on `lodash` and `project-b` on
/// `minimist`, so a request body shows which projects were audited.
fn write_two_project_audit_workspace(workspace: &Path, registry_url: &str) {
    fs::write(workspace.join(".npmrc"), format!("registry={registry_url}/\n"))
        .expect("write .npmrc");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "fetchRetries: 0\npackages:\n  - packages/*\n",
    )
    .expect("write workspace manifest");
    fs::write(workspace.join("package.json"), r#"{"name":"root","private":true}"#)
        .expect("write package.json");
    for (project, dependency, version) in
        [("project-a", "lodash", "1.0.0"), ("project-b", "minimist", "1.2.0")]
    {
        let project_dir = workspace.join("packages").join(project);
        fs::create_dir_all(&project_dir).expect("create project dir");
        fs::write(
            project_dir.join("package.json"),
            format!(r#"{{"name":"{project}","version":"1.0.0","dependencies":{{"{dependency}":"{version}"}}}}"#),
        )
        .expect("write project package.json");
    }
    fs::write(
        workspace.join("pnpm-lock.yaml"),
        r"
lockfileVersion: '9.0'

importers:

  .: {}

  packages/project-a:
    dependencies:
      lodash:
        specifier: '1.0.0'
        version: '1.0.0'

  packages/project-b:
    dependencies:
      minimist:
        specifier: '1.2.0'
        version: '1.2.0'

packages:

  lodash@1.0.0:
    resolution: {integrity: sha512-YWJj}
  minimist@1.2.0:
    resolution: {integrity: sha512-YWJj}

snapshots:

  lodash@1.0.0: {}

  minimist@1.2.0: {}
",
    )
    .expect("write lockfile");
}

fn write_minimal_manifest(workspace: &Path) {
    fs::write(workspace.join("package.json"), r#"{"name":"audit-test","version":"1.0.0"}"#)
        .expect("write package.json");
}

fn nerf(registry_url: &str) -> &str {
    registry_url.strip_prefix("http:").expect("mockito registry uses http")
}

fn assert_success(output: &Output) {
    assert!(output.status.success(), "stderr:\n{}", stderr(output));
}

fn assert_failure(output: &Output) {
    assert!(!output.status.success(), "stdout:\n{}", stdout(output));
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

mod dependency_sources;

mod signatures;

mod deprecations;

mod engines;

mod fixes;

mod unused;

mod fix_update;
