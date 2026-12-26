use command_extra::CommandExtra;

use super::{
    EXEC_NODE_VERSION,
    assert_failure,
    assert_success,
    output_text,
    run,
    stderr,
    stdout,
    write_runtime,
};
use pnpm_testing_utils_registry::{
    bin::CommandTempCwd,
    diagnostics::assert_diagnostic_contains as assert_contains,
};

#[test]
fn dev_engines_runtime_with_on_fail_error_reports_a_node_version_mismatch() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "node", "version": "99999.0.0", "onFail": "error",
        }),
    );

    let output = run(pacquet, root.path(), &EXEC_NODE_VERSION);

    assert_failure(&output);
    let stderr = stderr(&output);
    assert_contains(&stderr, "ERR_PNPM_BAD_RUNTIME_VERSION");
    assert_contains(&stderr, "This project requires Node.js 99999.0.0");
}

#[test]
fn dev_engines_runtime_with_on_fail_warn_warns_about_a_node_version_mismatch() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "node", "version": "99999.0.0", "onFail": "warn",
        }),
    );

    let output = run(pacquet, root.path(), &EXEC_NODE_VERSION);

    assert_success(&output);
    assert_contains(&stderr(&output), "This project requires Node.js 99999.0.0");
    assert!(!stdout(&output).contains("99999.0.0"), "the warning leaked into stdout");
}

#[test]
fn a_runtime_mismatch_warning_keeps_a_printed_value_alone_on_stdout() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "node", "version": "99999.0.0", "onFail": "warn",
        }),
    );

    let output = run(pacquet, root.path(), &["cache", "path"]);

    assert_success(&output);
    assert_contains(&stderr(&output), "This project requires Node.js 99999.0.0");
    assert_eq!(stdout(&output).lines().count(), 1, "stdout:\n{}", stdout(&output));
}

#[test]
fn loglevel_error_hides_the_runtime_mismatch_warning() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "node", "version": "99999.0.0", "onFail": "warn",
        }),
    );

    let output = run(pacquet, root.path(), &["--loglevel=error", "cache", "path"]);

    assert_success(&output);
    assert!(!output_text(&output).contains("99999.0.0"), "unexpected mention of the pinned range");
}

#[test]
fn dev_engines_runtime_with_on_fail_ignore_is_not_checked() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "node", "version": "99999.0.0", "onFail": "ignore",
        }),
    );

    let output = run(pacquet, root.path(), &EXEC_NODE_VERSION);

    assert_success(&output);
    assert!(!output_text(&output).contains("99999.0.0"), "unexpected mention of the pinned range");
}

#[test]
fn engines_runtime_is_checked_too() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "engines",
        &serde_json::json!({
            "name": "node", "version": "99999.0.0", "onFail": "error",
        }),
    );

    let output = run(pacquet, root.path(), &EXEC_NODE_VERSION);

    assert_failure(&output);
    assert_contains(&stderr(&output), "This project requires Node.js 99999.0.0");
}

#[test]
fn an_invalid_node_version_range_fails_with_the_runtime_on_fail_hint() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "node", "version": "invalid range", "onFail": "error",
        }),
    );

    let output = run(pacquet, root.path(), &EXEC_NODE_VERSION);

    assert_failure(&output);
    let stderr = stderr(&output);
    assert_contains(&stderr, "ERR_PNPM_INVALID_RUNTIME_VERSION_RANGE");
    assert_contains(
        &stderr,
        "This project requires an invalid Node.js version range: invalid range",
    );
    assert_contains(&stderr, "--runtime-on-fail=ignore");
}

#[test]
fn an_invalid_deno_version_range_names_deno() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "deno", "version": "invalid range", "onFail": "error",
        }),
    );

    let output = run(pacquet, root.path(), &EXEC_NODE_VERSION);

    assert_failure(&output);
    assert_contains(
        &stderr(&output),
        "This project requires an invalid Deno version range: invalid range",
    );
}

#[test]
fn an_invalid_bun_version_range_names_bun() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "bun", "version": "invalid range", "onFail": "error",
        }),
    );

    let output = run(pacquet, root.path(), &EXEC_NODE_VERSION);

    assert_failure(&output);
    assert_contains(
        &stderr(&output),
        "This project requires an invalid Bun version range: invalid range",
    );
}

#[test]
fn a_runtime_without_a_version_range_fails() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "node", "onFail": "error",
        }),
    );

    let output = run(pacquet, root.path(), &EXEC_NODE_VERSION);

    assert_failure(&output);
    let stderr = stderr(&output);
    assert_contains(&stderr, "ERR_PNPM_MISSING_RUNTIME_VERSION_RANGE");
    assert_contains(
        &stderr,
        "This project requires a Node.js runtime but does not specify a version range",
    );
}

#[test]
fn a_runtime_missing_from_the_system_fails_with_its_own_code() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "bun", "version": "1.0.0", "onFail": "error",
        }),
    );
    let empty_path = root.path().join("empty-path");
    std::fs::create_dir(&empty_path).expect("create an empty PATH directory");

    let output = run(pacquet.with_env("PATH", &empty_path), root.path(), &EXEC_NODE_VERSION);

    assert_failure(&output);
    let stderr = stderr(&output);
    assert_contains(&stderr, "ERR_PNPM_RUNTIME_NOT_FOUND");
    assert_contains(
        &stderr,
        "This project requires Bun 1.0.0, but Bun was not found on the system",
    );
}

#[test]
fn runtime_array_entries_are_checked_beyond_the_first_one() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!([
            { "name": "node", "version": "*", "onFail": "error" },
            { "name": "deno", "version": "invalid range", "onFail": "error" },
        ]),
    );

    let output = run(pacquet, root.path(), &EXEC_NODE_VERSION);

    assert_failure(&output);
    assert_contains(
        &stderr(&output),
        "This project requires an invalid Deno version range: invalid range",
    );
}

#[test]
fn runtime_on_fail_ignore_bypasses_the_manifest_on_fail() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "node", "version": "99999.0.0", "onFail": "error",
        }),
    );

    let output = run(
        pacquet,
        root.path(),
        &[
            "--config.verify-deps-before-run=false",
            "--config.runtime-on-fail=ignore",
            "exec",
            "node",
            "--version",
        ],
    );

    assert_success(&output);
    assert!(!output_text(&output).contains("99999.0.0"), "unexpected mention of the pinned range");
}

#[test]
fn a_failing_runtime_check_does_not_block_the_version_output() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_runtime(
        &workspace,
        "devEngines",
        &serde_json::json!({
            "name": "node", "version": "99999.0.0", "onFail": "error",
        }),
    );

    let output = run(pacquet, root.path(), &["--version"]);

    assert_success(&output);
    assert_eq!(stdout(&output).trim(), pnpm_config::PNPM_VERSION);
}
