#[cfg(unix)]
use crate::_utils::write_executable;
use crate::_utils::write_fake_bin;
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::CommandTempCwd,
    diagnostics::assert_diagnostic_contains,
};
use serde_json::json;
use std::{
    fs,
    io,
    process::Stdio,
    time::Duration,
};

/// `pnpm run <script>` looks up the named entry under
/// `scripts` in the workspace's `package.json` and spawns it via
/// the executor. A successful invocation should produce the side
/// effect declared by the script (here, creating a marker file)
/// and exit 0.
#[cfg(unix)]
#[test]
fn run_executes_declared_script() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest_path = workspace.join("package.json");
    let marker_path = workspace.join("marker.txt");
    // Path is double-quoted in the shell command so a tempdir
    // path containing a space (rare on Linux, common on macOS
    // under `/var/folders/...`) doesn't get split into two
    // `touch` arguments.
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": {
            "touch-marker": format!(r#"touch "{}""#, marker_path.display()),
        },
    })
    .to_string();
    fs::write(&manifest_path, manifest).expect("write package.json");

    pacquet
        .with_arg("run")
        .with_arg("touch-marker")
        .assert()
        .success();
    assert!(marker_path.exists(), "script should have created the marker file");

    drop(root);
}

/// Positional arguments after the script name flow through to the
/// spawned shell verbatim, joined by spaces. Mirrors
/// `pnpm run <script> -- <args>` minus the npm `--` separator
/// (pacquet does not require it).
#[cfg(unix)]
#[test]
fn run_passes_extra_arguments_to_the_script() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest_path = workspace.join("package.json");
    let marker_path = workspace.join("args.txt");
    // `printf %s "$1"` writes the first argument into the marker,
    // letting the assertion below pin the exact argument flow.
    // Inner sh redirect quotes the temp path so a space in the
    // path doesn't split the redirect target. Outer single
    // quotes wrap the inner command; the embedded double quote
    // around `{}` survives because it's inside the outer single
    // quotes.
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": {
            "echo-args": format!(
                r#"sh -c 'printf %s "$1" > "{}"' --"#,
                marker_path.display(),
            ),
        },
    })
    .to_string();
    fs::write(&manifest_path, manifest).expect("write package.json");

    pacquet
        .with_arg("run")
        .with_arg("echo-args")
        .with_arg("hello-world")
        .assert()
        .success();
    let written = fs::read_to_string(&marker_path).expect("read marker");
    assert_eq!(written, "hello-world");

    drop(root);
}

/// `pnpm run <script> -- <args>` forwards the separator, so an argument
/// shaped like an option of the script's own program reaches the script
/// instead of being claimed by it (pnpm/pnpm#13295). Asserts what the
/// script received rather than the echoed command line, and only the
/// main stage sees the arguments.
#[test]
fn run_forwards_the_separator_and_option_shaped_arguments() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    // A recorder file rather than an inlined `node -e` program, so no
    // path has to survive quoting into a JS string literal on either
    // platform. Same approach as the TypeScript test.
    fs::write(
        workspace.join("recordArgs.js"),
        "require('fs').writeFileSync('args.json', \
JSON.stringify(require('./args.json').concat([process.argv.slice(2)])), 'utf8')",
    )
    .expect("write recordArgs.js");
    fs::write(workspace.join("args.json"), "[]").expect("seed args.json");
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "test",
            "version": "0.0.0",
            "scripts": {
                "prefoo": "node recordArgs",
                "foo": "node recordArgs",
                "postfoo": "node recordArgs",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_args([
            "--config.enable-pre-post-scripts",
            "run",
            "foo",
            // A pnpm-settings-shaped token before the separator: the
            // pre-clap config pass must leave it for the script too
            // (pnpm/pnpm#13302), which `--other=1` alone would not catch.
            "--config.foo=bar",
            "arg",
            "--",
            "--other=1",
            "-s",
            "--if-present",
        ])
        .assert()
        .success();

    let recorded: Vec<Vec<String>> =
        serde_json::from_str(&fs::read_to_string(workspace.join("args.json")).expect("read args"))
            .expect("parse args.json");
    assert_eq!(
        recorded,
        vec![
            Vec::<String>::new(),
            vec![
                "--config.foo=bar".to_string(),
                "arg".to_string(),
                "--".to_string(),
                "--other=1".to_string(),
                "-s".to_string(),
                "--if-present".to_string(),
            ],
            Vec::<String>::new(),
        ],
    );

    drop(root);
}

/// A script shortcut forwards options that are also pnpm global options.
/// `--filter` must not turn `pnpm test` into a recursive workspace run
/// (`pnpm/pnpm#15217`).
#[test]
fn script_shortcuts_forward_global_options() {
    for shortcut in ["test", "start", "stop"] {
        for script_args in [
            &["--filter=Foo"][..],
            &["--filter", "Foo", "--reporter", "custom"],
            &["-r", "--help"],
            &["--", "--filter=Foo"],
            &[],
        ] {
            assert_shortcut_arguments(shortcut, script_args);
        }
    }
}

fn assert_shortcut_arguments(shortcut: &str, script_args: &[&str]) {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("recordArgs.js"),
        "require('fs').writeFileSync('args.json', JSON.stringify(process.argv.slice(2)), 'utf8')",
    )
    .expect("write recordArgs.js");
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "test",
            "version": "0.0.0",
            "scripts": {
                "test": "node recordArgs.js",
                "start": "node recordArgs.js",
                "stop": "node recordArgs.js",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("--dir")
        .with_arg(&workspace)
        .with_arg(shortcut)
        .with_args(script_args)
        .assert()
        .success();

    let recorded: Vec<String> =
        serde_json::from_str(&fs::read_to_string(workspace.join("args.json")).expect("read args"))
            .expect("parse args");
    assert_eq!(recorded, script_args, "{shortcut} {script_args:?}");

    drop(root);
}

/// `pnpm run start` with no `start` script and no `server.js` file fails
/// with `NO_SCRIPT_OR_SERVER`, matching pnpm's runLifecycleHook guard. (A
/// bare `node server.js` fallback would instead surface node's
/// "Cannot find module" error, so the assertion pins the pnpm message.)
#[test]
fn run_start_without_script_or_server_errors() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "build": "echo built" },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    let output = pacquet
        .with_arg("run")
        .with_arg("start")
        .output()
        .expect("spawn pacquet run");
    assert!(!output.status.success(), "run start without script or server.js must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_NO_SCRIPT_OR_SERVER")
            || stderr.contains("Missing script start or file server.js"),
        "should surface NO_SCRIPT_OR_SERVER:\n{stderr}",
    );

    drop(root);
}

/// An empty `start` script (`"start": ""`) is falsy in pnpm
/// (`!m.scripts.start`), so it falls back to the `node server.js` path
/// like a missing one, and with no `server.js` it must raise
/// `NO_SCRIPT_OR_SERVER` rather than silently exit 0.
#[test]
fn run_empty_start_script_hits_server_js_guard() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "start": "" },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    let output = pacquet
        .with_arg("run")
        .with_arg("start")
        .output()
        .expect("spawn pacquet run");
    assert!(!output.status.success(), "empty start without server.js must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_NO_SCRIPT_OR_SERVER")
            || stderr.contains("Missing script start or file server.js"),
        "should surface NO_SCRIPT_OR_SERVER:\n{stderr}",
    );

    drop(root);
}

/// <https://github.com/pnpm/pnpm/issues/4655>
#[test]
fn run_missing_script_hints_at_filter_after_script_name() {
    assert_filter_hint(&["--filter", "@local/b", "--watch"], "--filter");
    assert_filter_hint(&["-F", "@local/b"], "--filter");
    assert_filter_hint(&["-F@local/b"], "--filter");
    assert_filter_hint(&["--filter-prod=@local/b"], "--filter-prod");
}

/// A script name that would need quoting is replaced in the suggested
/// command, so pasting it cannot run shell syntax.
#[test]
fn run_missing_script_hint_does_not_echo_an_unsafe_script_name() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({ "name": "root", "version": "0.0.0" }).to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    let output = pacquet
        .with_args(["run", "$(touch pwned)", "--filter", "@local/b"])
        .output()
        .expect("spawn pacquet run");
    assert!(!output.status.success(), "a missing script must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_diagnostic_contains(&stderr, r#""pnpm --filter <selector> run <script>""#);

    drop(root);
}

/// The shorthand falls back to `exec` when no script matches, so the hint
/// belongs on `exec`'s error once no executable matches either.
#[test]
fn shorthand_missing_script_and_command_hints_at_filter_after_script_name() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({ "name": "root", "version": "0.0.0" }).to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    let output = pacquet
        .with_args(["categories", "--filter", "sitemaps"])
        .output()
        .expect("spawn pacquet categories");
    assert!(!output.status.success(), "a missing command must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_RECURSIVE_EXEC_FIRST_FAIL"),
        "should keep the exec error code:\n{stderr}",
    );
    assert_diagnostic_contains(&stderr, r#""pnpm --filter <selector> run categories""#);

    drop(root);
}

/// An executable that matches the name still runs and receives the filter
/// option as an argument.
#[test]
fn shorthand_runs_a_matching_bin_despite_a_trailing_filter() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({ "name": "root", "version": "0.0.0" }).to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");
    let echo_args = if cfg!(windows) { "bin-args %*" } else { r#"bin-args "$@""# };
    write_fake_bin(&workspace.join("node_modules/.bin"), "categories", echo_args);

    let output = pacquet
        .with_args(["categories", "--filter", "sitemaps"])
        .output()
        .expect("spawn pacquet categories");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "the bin must run:\n{output:?}");
    assert!(
        stdout.contains("bin-args --filter sitemaps"),
        "the bin must receive the filter option:\n{stdout}",
    );

    drop(root);
}

fn assert_filter_hint(script_args: &[&str], filter_option: &str) {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({ "name": "root", "version": "0.0.0" }).to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    let output = pacquet
        .with_args(["run", "build"])
        .with_args(script_args)
        .output()
        .expect("spawn pacquet run");
    assert!(!output.status.success(), "a missing script must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_NO_SCRIPT"), "should surface NO_SCRIPT:\n{stderr}");
    assert_diagnostic_contains(&stderr, &format!(r#""pnpm {filter_option} <selector> run build""#));
    assert!(
        !stderr.contains("@local/b"),
        "{script_args:?} should not echo the selector:\n{stderr}",
    );

    drop(root);
}

/// With `enablePrePostScripts`, `pnpm run <name>` also runs `pre<name>`
/// and `post<name>`. Driven here through the `PNPM_CONFIG_*` env overlay.
#[cfg(unix)]
#[test]
fn run_runs_pre_and_post_when_enabled() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let pre = workspace.join("pre.txt");
    let main = workspace.join("main.txt");
    let post = workspace.join("post.txt");
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": {
            "prebuild": format!(r#"touch "{}""#, pre.display()),
            "build": format!(r#"touch "{}""#, main.display()),
            "postbuild": format!(r#"touch "{}""#, post.display()),
        },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    pacquet
        .with_env("PNPM_CONFIG_ENABLE_PRE_POST_SCRIPTS", "true")
        .with_arg("run")
        .with_arg("build")
        .assert()
        .success();

    assert!(pre.exists(), "prebuild should have run");
    assert!(main.exists(), "build should have run");
    assert!(post.exists(), "postbuild should have run");

    drop(root);
}

/// With `ignoreScripts`, `pnpm run <name>` still runs `<name>` but skips
/// `pre<name>` and `post<name>`, as npm does.
#[cfg(unix)]
#[test]
fn run_skips_pre_and_post_with_ignore_scripts() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let pre = workspace.join("pre.txt");
    let main = workspace.join("main.txt");
    let post = workspace.join("post.txt");
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": {
            "prebuild": format!(r#"touch "{}""#, pre.display()),
            "build": format!(r#"touch "{}""#, main.display()),
            "postbuild": format!(r#"touch "{}""#, post.display()),
        },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    pacquet
        .with_env("PNPM_CONFIG_ENABLE_PRE_POST_SCRIPTS", "true")
        .with_env("PNPM_CONFIG_IGNORE_SCRIPTS", "true")
        .with_arg("run")
        .with_arg("build")
        .assert()
        .success();

    assert!(!pre.exists(), "prebuild must not run");
    assert!(main.exists(), "build should have run");
    assert!(!post.exists(), "postbuild must not run");

    drop(root);
}

/// A failing script's exit code becomes pacquet's exit code.
#[cfg_attr(target_os = "windows", ignore = "uses a POSIX shell `exit` builtin")]
#[test]
fn run_propagates_failing_script_exit_code() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "fail": "exit 5" },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    let output = pacquet
        .with_arg("run")
        .with_arg("fail")
        .output()
        .expect("spawn pacquet run");
    assert_eq!(output.status.code(), Some(5), "the script's exit code must propagate");

    drop(root);
}

/// Writing the lifecycle error to a stderr whose reader has exited must not
/// abort pnpm (pnpm/pnpm#16904).
#[cfg_attr(target_os = "windows", ignore = "uses a POSIX shell `exit` builtin")]
#[test]
fn run_failing_script_exit_code_survives_a_closed_stderr() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "fail": "exit 5" },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");
    let (stderr_reader, stderr_writer) = io::pipe().expect("create stderr pipe");
    drop(stderr_reader);

    let output = pacquet
        .with_arg("run")
        .with_arg("fail")
        .with_stderr(Stdio::from(stderr_writer))
        .output()
        .expect("spawn pacquet run");
    assert_eq!(output.status.code(), Some(5), "the script's exit code must propagate");

    drop(root);
}

#[cfg(unix)]
#[test]
fn run_names_the_signal_that_killed_the_script() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "test": "kill -9 $$" },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    let output = pacquet
        .with_arg("run")
        .with_arg("test")
        .output()
        .expect("spawn pacquet run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("[ELIFECYCLE] Command failed with signal SIGKILL."),
        "the lifecycle error should name the signal:\n{stderr}",
    );

    drop(root);
}

/// A script body with embedded quotes reaches the child untouched. On
/// Windows the default `cmd /d /s /c` path is `windows_verbatim_args`, so
/// the script must be appended with `raw_arg`; a plain `arg` would escape
/// the inner quotes and break `node -e "..."`. Runs everywhere (it is a
/// no-op risk on POSIX) but is load-bearing on Windows CI.
#[test]
fn run_preserves_embedded_quotes_in_script() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "say": r#"node -e "process.stdout.write('verbatim-ok')""# },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    let output = pacquet
        .with_arg("run")
        .with_arg("say")
        .output()
        .expect("spawn pacquet run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "the script must exit 0, got: {output:?}");
    assert!(stdout.contains("verbatim-ok"), "embedded quotes must survive; stdout: {stdout:?}");

    drop(root);
}

/// A `scriptShell` pointing at `cmd.exe` gets the same `/d /s /c` and
/// verbatim script as the default shell. With `-c`, `cmd.exe` would take
/// the `/c` inside `install/can-compile` as its own switch and try to run
/// `an-compile` (pnpm/pnpm#7181).
#[cfg(windows)]
#[test]
fn run_with_cmd_exe_script_shell_keeps_slash_c_inside_the_script() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "build": "node install/can-compile" },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");
    fs::create_dir(workspace.join("install")).expect("create install dir");
    fs::write(workspace.join("install/can-compile.js"), "process.stdout.write('can-compile-ran')")
        .expect("write can-compile.js");
    let cmd_exe =
        std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
    fs::write(workspace.join("pnpm-workspace.yaml"), format!("scriptShell: '{cmd_exe}'\n"))
        .expect("write pnpm-workspace.yaml");

    let output = pacquet
        .with_args(["run", "build"])
        .output()
        .expect("spawn pacquet run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "the script must exit 0, got: {output:?}");
    assert!(stdout.contains("can-compile-ran"), "stdout: {stdout:?}");

    drop(root);
}

/// A failing `test` script prints pnpm's stage-specific lifecycle error
/// (`Test failed. See above for more details.`) rather than the generic
/// exit-code line, matching reportLifecycleError's `test` special case.
#[cfg_attr(target_os = "windows", ignore = "uses a POSIX shell `exit` builtin")]
#[test]
fn run_failing_test_script_prints_test_failed_message() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "test": "exit 1" },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    let output = pacquet
        .with_arg("run")
        .with_arg("test")
        .output()
        .expect("spawn pacquet run");
    assert_eq!(output.status.code(), Some(1), "the script's exit code must propagate");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Test failed. See above for more details."),
        "test-stage failure should print pnpm's test message:\n{stderr}",
    );

    drop(root);
}

#[test]
fn top_level_fallback_runs_package_yaml_script_with_dir() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let fixtures = workspace.join("fixtures");
    fs::create_dir_all(&fixtures).expect("create fixtures dir");
    let marker = workspace.join("prepared.txt");
    fs::write(
        fixtures.join("package.yaml"),
        r#"name: fixtures
version: 0.0.0
scripts:
  prepareFixtures: node -e "require('fs').writeFileSync(process.env.MARKER_PATH, 'prepared')"
"#,
    )
    .expect("write package.yaml");

    pacquet
        .with_env("MARKER_PATH", marker.to_string_lossy().as_ref())
        .with_arg("--dir")
        .with_arg(&fixtures)
        .with_arg("prepareFixtures")
        .assert()
        .success();
    assert_eq!(fs::read_to_string(&marker).expect("read marker"), "prepared");

    drop(root);
}

/// `-s` ahead of a script name is `run`'s `--sequential`
/// (<https://github.com/pnpm/pnpm/issues/16446>).
#[test]
fn top_level_fallback_accepts_short_sequential_before_the_script() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let marker = workspace.join("linted.txt");
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "scripts": {
                "lint": r#"node -e "require('fs').writeFileSync(process.env.MARKER_PATH, 'linted')""#,
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_env("MARKER_PATH", marker.to_string_lossy().as_ref())
        .with_arg("-s")
        .with_arg("lint")
        .assert()
        .success();
    assert_eq!(fs::read_to_string(&marker).expect("read marker"), "linted");

    drop(root);
}

/// npm's `--prefix` is accepted as a spelling of `--dir`
/// (<https://github.com/pnpm/pnpm/issues/13583>), ahead of the
/// subcommand, where pnpm's own options live. Past the script name the
/// same token is the script's, so the script records what it received.
#[test]
fn prefix_selects_the_dir_before_the_subcommand_and_is_the_script_s_after_it() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let project = workspace.join("project");
    fs::create_dir_all(&project).expect("create project dir");
    let marker = workspace.join("ran.txt");
    fs::write(
        project.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            // The `--` keeps node from claiming a forwarded `--prefix` as
            // one of its own options.
            "scripts": {
                "test": r#"node -e "require('fs').writeFileSync(process.env.MARKER_PATH, process.argv.slice(1).join(' '))" --"#,
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_env("MARKER_PATH", marker.to_string_lossy().as_ref())
        .with_arg("--prefix")
        .with_arg(&project)
        .with_arg("run")
        .with_arg("test")
        .with_arg("--prefix")
        .with_arg("forwarded")
        .assert()
        .success();
    assert_eq!(fs::read_to_string(&marker).expect("read marker"), "--prefix forwarded");

    drop(root);
}

/// A mistyped top-level command falling back to `run` in a directory
/// without a manifest must surface the fallback's own missing-command
/// error, and the verify-deps-before-run gate (here on its `install`
/// action) must skip the directory rather than spawn an install that
/// has no manifest to work with.
#[test]
fn top_level_fallback_without_manifest_does_not_attempt_an_install() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    let output = pacquet
        .with_env("pnpm_config_verify_deps_before_run", "install")
        .with_args(["witch-definitely-not-a-binary", "10", "login"])
        .output()
        .expect("spawn pacquet");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDERR:\n{stderr}\n");
    assert!(!output.status.success(), "a mistyped command must fail");
    assert!(
        stderr.contains("witch-definitely-not-a-binary") && stderr.contains("not found"),
        "the failure must name the missing command, not come from a spawned install:\n{stderr}",
    );
    // `package.json` is included because an install in a manifest-less
    // directory would scaffold one before doing anything else.
    for side_effect in ["node_modules", "pnpm-lock.yaml", "package.json"] {
        assert!(
            !workspace.join(side_effect).exists(),
            "no install may run in a directory without a manifest, but {side_effect} appeared",
        );
    }

    drop(root);
}

/// With a non-silent reporter (the default, or e.g. `--reporter=ndjson`),
/// `pnpm run` echoes `$ <script>` to stderr before spawning the script.
/// Only `--reporter=silent` suppresses it.
#[cfg(unix)]
#[test]
fn run_echoes_script_to_stderr_when_reporter_not_silent() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "build": "true" },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    let output = pacquet
        .with_arg("--reporter=ndjson")
        .with_arg("run")
        .with_arg("build")
        .output()
        .expect("spawn pacquet run");
    assert!(output.status.success(), "the script should succeed");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("$ true"),
        "stderr should echo the script body with a `$ ` prefix:\n{stderr}",
    );

    drop(root);
}

/// `pnpm run start` with no `start` script and a `server.js` file
/// SUCCEEDS via the `node server.js` fallback. The fallback resolves
/// `node` against the inherited `PATH`, so the test prepends a fake
/// `node` shim (a shell script that writes a marker) to `PATH` and
/// verifies it was invoked with `server.js`.
#[cfg(unix)]
#[test]
fn run_start_falls_back_to_node_server_js_when_present() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "build": "echo built" },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");
    // `server.js` is probed in the same directory where the script
    // runs, which `CommandTempCwd` sets to the workspace for this case.
    fs::write(workspace.join("server.js"), "// placeholder").expect("write server.js");

    let shim_dir = workspace.join("shim");
    fs::create_dir_all(&shim_dir).expect("create shim dir");
    let marker = workspace.join("node-args.txt");
    // Shim writes its argv to the marker, letting the assertion pin
    // the exact `node server.js` invocation without needing real
    // node on PATH.
    write_executable(
        &shim_dir.join("node"),
        &format!("#!/bin/sh\nprintf %s \"$*\" > \"{}\"\n", marker.display()),
    );

    let existing_path = std::env::var("PATH").unwrap_or_default();
    let new_path = format!("{}:{}", shim_dir.display(), existing_path);
    pacquet
        .with_env("PATH", new_path)
        .with_arg("run")
        .with_arg("start")
        .assert()
        .success();

    let written = fs::read_to_string(&marker).expect("read marker");
    assert_eq!(written, "server.js");

    drop(root);
}

#[cfg(unix)]
#[test]
fn run_start_fallback_uses_dir_for_server_js_probe() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let project = workspace.join("project");
    fs::create_dir_all(&project).expect("create project");
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
    })
    .to_string();
    fs::write(project.join("package.json"), manifest).expect("write package.json");
    fs::write(project.join("server.js"), "// placeholder").expect("write server.js");

    let shim_dir = workspace.join("shim");
    fs::create_dir_all(&shim_dir).expect("create shim dir");
    let marker = workspace.join("node-cwd-and-args.txt");
    write_executable(
        &shim_dir.join("node"),
        &format!("#!/bin/sh\nprintf '%s\\n%s' \"$(pwd)\" \"$*\" > \"{}\"\n", marker.display()),
    );

    let existing_path = std::env::var("PATH").unwrap_or_default();
    let new_path = format!("{}:{}", shim_dir.display(), existing_path);
    std::process::Command::cargo_bin("pnpm")
        .expect("find pacquet binary")
        .with_current_dir(&workspace)
        .with_env("PATH", new_path)
        .with_arg("--dir")
        .with_arg(&project)
        .with_arg("start")
        .assert()
        .success();

    let written = fs::read_to_string(&marker).expect("read marker");
    let project = fs::canonicalize(project).expect("canonicalize project");
    assert_eq!(written, format!("{}\nserver.js", project.display()));

    drop(root);
}

/// `pnpm test` / `start` / `stop` name no command in pnpm; they reach
/// `run` through the `pnpm <script>` fallback, so every token after the
/// command name is the script's, a `--` separator and anything shaped
/// like a pnpm flag included.
#[cfg(unix)]
#[test]
fn script_shortcuts_forward_every_argument_to_the_script() {
    for (command, arguments, expected) in [
        ("test", &["--flag", "value"][..], "--flag value"),
        ("test", &["--", "--flag"][..], "-- --flag"),
        // `--if-present` and `-s` are pnpm's own flags on other commands;
        // for a shortcut they belong to the script.
        ("start", &["--if-present"][..], "--if-present"),
        ("stop", &["-s"][..], "-s"),
        ("stop", &["--", "--flag", "x"][..], "-- --flag x"),
    ] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        let marker = workspace.join("args.txt");
        write_executable(
            &workspace.join("record-args"),
            &format!("#!/bin/sh\nprintf '%s' \"$*\" > \"{}\"\n", marker.display()),
        );
        let manifest = json!({
            "name": "test",
            "version": "0.0.0",
            "scripts": { command: "./record-args" },
        })
        .to_string();
        fs::write(workspace.join("package.json"), manifest).expect("write package.json");

        pacquet
            .with_arg(command)
            .with_args(arguments)
            .assert()
            .success();

        let written = fs::read_to_string(&marker).expect("read marker");
        assert_eq!(written, expected, "command: {command} {arguments:?}");

        drop(root);
    }
}

/// `--no-bail` on a non-recursive `/pattern/` run lets every matched
/// script finish, even after a sibling exits non-zero, and then reports
/// the failures together as `ERR_PNPM_RUN_FAILED` with exit code 1. This
/// is the counterpart of
/// [`regexp_selected_scripts_cancel_siblings_after_failure`] and matches
/// pnpm 11 ([pnpm/pnpm#14718](https://github.com/pnpm/pnpm/issues/14718)).
/// The failing script is declared first so a sequential run has to keep
/// going past it.
fn assert_no_bail_lets_siblings_finish(workspace_concurrency: &str) {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "test",
            "version": "0.0.0",
            "scripts": {
                "check:fast-fail": r#"node -e "const fs = require('fs'); setTimeout(() => { fs.writeFileSync('fast-fail-finished', ''); process.exit(3); }, 100)""#,
                "check:slow-ok": r#"node -e "const fs = require('fs'); setTimeout(() => { fs.writeFileSync('slow-ok-finished', ''); process.exit(0); }, 1000)""#,
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    let output = assert_cmd::Command::from_std(pacquet)
        .args([workspace_concurrency, "--no-bail", "run", "/^check:/"])
        .timeout(Duration::from_mins(1))
        .assert()
        .code(1)
        .get_output()
        .clone();
    assert!(
        workspace.join("fast-fail-finished").exists(),
        "the failing script should still run to completion under --no-bail",
    );
    assert!(
        workspace.join("slow-ok-finished").exists(),
        "the slow sibling must not be cancelled under --no-bail",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_RUN_FAILED") && stderr.contains("Some scripts failed: 1 of 2"),
        "stderr should summarise the failed scripts, got: {stderr}",
    );
    assert!(stderr.contains("check:fast-fail: exit"), "got: {stderr}");
    assert!(!stderr.contains("check:slow-ok: exit"), "got: {stderr}");

    drop(root);
}

/// `shellEmulator` runs scripts in pacquet's own shell when `scriptShell`
/// is unset, which is what makes a script written for `sh` portable to
/// Windows. A configured `scriptShell` is spawned even when the emulator
/// is also enabled.
mod shell_emulator {
    use assert_cmd::prelude::*;
    use command_extra::CommandExtra;
    use pnpm_testing_utils_registry::bin::CommandTempCwd;
    use serde_json::json;
    use std::{
        fmt::Write as _,
        fs,
        path::Path,
    };

    fn write_project(workspace: &Path, scripts: &serde_json::Value, shell_emulator: bool) {
        write_configured_project(workspace, scripts, None, shell_emulator);
    }

    fn write_configured_project(
        workspace: &Path,
        scripts: &serde_json::Value,
        script_shell: Option<&Path>,
        shell_emulator: bool,
    ) {
        let manifest =
            json!({ "name": "test", "version": "0.0.0", "scripts": scripts }).to_string();
        fs::write(workspace.join("package.json"), manifest).expect("write package.json");
        let mut yaml = format!("shellEmulator: {shell_emulator}\n");
        if let Some(script_shell) = script_shell {
            let _ = writeln!(yaml, "scriptShell: '{}'", script_shell.display());
        }
        fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write pnpm-workspace.yaml");
    }

    #[test]
    fn runs_the_script_in_the_emulator() {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        write_project(&workspace, &json!({ "build": "echo emulated > marker.txt" }), true);

        pacquet
            .with_args(["run", "build"])
            .assert()
            .success();

        let marker =
            fs::read_to_string(workspace.join("marker.txt")).expect("read the script's output");
        assert_eq!(marker.trim(), "emulated");

        drop(root);
    }

    #[test]
    fn preserves_literal_arguments() {
        let args = [
            r"C:\Program Files\tool\",
            "",
            "'it''s'",
            r#"a"b"#,
            "$PNPM_QUOTING_TEST",
            "$(echo expanded)",
            "a;b",
            "*",
            "line\nbreak",
            "中文",
        ];

        for streamed in [false, true] {
            let CommandTempCwd { mut pacquet, root, workspace, .. } = CommandTempCwd::init();
            write_project(&workspace, &json!({ "record": "node record-args.cjs" }), true);
            fs::write(
                workspace.join("record-args.cjs"),
                "require('node:fs').writeFileSync('args.json', JSON.stringify(process.argv.slice(2)))",
            )
            .expect("write argument recorder");

            if streamed {
                pacquet =
                    pacquet.with_args(["--recursive", "--include-workspace-root", "--stream"]);
            }
            pacquet = pacquet
                .with_args(["run", "record"])
                .with_args(args)
                .with_env("PNPM_QUOTING_TEST", "expanded");
            pacquet.assert().success();

            let recorded: Vec<String> = serde_json::from_slice(
                &fs::read(workspace.join("args.json")).expect("read recorded arguments"),
            )
            .expect("parse recorded arguments");
            assert_eq!(recorded, args, "streamed: {streamed}");

            drop(root);
        }
    }

    #[test]
    fn without_the_setting_the_same_project_cannot_spawn_its_shell() {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        let missing_shell = workspace.join("no-such-shell");
        write_configured_project(
            &workspace,
            &json!({ "build": "echo emulated > marker.txt" }),
            Some(&missing_shell),
            false,
        );

        pacquet
            .with_args(["run", "build"])
            .assert()
            .failure();
        assert!(!workspace.join("marker.txt").exists(), "the script must not have run");

        drop(root);
    }

    #[test]
    fn propagates_a_failing_scripts_exit_code() {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        write_project(&workspace, &json!({ "fail": "exit 5" }), true);

        let output = pacquet
            .with_args(["run", "fail"])
            .output()
            .expect("spawn pacquet run");
        assert_eq!(output.status.code(), Some(5), "the script's exit code must propagate");

        drop(root);
    }

    #[test]
    fn a_missing_script_shell_fails_even_when_the_emulator_is_enabled() {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        let missing_shell = workspace.join("no-such-shell");
        write_configured_project(
            &workspace,
            &json!({ "build": "echo emulated > marker.txt" }),
            Some(&missing_shell),
            true,
        );

        let output = pacquet
            .with_args(["run", "build"])
            .output()
            .expect("spawn pacquet run");
        let stderr = String::from_utf8_lossy(&output.stderr);
        // miette wraps long words too, so a path can be split anywhere.
        let unwrap = |text: &str| -> String {
            text.chars()
                .filter(|&c| !c.is_whitespace() && c != '│')
                .collect()
        };
        let unwrapped = unwrap(&stderr);
        assert!(!output.status.success(), "got: {output:?}");
        assert!(
            unwrapped.contains(&unwrap("The configured scriptShell was not found"))
                && unwrapped.contains(&unwrap(&missing_shell.display().to_string())),
            "the error must name the configured scriptShell, got: {stderr}",
        );
        assert!(!workspace.join("marker.txt").exists(), "the script must not have run");

        drop(root);
    }

    #[test]
    #[cfg(unix)]
    fn configured_script_shell_runs_when_the_emulator_is_enabled() {
        use std::os::unix::fs::PermissionsExt;

        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        let shim = workspace.join("probe-shell.sh");
        fs::write(
            &shim,
            "#!/bin/sh\n\
             printf '%s\\n' \"$2\" >> \"$(dirname \"$0\")/shell-invocations.txt\"\n\
             exec /bin/sh -c \"$2\"\n",
        )
        .expect("write the probe shell");
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755))
            .expect("make the probe shell executable");
        write_configured_project(
            &workspace,
            &json!({ "build": "export FOO=from-bash" }),
            Some(&shim),
            true,
        );

        pacquet
            .with_args(["run", "build"])
            .assert()
            .success();

        let logged = fs::read_to_string(workspace.join("shell-invocations.txt"))
            .expect("read the probe shell's log");
        assert!(
            logged.contains("export FOO=from-bash"),
            "the configured shell must run the script, got {logged}",
        );

        drop(root);
    }
}

mod selection;

mod environment;

#[test]
fn run_resolves_commands_from_the_configured_modules_dir() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "modulesDir: vendor\n")
        .expect("write pnpm-workspace.yaml");
    let manifest = json!({
        "name": "test",
        "version": "0.0.0",
        "scripts": { "greet": "greet" },
    })
    .to_string();
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");

    for (modules_dir, marker) in [("vendor", "configured"), ("node_modules", "stale")] {
        write_fake_bin(&workspace.join(modules_dir).join(".bin"), "greet", marker);
    }

    let output = pacquet
        .with_args(["run", "greet"])
        .output()
        .expect("run pacquet run greet");
    dbg!(&output);
    assert!(output.status.success(), "pacquet run greet should succeed");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("configured"), "the configured modules dir must win: {stdout}");
    assert!(!stdout.contains("stale"), "node_modules/.bin must not win: {stdout}");

    drop(root);
}

#[test]
fn run_with_a_missing_script_shell_names_it() {
    for streamed in [false, true] {
        let CommandTempCwd { mut pacquet, root, workspace, .. } = CommandTempCwd::init();
        let manifest =
            json!({ "name": "test", "version": "0.0.0", "scripts": { "build": "echo built" } })
                .to_string();
        fs::write(workspace.join("package.json"), manifest).expect("write package.json");
        let missing_shell = workspace.join("no-such-shell");
        fs::write(
            workspace.join("pnpm-workspace.yaml"),
            format!("scriptShell: '{}'\n", missing_shell.display()),
        )
        .expect("write pnpm-workspace.yaml");

        if streamed {
            pacquet = pacquet.with_args(["--recursive", "--include-workspace-root", "--stream"]);
        }
        let output = pacquet
            .with_args(["run", "build"])
            .output()
            .expect("spawn pacquet run");
        let stderr = String::from_utf8_lossy(&output.stderr);
        // miette wraps the report at the terminal width, splitting the temp path.
        let unwrapped: String = stderr
            .chars()
            .filter(|&c| !c.is_whitespace() && c != '│')
            .collect();
        assert!(!output.status.success(), "streamed: {streamed}, got: {output:?}");
        assert!(
            unwrapped.contains("TheconfiguredscriptShellwasnotfound")
                && unwrapped.contains(&missing_shell.display().to_string()),
            "streamed: {streamed}, the error must name the configured scriptShell, got: {stderr}",
        );

        drop(root);
    }
}

/// A command that runs a script reports `run-script`, the name npm and pnpm 11
/// put in `npm_command`: `pnpm run <script>`, a shortcut like `pnpm test`, and
/// the bare `pnpm <script>` fallback, and a built-in like `pnpm clean` that a
/// same-named script replaces all run one.
#[test]
fn run_exports_the_command_to_scripts() {
    let script = r#"node -e "require('fs').writeFileSync('npm-command.txt', process.env.npm_command ?? 'unset')""#;
    for args in [&["run", "dev"][..], &["test"][..], &["dev"][..], &["clean"][..]] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        let manifest = json!({
            "name": "test",
            "version": "0.0.0",
            "scripts": { "dev": script, "test": script, "clean": script },
        })
        .to_string();
        fs::write(workspace.join("package.json"), manifest).expect("write package.json");

        pacquet
            .with_args(args)
            .assert()
            .success();

        let value =
            fs::read_to_string(workspace.join("npm-command.txt")).expect("read npm-command.txt");
        assert_eq!(value, "run-script", "{args:?}");

        drop(root);
    }
}
