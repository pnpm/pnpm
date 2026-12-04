//! Recursive-exec integration tests.
//!
//! `pacquet exec` spawns its command directly unless `-c` puts it through
//! the platform shell, so the commands here are `node` invocations rather
//! than the POSIX programs Windows has none of.

#[cfg(unix)]
use crate::_utils::terminal::{
    Terminal,
    spawn_without_terminal,
};
use crate::_utils::{
    CHILD_DEADLINE,
    wait_for_child,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::CommandTempCwd,
    command_env::CommandTestExt,
};
use serde_json::{
    Value,
    json,
};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    process::{
        Command,
        Stdio,
    },
};

/// Write a `pnpm-workspace.yaml` listing `names` as packages, plus a
/// `package.json` per name under its own subdirectory of `workspace`.
fn write_workspace(workspace: &Path, names: &[&str]) {
    let packages = names
        .iter()
        .map(|name| format!("  - {name}"))
        .collect::<Vec<_>>();
    let workspace_yaml = format!("packages:\n{}\n", packages.join("\n"));
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml)
        .expect("write pnpm-workspace.yaml");
    for name in names {
        let dir = workspace.join(name);
        fs::create_dir_all(&dir).expect("create project dir");
        let manifest = json!({ "name": name, "version": "1.0.0" });
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    }
}

/// Map each summary entry to `(basename, status)` so assertions don't
/// depend on the absolute tempdir path used as the key.
fn summary_statuses(workspace: &Path) -> HashMap<String, String> {
    let contents =
        fs::read_to_string(workspace.join("pnpm-exec-summary.json")).expect("read summary file");
    let value: Value = serde_json::from_str(&contents).expect("parse summary file");
    value["executionStatus"]
        .as_object()
        .expect("executionStatus is an object")
        .iter()
        .map(|(prefix, entry)| {
            let basename = Path::new(prefix)
                .file_name()
                .expect("prefix has a basename")
                .to_string_lossy()
                .into_owned();
            let status = entry["status"]
                .as_str()
                .expect("status is a string")
                .to_string();
            (basename, status)
        })
        .collect()
}

/// `pacquet exec` arguments that create `relative_path` as an empty file:
/// the portable stand-in for `touch`, which Windows has no program for.
fn marker_args(relative_path: &str) -> [String; 3] {
    [
        "node".to_owned(),
        "-e".to_owned(),
        format!("require('fs').writeFileSync('{relative_path}', '')"),
    ]
}

/// The probe sits at the workspace root while `pacquet exec` runs with a
/// project directory as its cwd, hence the `..` the returned arguments
/// reach it through.
fn write_exec_probe(workspace: &Path, file: &str, source: &str) -> [String; 2] {
    fs::write(workspace.join(file), source).expect("write the exec probe");
    ["node".to_owned(), format!("../{file}")]
}

/// The opening of an order-log probe: `name` is the project directory's
/// own name, and `log()` appends it to the log the tests read back.
const ORDER_PROBE_PRELUDE: &str = r"const fs = require('fs')
const name = require('path').basename(process.cwd())
const log = () => fs.appendFileSync('../order.log', name + '\n')
";

/// Names the file [`write_concurrency_probe`] writes, so the two move
/// together.
const CONCURRENCY_PROBE_ARGS: [&str; 2] = ["node", "../track-concurrency.cjs"];

/// `mkdir` is the lock each run claims its slot with, because it fails
/// rather than succeeding twice.
///
/// The claim is sampled repeatedly rather than once, because two runs
/// whose starts are further apart than a single sampling delay still
/// overlap, and one sample apiece can fall either side of that overlap.
fn write_concurrency_probe(workspace: &Path) {
    fs::write(
        workspace.join("track-concurrency.cjs"),
        r"const fs = require('fs')
const path = require('path')
const marker = path.join('..', 'active-' + path.basename(process.cwd()))
fs.mkdirSync(marker)
const until = Date.now() + 600
const sample = () => {
  const active = fs.readdirSync('..').filter((entry) => entry.startsWith('active-'))
  if (active.length >= 2) fs.writeFileSync('../saw-parallel', '')
  if (active.length > 2) fs.writeFileSync('../exceeded-concurrency', '')
  if (Date.now() < until) setTimeout(sample, 20)
  else fs.rmdirSync(marker)
}
setTimeout(sample, 20)
",
    )
    .expect("write concurrency probe");
}

/// Each run waits, for up to 30 seconds, until `count` runs are running at
/// once, and writes `all-running` when they are.
fn write_all_running_probe(workspace: &Path, count: usize) -> [String; 2] {
    let source = format!(
        r"const fs = require('fs')
const path = require('path')
const marker = path.join('..', 'running-' + path.basename(process.cwd()))
fs.mkdirSync(marker)
const deadline = Date.now() + 30000
const poll = () => {{
  const running = fs.readdirSync('..').filter((entry) => entry.startsWith('running-'))
  if (running.length === {count}) fs.writeFileSync('../all-running', '')
  else if (!fs.existsSync('../all-running') && Date.now() < deadline) return setTimeout(poll, 20)
  fs.rmdirSync(marker)
}}
poll()
",
    );
    write_exec_probe(workspace, "await-all-running.cjs", &source)
}

/// A program that records its own process group and its parent's, for
/// the one test whose subject is POSIX process groups.
#[cfg(unix)]
fn process_group_probe() -> &'static str {
    r#"child_group=$(ps -o pgid= -p $$ | tr -d ' ')
parent_group=$(ps -o pgid= -p $PPID | tr -d ' ')
printf "%s %s\n" "$child_group" "$parent_group" > ../process-groups.txt"#
}

/// `pacquet -r exec <command>` runs the command once in every workspace
/// project, each with cwd == its own package root, so a marker written at
/// a relative path lands inside each package directory.
#[test]
fn recursive_exec_runs_command_in_every_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2", "project-3"]);

    pacquet
        .with_arg("-r")
        .with_arg("exec")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    for name in ["project-1", "project-2", "project-3"] {
        assert!(
            workspace
                .join(name)
                .join("ran.txt")
                .exists(),
            "{name} should have run the command in its own directory",
        );
    }

    drop(root);
}

#[test]
fn recursive_exec_checks_node_engines_against_each_projects_runtime() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - project-1\n  - project-2\nengineStrict: true\n",
    )
    .expect("write workspace settings");
    for (name, version) in [("project-1", "22.20.0"), ("project-2", "24.0.0")] {
        fs::write(
            workspace.join(name).join("package.json"),
            json!({
                "name": name,
                "version": "1.0.0",
                "engines": { "node": version },
                "devEngines": { "runtime": { "name": "node", "version": version, "onFail": "download" } },
            })
            .to_string(),
        )
        .expect("write project manifest");
    }

    pacquet
        .with_args(["exec", "-r"])
        .with_args([
            "node".to_owned(),
            "-e".to_owned(),
            "require('fs').writeFileSync('runtime.txt', process.version)".to_owned(),
        ])
        .assert()
        .success();

    assert_eq!(fs::read_to_string(workspace.join("project-1/runtime.txt")).unwrap(), "v22.20.0");
    assert_eq!(fs::read_to_string(workspace.join("project-2/runtime.txt")).unwrap(), "v24.0.0");
    drop(root);
}

/// pnpm's own options are parsed up to the command name, so `-r` after the
/// `exec` keyword still selects every project rather than reaching the
/// command.
#[test]
fn recursive_exec_accepts_its_options_after_the_exec_keyword() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);

    pacquet
        .with_arg("exec")
        .with_arg("-r")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    for name in ["project-1", "project-2"] {
        assert!(
            workspace
                .join(name)
                .join("ran.txt")
                .exists(),
            "{name} should have run the command in its own directory",
        );
    }

    drop(root);
}

/// No symlink involved: `PWD` still points at the project directory the
/// command runs in, not at the workspace root pacquet was invoked from
/// ([pnpm/pnpm#1550](https://github.com/pnpm/pnpm/issues/1550)).
#[test]
#[cfg(unix)]
fn recursive_exec_sets_pwd_to_each_project_dir() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1"]);

    pacquet
        .with_arg("-r")
        .with_arg("exec")
        .with_args(write_exec_probe(
            &workspace,
            "pwd-probe.cjs",
            "require('fs').writeFileSync('pwd.txt', process.env.PWD)\n",
        ))
        .assert()
        .success();

    let pwd = fs::read_to_string(workspace.join("project-1/pwd.txt")).expect("read recorded PWD");
    let expected =
        dunce::canonicalize(&workspace).expect("canonicalize workspace").join("project-1");
    assert_eq!(pwd, expected.to_string_lossy().as_ref(), "PWD should be the project directory");

    drop(root);
}

/// A project reached through a symlink keeps its logical path as the
/// command's `PWD`: shells report the path the workspace lists, not the
/// resolved target ([pnpm/pnpm#1550](https://github.com/pnpm/pnpm/issues/1550)).
#[test]
#[cfg(unix)]
fn recursive_exec_sets_pwd_to_logical_path_of_symlinked_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - linked\n")
        .expect("write pnpm-workspace.yaml");
    fs::create_dir_all(workspace.join("real")).expect("create real project dir");
    fs::write(
        workspace.join("real/package.json"),
        json!({ "name": "linked-project", "version": "1.0.0" }).to_string(),
    )
    .expect("write package.json");
    std::os::unix::fs::symlink("real", workspace.join("linked")).expect("symlink project dir");

    pacquet
        .with_arg("-r")
        .with_arg("exec")
        .with_args(write_exec_probe(
            &workspace,
            "pwd-probe.cjs",
            "require('fs').writeFileSync('pwd.txt', process.env.PWD)\n",
        ))
        .assert()
        .success();

    let pwd = fs::read_to_string(workspace.join("linked/pwd.txt")).expect("read recorded PWD");
    // The workspace root is canonicalized before discovery, so the
    // logical path builds on the canonical root.
    let expected = dunce::canonicalize(&workspace).expect("canonicalize workspace").join("linked");
    assert_eq!(
        pwd,
        expected.to_string_lossy().as_ref(),
        "PWD should be the symlinked path, not the resolved one",
    );

    drop(root);
}

/// A single filtered command cannot run alongside a sibling, so at a
/// terminal it stays in pacquet's own process group: a child moved into
/// its own group is stopped the moment it reads from the terminal.
///
/// Unix-only by subject rather than by harness, as is its no-terminal
/// counterpart below. POSIX process groups are what both tests read, and
/// Windows governs terminal access through console process groups
/// instead, so the guarantee wants its own tests there rather than a port
/// of these.
#[test]
#[cfg(unix)]
fn filtered_exec_keeps_single_command_in_foreground_process_group() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);

    let terminal = Terminal::open();
    let mut process = terminal.spawn_foreground(pacquet.with_args([
        "--filter",
        "project-1",
        "exec",
        "sh",
        "-c",
        process_group_probe(),
    ]));
    let status = process.wait().expect("wait for pacquet");
    assert!(status.success(), "pacquet should succeed on the terminal");

    let (child_group, parent_group) = read_process_groups(&workspace);
    assert_eq!(
        child_group, parent_group,
        "the child must share pacquet's process group to keep reading the terminal",
    );

    drop(root);
}

/// Without a terminal nothing but pacquet signals the command, and the
/// shell running it may not pass a signal on, so the command gets a
/// process group of its own for pacquet to address.
#[test]
#[cfg(unix)]
fn filtered_exec_without_a_terminal_gives_the_command_its_own_process_group() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);

    let mut process = spawn_without_terminal(pacquet.with_args([
        "--filter",
        "project-1",
        "exec",
        "sh",
        "-c",
        process_group_probe(),
    ]));
    let status = process.wait().expect("wait for pacquet");
    assert!(status.success(), "pacquet should succeed without a terminal");

    let (child_group, parent_group) = read_process_groups(&workspace);
    assert_ne!(
        child_group, parent_group,
        "the child must lead a process group of its own for relayed signals",
    );

    drop(root);
}

#[cfg(unix)]
fn read_process_groups(workspace: &Path) -> (String, String) {
    let groups =
        fs::read_to_string(workspace.join("process-groups.txt")).expect("read process groups");
    let mut fields = groups.split_whitespace();
    let child_group = fields.next().expect("child process group");
    let parent_group = fields.next().expect("parent process group");
    (child_group.to_string(), parent_group.to_string())
}

#[test]
fn recursive_exec_respects_workspace_concurrency() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2", "project-3"]);
    write_concurrency_probe(&workspace);

    pacquet
        .with_args(["--workspace-concurrency=2", "-r", "exec"])
        .with_args(CONCURRENCY_PROBE_ARGS)
        .assert()
        .success();

    assert!(workspace.join("saw-parallel").exists(), "two commands should overlap");
    assert!(
        !workspace.join("exceeded-concurrency").exists(),
        "no more than two commands should overlap",
    );

    drop(root);
}

#[test]
fn recursive_exec_accepts_infinite_workspace_concurrency() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2", "project-3"]);
    let probe = write_all_running_probe(&workspace, 3);

    pacquet
        .with_args(["--workspace-concurrency=Infinity", "-r", "exec"])
        .with_args(probe)
        .assert()
        .success();

    assert!(
        workspace.join("all-running").exists(),
        "Infinity should run all three commands at once",
    );

    drop(root);
}

#[test]
fn recursive_exec_no_sort_makes_reverse_and_resume_no_ops() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["z-first", "m-middle", "a-last"]);

    pacquet
        .with_args([
            "--workspace-concurrency=1",
            "--no-sort",
            "--reverse",
            "--resume-from=m-middle",
            "-r",
            "exec",
        ])
        .with_args(write_exec_probe(
            &workspace,
            "order-probe.cjs",
            &format!("{ORDER_PROBE_PRELUDE}log()\n"),
        ))
        .assert()
        .success();

    // `--no-sort` disregards ordering entirely, so there is no graph for
    // `--reverse` to turn around or for `--resume-from` to skip the
    // anchor's dependencies in; both are no-ops, exactly as in pnpm.
    let order = fs::read_to_string(workspace.join("order.log")).expect("read order log");
    assert_eq!(order, "a-last\nm-middle\nz-first\n");

    drop(root);
}

#[test]
fn parallel_recursive_exec_has_no_workspace_concurrency_cap() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2", "project-3"]);
    let probe = write_all_running_probe(&workspace, 3);

    pacquet
        .with_args(["--parallel", "exec"])
        .with_args(probe)
        .assert()
        .success();

    assert!(
        workspace.join("all-running").exists(),
        "--parallel should run all three commands at once",
    );

    drop(root);
}

/// `pacquet -r --filter <name> exec <command>` runs the command only in
/// the `--filter`-selected project. Threads `config.filter` through the
/// recursive exec dispatch.
#[test]
fn recursive_exec_filter_selects_only_matching_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2", "project-3"]);

    pacquet
        .with_arg("-r")
        .with_arg("--filter")
        .with_arg("project-1")
        .with_arg("exec")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    assert!(
        workspace
            .join("project-1")
            .join("ran.txt")
            .exists(),
        "the selected project-1 should run the command",
    );
    for name in ["project-2", "project-3"] {
        assert!(
            !workspace
                .join(name)
                .join("ran.txt")
                .exists(),
            "{name} is not selected by --filter and must not run",
        );
    }

    drop(root);
}

/// A bare `--filter` (no `-r`) enters recursive mode CLI-wide, matching
/// pnpm's `parse-cli-args` promotion: the command runs only in the
/// selected project even though `-r` was never passed.
#[test]
fn filter_without_recursive_flag_enters_recursive_exec() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);

    pacquet
        .with_arg("--filter")
        .with_arg("project-1")
        .with_arg("exec")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    assert!(
        workspace
            .join("project-1")
            .join("ran.txt")
            .exists(),
        "the selected project-1 should run the command",
    );
    assert!(
        !workspace
            .join("project-2")
            .join("ran.txt")
            .exists(),
        "a bare --filter (no -r) should still scope the exec to the selection",
    );

    drop(root);
}

/// A `[<since>]` changed-packages selector scopes a recursive `exec` to
/// the projects the git diff touches.
#[test]
fn recursive_exec_diff_selector_selects_changed_projects() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .with_args(args)
            .with_current_dir(&workspace)
            .output()
            .expect("spawn git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr),
        );
    };
    pnpm_testing_utils_registry::git_repo::init_isolated_repo(&workspace);
    git(&["add", "."]);
    git(&["commit", "-m", "base"]);
    fs::write(workspace.join("project-1").join("changed.js"), "").expect("write changed file");
    git(&["add", "."]);
    git(&["commit", "-m", "change project-1"]);

    pacquet
        .with_arg("-r")
        .with_arg("--filter")
        .with_arg("[HEAD~1]")
        .with_arg("exec")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    assert!(
        workspace
            .join("project-1")
            .join("ran.txt")
            .exists(),
        "the changed project-1 should run the command",
    );
    assert!(
        !workspace
            .join("project-2")
            .join("ran.txt")
            .exists(),
        "the unchanged project-2 must stay outside the selection",
    );

    drop(root);
}

/// Under `--no-fail-if-no-match`, a `--filter` that matches no project is
/// a no-op: recursive exec exits 0, prints pnpm's empty-selection notice,
/// and writes no summary even with `--report-summary`, matching pnpm's
/// main-dispatch exit-0 for an empty selection, rather than erroring on
/// `--resume-from` or emitting an empty summary.
#[test]
fn recursive_exec_filter_no_match_is_a_noop() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);

    let assert = pacquet
        .with_arg("-r")
        .with_arg("--filter")
        .with_arg("does-not-exist")
        .with_arg("--no-fail-if-no-match")
        .with_arg("exec")
        .with_arg("--report-summary")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout);
    assert!(stdout.contains("No projects matched the filters in"), "stdout: {stdout}");

    for name in ["project-1", "project-2"] {
        assert!(
            !workspace
                .join(name)
                .join("ran.txt")
                .exists(),
            "no project is selected, so {name} should not run",
        );
    }
    assert!(
        !workspace.join("pnpm-exec-summary.json").exists(),
        "an empty selection should not write a summary file",
    );

    drop(root);
}

#[test]
fn recursive_exec_silent_suppresses_no_match_notice() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);

    for flag in ["--silent", "--reporter=ndjson"] {
        let assert = Command::cargo_bin("pnpm")
            .expect("find pacquet binary")
            .with_current_dir(&workspace)
            .with_arg("-r")
            .with_arg("--filter")
            .with_arg("does-not-exist")
            .with_arg("--no-fail-if-no-match")
            .with_arg(flag)
            .with_arg("exec")
            .with_args(marker_args("ran.txt"))
            .assert()
            .success();
        let stdout = String::from_utf8_lossy(&assert.get_output().stdout);
        assert!(!stdout.contains("No projects matched the filters in"), "stdout: {stdout}");
    }

    drop(root);
}

/// `failIfNoMatch` is on by default but judges only the selectors the user
/// gave. A recursive exec in a workspace whose only project is the root
/// leaves the root out and selects nothing, and still exits 0.
#[test]
fn recursive_exec_without_a_filter_selecting_nothing_succeeds() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages: []\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(workspace.join("package.json"), json!({ "name": "root" }).to_string())
        .expect("write root package.json");

    pacquet
        .with_arg("-r")
        .with_arg("exec")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();
    assert!(!workspace.join("ran.txt").exists(), "the root project is left out");

    drop(root);
}

/// A selector an `updateConfig` hook names is judged like a `--filter`,
/// even when it reads the same as the `{.}...` selector pnpm adds to an
/// install by itself.
#[test]
fn recursive_exec_fails_when_a_hook_filter_matches_nothing() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1"]);
    fs::write(
        workspace.join(".pnpmfile.mjs"),
        "export const hooks = { updateConfig: config => ({ ...config, filter: ['{.}...'] }) }\n",
    )
    .expect("write updateConfig hook");

    let output = pacquet
        .with_arg("-r")
        .with_arg("exec")
        .with_args(marker_args("ran.txt"))
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("No projects matched the filters in"), "stdout: {stdout}");

    drop(root);
}

/// `--report-summary` writes `pnpm-exec-summary.json` with a `passed`
/// entry for every project.
#[test]
fn recursive_exec_report_summary_records_every_package_status() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);

    pacquet
        .with_arg("-r")
        .with_arg("exec")
        .with_arg("--report-summary")
        .with_args(["node", "-e", ""])
        .assert()
        .success();

    let statuses = summary_statuses(&workspace);
    assert_eq!(statuses.get("project-1").map(String::as_str), Some("passed"));
    assert_eq!(statuses.get("project-2").map(String::as_str), Some("passed"));

    drop(root);
}

#[test]
fn recursive_exec_bail_cancels_in_flight_processes() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["a-slow-1", "b-fails", "c-slow-2", "z-queued"]);

    // The failure waits for both marks first, so both slow probes are in
    // flight before bail cancels them.
    let probe = write_exec_probe(
        &workspace,
        "bail-probe.cjs",
        r"const fs = require('fs')
const name = require('path').basename(process.cwd())
const mark = () => fs.writeFileSync('ran.txt', '')
if (name === 'a-slow-1' || name === 'c-slow-2') {
  mark()
  setTimeout(() => process.exit(0), Number(process.env.HOLD_MS))
} else if (name === 'b-fails') {
  const poll = () => {
    if (fs.existsSync('../a-slow-1/ran.txt') && fs.existsSync('../c-slow-2/ran.txt')) {
      process.exit(1)
    }
    setTimeout(poll, 10)
  }
  poll()
} else {
  mark()
}
",
    );

    // The exec ending is the proof: these probes stop only when cancelled,
    // and pnpm waits for the commands it started.
    let hold_ms = (CHILD_DEADLINE * 2).as_millis();
    let stderr_path = workspace.join("exec.stderr");
    let mut run = pacquet
        .with_args(["--workspace-concurrency=3", "--no-sort", "--report-summary", "-r", "exec"])
        .with_args(probe)
        .with_env("HOLD_MS", hold_ms.to_string())
        .with_stdout(Stdio::null())
        .with_stderr(fs::File::create(&stderr_path).expect("create the exec output").into())
        .spawn()
        .expect("spawn pacquet");
    let status = wait_for_child(&mut run);
    let stderr = fs::read_to_string(&stderr_path).expect("read the exec output");
    eprintln!("STDERR:\n{stderr}\n");
    assert!(!status.success(), "the failing project should fail the exec");
    for name in ["a-slow-1", "c-slow-2"] {
        assert!(
            workspace
                .join(name)
                .join("ran.txt")
                .exists(),
            "{name} must have started, or a `running` summary entry proves nothing",
        );
    }

    let statuses = summary_statuses(&workspace);
    dbg!(&statuses);
    assert_eq!(statuses.get("a-slow-1").map(String::as_str), Some("running"));
    assert_eq!(statuses.get("b-fails").map(String::as_str), Some("failure"));
    assert_eq!(statuses.get("c-slow-2").map(String::as_str), Some("running"));
    assert_eq!(statuses.get("z-queued").map(String::as_str), Some("queued"));
    assert!(
        !workspace
            .join("z-queued")
            .join("ran.txt")
            .exists(),
    );

    drop(root);
}

/// With `--no-bail`, a failing command runs in every project and the
/// invocation still ends with a non-zero exit (the recursive-fail error).
#[test]
fn recursive_exec_no_bail_runs_all_then_fails() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2", "project-3"]);

    let output = pacquet
        .with_arg("-r")
        .with_arg("exec")
        .with_arg("--no-bail")
        .with_arg("-c")
        .with_arg(r#"node -e "require('fs').writeFileSync('ran.txt', '')" && exit 1"#)
        .output()
        .expect("spawn pacquet -r exec");

    assert!(!output.status.success(), "a failing command must surface a non-zero exit");
    for name in ["project-1", "project-2", "project-3"] {
        assert!(
            workspace
                .join(name)
                .join("ran.txt")
                .exists(),
            "--no-bail should still run {name} despite earlier failures",
        );
    }

    drop(root);
}

/// With one workspace task in flight, execution stops at the first failing
/// project, so at least one project never runs.
#[test]
fn recursive_exec_bail_stops_at_first_failure() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2", "project-3"]);

    let output = pacquet
        .with_arg("--workspace-concurrency=1")
        .with_arg("-r")
        .with_arg("exec")
        .with_arg("-c")
        .with_arg(r#"node -e "require('fs').writeFileSync('ran.txt', '')" && exit 1"#)
        .output()
        .expect("spawn pacquet -r exec");

    assert!(!output.status.success(), "a failing command must surface a non-zero exit");
    let ran = ["project-1", "project-2", "project-3"]
        .into_iter()
        .filter(|name| {
            workspace
                .join(name)
                .join("ran.txt")
                .exists()
        })
        .count();
    assert!(ran < 3, "bail should stop before every project runs, but {ran}/3 ran");

    drop(root);
}

/// A settings-only `pnpm-workspace.yaml` (no `packages:`) enumerates the
/// root project only; it must not recursively pick up vendored fixture
/// packages.
#[test]
fn recursive_exec_settings_only_workspace_enumerates_root_only() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "root", "version": "1.0.0" }).to_string(),
    )
    .expect("write root package.json");
    fs::write(workspace.join("pnpm-workspace.yaml"), "allowBuilds:\n  esbuild: false\n")
        .expect("write settings-only workspace manifest");

    let nested = workspace.join("test-e2e/fixtures/vendor/preact/.cache/10.10.2");
    fs::create_dir_all(&nested).expect("create vendored package dir");
    fs::write(
        nested.join("package.json"),
        json!({ "name": "preact", "version": "10.10.2" }).to_string(),
    )
    .expect("write vendored package.json");

    pacquet
        .with_arg("-r")
        .with_arg("exec")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    assert!(workspace.join("ran.txt").exists(), "root project should run the command");
    assert!(
        !nested.join("ran.txt").exists(),
        "settings-only workspace manifests must not recursively enumerate vendored packages",
    );

    drop(root);
}

/// Port of upstream's `pnpm exec --recursive --no-reporter-hide-prefix
/// prints prefixes` (`exec/commands/test/exec.logs.ts`). `exec` labels
/// its output with the package name and a `(exec)` stage.
#[test]
fn no_reporter_hide_prefix_labels_each_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);

    let output = pacquet
        .with_args([
            "-r",
            "--no-reporter-hide-prefix",
            "--config.verify-deps-before-run=false",
            "exec",
            "echo",
            "hello",
        ])
        .output()
        .expect("run exec");
    assert!(output.status.success(), "prefixed exec failed: {output:?}");
    assert_eq!(
        sorted_lines(&output.stdout),
        [
            "project-1 (exec): Done",
            "project-1 (exec): hello",
            "project-2 (exec): Done",
            "project-2 (exec): hello",
        ],
    );

    drop(root);
}

/// A `{<dir>}` selector matches the directory as a glob, so it selects the
/// project living in that directory and not the ones nested below it.
#[test]
fn a_dir_selector_selects_the_project_in_that_dir() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["nested", "nested/inner"]);

    pacquet
        .with_arg("-r")
        .with_arg("--filter")
        .with_arg("{nested}")
        .with_arg("exec")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    assert!(workspace.join("nested/ran.txt").exists(), "the project at {{nested}} should run");
    assert!(
        !workspace.join("nested/inner/ran.txt").exists(),
        "a project below {{nested}} is not selected by the glob match",
    );

    drop(root);
}

/// Port of upstream's `pnpm exec --recursive does not print prefixes by
/// default`: unlike `run`, `exec` inherits the terminal unless the user
/// turns the hiding off explicitly. `--stream` does not change that.
#[test]
fn recursive_exec_inherits_stdio_by_default() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1", "project-2"]);

    for extra in [[].as_slice(), ["--stream"].as_slice(), ["--reporter-hide-prefix"].as_slice()] {
        let mut args = vec!["-r", "--config.verify-deps-before-run=false"];
        args.extend_from_slice(extra);
        args.extend_from_slice(&["exec", "echo", "hello"]);
        let output = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&workspace)
            .without_ambient_pnpm_config()
            .with_args(args)
            .output()
            .expect("run exec");
        assert!(output.status.success(), "exec failed with {extra:?}: {output:?}");
        assert_eq!(sorted_lines(&output.stdout), ["hello", "hello"]);
    }

    drop(root);
}

/// Sorted so a test does not depend on the order the projects finish in.
fn sorted_lines(stdout: &[u8]) -> Vec<String> {
    let stdout = String::from_utf8_lossy(stdout);
    eprintln!("STDOUT:\n{stdout}\n");
    let mut lines = stdout
        .trim()
        .lines()
        .map(str::to_string)
        .collect::<Vec<_>>();
    lines.sort();
    lines
}

/// A directory selector reaches the glob matcher through the relative-path
/// form, which is the only way a `{a,b}` alternative survives selector
/// parsing: the `{...}` selector form cannot hold a nested `}`.
#[test]
fn a_relative_dir_selector_expands_brace_alternatives() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["packages/pkg-a", "packages/pkg-b", "packages/pkg-c"]);

    pacquet
        .with_arg("-r")
        .with_arg("--filter")
        .with_arg("./packages/pkg-{a,c}")
        .with_arg("exec")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    assert!(workspace.join("packages/pkg-a/ran.txt").exists(), "pkg-a is an alternative");
    assert!(workspace.join("packages/pkg-c/ran.txt").exists(), "pkg-c is an alternative");
    assert!(!workspace.join("packages/pkg-b/ran.txt").exists(), "pkg-b is not an alternative");

    drop(root);
}

/// Under `legacyDirFiltering` the selector includes the project in the
/// named directory and the projects below it.
#[test]
fn legacy_dir_filtering_selects_the_dir_and_its_subtree() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["nested", "nested/inner", "nested-other"]);
    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
        .expect("read pnpm-workspace.yaml");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("{workspace_yaml}legacyDirFiltering: true\n"),
    )
    .expect("write pnpm-workspace.yaml");

    pacquet
        .with_arg("-r")
        .with_arg("--filter")
        .with_arg("{nested}")
        .with_arg("exec")
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    assert!(
        workspace.join("nested/inner/ran.txt").exists(),
        "the project below {{nested}} should run under legacyDirFiltering",
    );
    assert!(
        workspace.join("nested/ran.txt").exists(),
        "the subtree match includes the directory it starts from",
    );
    assert!(
        !workspace.join("nested-other/ran.txt").exists(),
        "a shared directory-name prefix does not select a sibling project",
    );

    drop(root);
}

/// The `!{<workspace-root>}` selector a recursive `run` / `exec` generates
/// is pnpm's own, so `legacyDirFiltering` must not reach it: read as a
/// subtree match it would exclude every project in the workspace.
#[test]
fn legacy_dir_filtering_leaves_the_generated_root_exclusion_alone() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1"]);
    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
        .expect("read pnpm-workspace.yaml");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("{workspace_yaml}legacyDirFiltering: true\n"),
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "root", "version": "1.0.0" }).to_string(),
    )
    .expect("write the root package.json");

    pacquet
        .with_args(["-r", "--config.verify-deps-before-run=false", "exec"])
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    assert!(
        workspace.join("project-1/ran.txt").exists(),
        "the workspace projects should run under legacyDirFiltering",
    );
    assert!(
        !workspace.join("ran.txt").exists(),
        "the workspace root is still excluded from a recursive exec",
    );

    drop(root);
}

/// The `{<workspace-root>}` selector `--workspace-root` generates is pnpm's
/// own as well: read as a subtree match it would run the command throughout
/// the workspace, instead of only at its root.
#[test]
fn legacy_dir_filtering_leaves_the_generated_root_inclusion_alone() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(&workspace, &["project-1"]);
    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
        .expect("read pnpm-workspace.yaml");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("{workspace_yaml}legacyDirFiltering: true\n"),
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "root", "version": "1.0.0" }).to_string(),
    )
    .expect("write the root package.json");

    pacquet
        .with_args(["-r", "--workspace-root", "--config.verify-deps-before-run=false", "exec"])
        .with_args(marker_args("ran.txt"))
        .assert()
        .success();

    assert!(
        workspace.join("ran.txt").exists(),
        "--workspace-root should select the workspace root under legacyDirFiltering",
    );
    assert!(
        !workspace.join("project-1/ran.txt").exists(),
        "--workspace-root selects the root alone, not the projects below it",
    );

    drop(root);
}

/// Write projects with explicit manifests (workspace dependencies and
/// all), for the graph-shaped scenarios below.
fn write_workspace_manifests(workspace: &Path, manifests: &[(&str, Value)]) {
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

/// The failure that blocked the dependent is already counted; the skipped
/// dependent must not turn one failure into two.
#[test]
fn recursive_exec_no_bail_skips_dependents_of_a_failed_command() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace_manifests(
        &workspace,
        &[
            (
                "project-a",
                json!({
                    "name": "project-a",
                    "version": "1.0.0",
                    "dependencies": { "project-b": "workspace:*" },
                }),
            ),
            ("project-b", json!({ "name": "project-b", "version": "1.0.0" })),
            ("project-c", json!({ "name": "project-c", "version": "1.0.0" })),
        ],
    );

    let output = pacquet
        .with_args(["--no-bail", "-r", "exec", "--report-summary"])
        .with_args(write_exec_probe(
            &workspace,
            "order-probe.cjs",
            &format!("{ORDER_PROBE_PRELUDE}if (name === 'project-b') process.exit(1)\nlog()\n"),
        ))
        .output()
        .expect("run recursive exec");
    assert!(!output.status.success(), "the failed project must fail the run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed in 1 packages"), "one failure, not two: {stderr}");

    let order = fs::read_to_string(workspace.join("order.log")).expect("read order log");
    assert_eq!(order, "project-c\n");
    let statuses = summary_statuses(&workspace);
    assert_eq!(statuses.get("project-a").map(String::as_str), Some("skipped"));
    assert_eq!(statuses.get("project-b").map(String::as_str), Some("failure"));
    assert_eq!(statuses.get("project-c").map(String::as_str), Some("passed"));

    drop(root);
}

/// Only the anchor's transitive dependencies are skipped; a project
/// unrelated to the anchor still runs.
#[test]
fn recursive_exec_resume_from_skips_only_the_anchors_dependencies() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace_manifests(
        &workspace,
        &[
            ("project-1", json!({ "name": "project-1", "version": "1.0.0" })),
            (
                "project-2",
                json!({
                    "name": "project-2",
                    "version": "1.0.0",
                    "dependencies": { "project-1": "workspace:*" },
                }),
            ),
            (
                "project-3",
                json!({
                    "name": "project-3",
                    "version": "1.0.0",
                    "dependencies": { "project-1": "workspace:*" },
                }),
            ),
            ("project-4", json!({ "name": "project-4", "version": "1.0.0" })),
        ],
    );

    pacquet
        .with_args(["--workspace-concurrency=1", "--resume-from=project-3", "-r", "exec"])
        .with_args(write_exec_probe(
            &workspace,
            "order-probe.cjs",
            &format!("{ORDER_PROBE_PRELUDE}log()\n"),
        ))
        .assert()
        .success();

    let order = fs::read_to_string(workspace.join("order.log")).expect("read order log");
    let mut lines: Vec<&str> = order.lines().collect();
    lines.sort_unstable();
    assert_eq!(lines, ["project-2", "project-3", "project-4"]);

    drop(root);
}

#[test]
fn recursive_exec_resumes_from_exactly_the_projects_that_passed_before_a_failure() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace_manifests(
        &workspace,
        &[
            ("dependency", json!({ "name": "dependency", "version": "1.0.0" })),
            (
                "anchor",
                json!({
                    "name": "anchor",
                    "version": "1.0.0",
                    "dependencies": { "dependency": "workspace:*" },
                }),
            ),
            ("completed", json!({ "name": "completed", "version": "1.0.0" })),
        ],
    );
    fs::write(workspace.join("fail"), "").expect("write failure marker");
    let probe = write_exec_probe(
        &workspace,
        "order-probe.cjs",
        &format!(
            "{ORDER_PROBE_PRELUDE}log()\nif (name === 'dependency' && fs.existsSync('../fail')) process.exit(1)\n",
        ),
    );

    pacquet
        .with_args(["--no-bail", "--workspace-concurrency=1", "-r", "exec"])
        .with_args(probe.clone())
        .assert()
        .failure();
    let first_run = fs::read_to_string(workspace.join("order.log")).expect("read first run");
    let mut first_projects: Vec<&str> = first_run.lines().collect();
    first_projects.sort_unstable();
    assert_eq!(first_projects, ["completed", "dependency"]);

    fs::remove_file(workspace.join("fail")).expect("remove failure marker");
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["--workspace-concurrency=1", "--resume-from=anchor", "-r", "exec"])
        .with_args(probe)
        .assert()
        .success();

    let order = fs::read_to_string(workspace.join("order.log")).expect("read resumed run");
    assert!(order.ends_with("dependency\nanchor\n"), "unfinished dependency must rerun: {order}");
    assert_eq!(
        order
            .lines()
            .filter(|project| *project == "completed")
            .count(),
        1,
    );

    drop(root);
}

/// Under the default `link-workspace-packages: false`, `app`'s `^1.0.0`
/// range is not a workspace edge on its own; an override pointing it at
/// the sibling makes `app...` select `lib` too.
#[test]
fn dependency_selector_follows_an_override_to_a_workspace_sibling() {
    for override_key in ["lib", "app>lib"] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        write_workspace(&workspace, &["app", "lib", "other"]);
        let app_manifest =
            json!({ "name": "app", "version": "1.0.0", "dependencies": { "lib": "^1.0.0" } });
        fs::write(workspace.join("app/package.json"), app_manifest.to_string())
            .expect("write app/package.json");
        let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
            .expect("read pnpm-workspace.yaml");
        fs::write(
            workspace.join("pnpm-workspace.yaml"),
            format!("{workspace_yaml}overrides:\n  '{override_key}': 'workspace:*'\n"),
        )
        .expect("write pnpm-workspace.yaml");

        pacquet
            .with_arg("--filter")
            .with_arg("app...")
            .with_arg("exec")
            .with_args(marker_args("ran.txt"))
            .assert()
            .success();

        for (name, selected) in [("app", true), ("lib", true), ("other", false)] {
            assert_eq!(
                workspace
                    .join(name)
                    .join("ran.txt")
                    .exists(),
                selected,
                "{name} selected with override key {override_key}",
            );
        }

        drop(root);
    }
}
