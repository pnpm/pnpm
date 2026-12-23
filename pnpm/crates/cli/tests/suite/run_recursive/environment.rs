#[cfg(unix)]
use super::process_group_probe;
use super::{
    CONCURRENCY_PROBE_COMMAND,
    write_concurrency_probe,
    write_node_bin,
    write_workspace,
};
#[cfg(unix)]
use crate::_utils::{
    terminal::Terminal,
    wait_for_child,
};
use crate::_utils::{
    wait_for_marker_script,
    write_marker_script,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::json;
use std::fs;

/// A per-task `concurrency: 1` serializes the scripts just as firmly as a
/// dependency chain does, so at a terminal they must stay in pacquet's
/// process group too, the scheduler never has two of them in flight to
/// keep apart.
///
/// Unix-only by subject: the assertion compares POSIX process groups,
/// which Windows has no counterpart for, pnpm keeps a script's children
/// in a job object there instead.
#[cfg(unix)]
#[test]
fn task_concurrency_of_one_keeps_scripts_in_the_foreground_process_group() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = |name: &str| {
        json!({
            "name": name,
            "version": "1.0.0",
            "scripts": { "build": process_group_probe() },
        })
    };
    write_workspace(
        &workspace,
        &[
            ("project-1", manifest("project-1")),
            ("project-2", manifest("project-2")),
            ("project-3", manifest("project-3")),
        ],
    );
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        concat!(
            "packages:\n",
            "  - project-1\n",
            "  - project-2\n",
            "  - project-3\n",
            "tasks:\n",
            "  build:\n",
            "    concurrency: 1\n",
        ),
    )
    .expect("write task settings");

    let terminal = Terminal::open();
    let mut process = terminal.spawn_foreground(pacquet.with_args(["-r", "run", "build"]));
    let status = process.wait().expect("wait for pacquet");
    assert!(status.success(), "pacquet should succeed on the terminal");

    let groups =
        fs::read_to_string(workspace.join("process-groups.txt")).expect("read process groups");
    let mut lines = groups.lines();
    let parent_group = lines
        .next()
        .map(str::split_whitespace)
        .and_then(|mut words| words.nth(1))
        .expect("parent process group")
        .to_string();
    for line in groups.lines() {
        let child_group = line
            .split_whitespace()
            .next()
            .expect("child process group");
        assert_eq!(
            child_group, parent_group,
            "every serialized script must share pacquet's process group",
        );
    }
    assert_eq!(groups.lines().count(), 3, "every project should have run");

    drop(root);
}

/// Scripts that run at once each lead a process group that is not the
/// terminal's foreground group, so one reading the terminal would be
/// stopped and never finish.
#[cfg(unix)]
#[test]
fn concurrent_scripts_do_not_read_the_terminal() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = |name: &str| {
        json!({
            "name": name,
            "version": "1.0.0",
            "scripts": { "build": "node ../read-stdin.cjs" },
        })
    };
    write_workspace(
        &workspace,
        &[("project-1", manifest("project-1")), ("project-2", manifest("project-2"))],
    );
    fs::write(
        workspace.join("read-stdin.cjs"),
        "\
const fs = require('fs')
let input = 'open'
process.stdin.on('end', () => { input = 'ended' })
process.stdin.resume()
setTimeout(() => {
  fs.writeFileSync('stdin.txt', `${Boolean(process.stdin.isTTY)} ${input}`)
  process.exit(0)
}, 200)
",
    )
    .expect("write the standard input probe");

    let terminal = Terminal::open();
    let mut process = terminal.spawn_foreground(pacquet.with_args([
        "--workspace-concurrency=2",
        "-r",
        "run",
        "build",
    ]));
    let status = wait_for_child(&mut process);
    assert!(status.success(), "pacquet should succeed on the terminal");

    for project in ["project-1", "project-2"] {
        let input = fs::read_to_string(workspace.join(project).join("stdin.txt"))
            .expect("read what the script saw");
        assert_eq!(input, "false open", "{project}: is a terminal, state of the input");
    }

    drop(root);
}

#[test]
fn recursive_run_respects_workspace_concurrency() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = |name: &str| {
        json!({
            "name": name,
            "version": "1.0.0",
            "scripts": { "build": CONCURRENCY_PROBE_COMMAND },
        })
    };
    write_workspace(
        &workspace,
        &[
            ("project-1", manifest("project-1")),
            ("project-2", manifest("project-2")),
            ("project-3", manifest("project-3")),
        ],
    );
    write_concurrency_probe(&workspace);

    pacquet
        .with_args(["--workspace-concurrency=2", "-r", "run", "build"])
        .assert()
        .success();

    assert!(workspace.join("saw-parallel").exists(), "two scripts should overlap");
    assert!(
        !workspace.join("exceeded-concurrency").exists(),
        "no more than two scripts should overlap",
    );

    drop(root);
}

#[test]
fn recursive_run_respects_task_concurrency() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = |name: &str| {
        json!({
            "name": name,
            "version": "1.0.0",
            "scripts": { "build": "node ../track-task-concurrency.cjs" },
        })
    };
    write_workspace(
        &workspace,
        &[
            ("project-1", manifest("project-1")),
            ("project-2", manifest("project-2")),
            ("project-3", manifest("project-3")),
        ],
    );
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        concat!(
            "packages:\n",
            "  - project-1\n",
            "  - project-2\n",
            "  - project-3\n",
            "tasks:\n",
            "  build:\n",
            "    concurrency: 1\n",
        ),
    )
    .expect("write task settings");
    // `mkdirSync` is the lock: it throws rather than succeeding twice, so
    // a second task running at the same time records that it overlapped.
    fs::write(
        workspace.join("track-task-concurrency.cjs"),
        r"const fs = require('fs')
let ownsLock = false
try {
  fs.mkdirSync('../build-active')
  ownsLock = true
} catch {
  fs.writeFileSync('../exceeded-task-concurrency', '')
}
setTimeout(() => {
  fs.writeFileSync('ran.txt', '')
  if (ownsLock) fs.rmdirSync('../build-active')
}, 200)
",
    )
    .expect("write task concurrency probe");

    pacquet
        .with_args(["--workspace-concurrency=3", "-r", "run", "build"])
        .assert()
        .success();

    assert!(
        !workspace.join("exceeded-task-concurrency").exists(),
        "only one build task should run at a time",
    );
    for name in ["project-1", "project-2", "project-3"] {
        assert!(
            workspace
                .join(name)
                .join("ran.txt")
                .exists(),
            "{name} should have run",
        );
    }

    drop(root);
}

/// Without a workspace-level loader, recursive run preloads the `.pnp.cjs`
/// belonging to each selected project rather than resolving once from the
/// invocation directory.
#[test]
fn recursive_run_preloads_each_project_pnp_loader() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let manifest = |name: &str| {
        json!({
            "name": name,
            "version": "1.0.0",
            "scripts": { "build": "node -e 0" },
        })
    };
    write_workspace(
        &workspace,
        &[("project-1", manifest("project-1")), ("project-2", manifest("project-2"))],
    );
    for name in ["project-1", "project-2"] {
        fs::write(
            workspace.join(name).join(".pnp.cjs"),
            "require('fs').writeFileSync('pnp-loader-ran.txt', '')",
        )
        .expect("write project PnP loader");
    }

    pacquet
        .with_args(["-r", "run", "build"])
        .assert()
        .success();

    for name in ["project-1", "project-2"] {
        assert!(
            workspace
                .join(name)
                .join("pnp-loader-ran.txt")
                .exists(),
            "{name} should preload its own PnP loader",
        );
    }

    drop(root);
}

#[test]
fn parallel_before_run_starts_selected_projects_concurrently() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let waits_for_peer = |name: &str, peer: &str| {
        json!({
            "name": name,
            "version": "1.0.0",
            "scripts": {
                // Announces itself, then waits for its peer to do the
                // same. Only overlapping runs see each other's marker, so
                // a serialized pair times out and fails.
                "build": format!(
                    "{} && {}",
                    write_marker_script(&format!("../{name}.started")),
                    wait_for_marker_script(&format!("../{peer}.started")),
                ),
            },
        })
    };
    write_workspace(
        &workspace,
        &[
            ("project-1", waits_for_peer("project-1", "project-2")),
            ("project-2", waits_for_peer("project-2", "project-1")),
        ],
    );

    pacquet
        .with_arg("-r")
        .with_arg("--filter=./project-*")
        .with_arg("--parallel")
        .with_arg("run")
        .with_arg("build")
        .assert()
        .success();

    assert!(
        workspace.join("project-1.started").exists(),
        "project-1 should start while project-2 is waiting",
    );
    assert!(
        workspace.join("project-2.started").exists(),
        "project-2 should start while project-1 is waiting",
    );

    drop(root);
}

fn write_commitlint_bins(workspace: &std::path::Path, names: &[&str]) {
    for name in names {
        let bin_dir = workspace
            .join(name)
            .join("node_modules")
            .join(".bin");
        write_node_bin(
            &bin_dir,
            "commitlint",
            "require('fs').writeFileSync('bin-ran.txt', process.argv.slice(2).join(' '))\n",
        );
    }
}

#[test]
fn top_level_fallback_execs_local_bin_recursively_when_no_project_has_the_script() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[
            ("project-1", json!({ "name": "project-1", "version": "1.0.0", "scripts": {} })),
            ("project-2", json!({ "name": "project-2", "version": "1.0.0", "scripts": {} })),
        ],
    );
    write_commitlint_bins(&workspace, &["project-1", "project-2"]);

    pacquet
        .with_args(["-r", "commitlint", "--edit", "msg"])
        .assert()
        .success();

    for name in ["project-1", "project-2"] {
        let ran = fs::read_to_string(workspace.join(name).join("bin-ran.txt"))
            .unwrap_or_else(|err| panic!("{name} local binary should have run: {err}"));
        assert_eq!(ran, "--edit msg", "{name} local binary should get the arguments");
    }

    drop(root);
}

#[test]
fn top_level_fallback_with_filter_execs_local_bin_in_the_selected_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[
            ("project-1", json!({ "name": "project-1", "version": "1.0.0" })),
            ("project-2", json!({ "name": "project-2", "version": "1.0.0" })),
        ],
    );
    write_commitlint_bins(&workspace, &["project-1", "project-2"]);

    pacquet
        .with_args(["--filter", "project-1", "commitlint", "--edit"])
        .assert()
        .success();

    let ran = fs::read_to_string(workspace.join("project-1").join("bin-ran.txt"))
        .expect("the selected project's local binary should have run");
    assert_eq!(ran, "--edit");
    assert!(
        !workspace
            .join("project-2")
            .join("bin-ran.txt")
            .exists(),
        "a project outside the filter must not run the binary",
    );

    drop(root);
}

#[test]
fn top_level_fallback_execs_local_bin_despite_a_tasks_cycle_through_the_command() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[(
            "project-1",
            json!({ "name": "project-1", "version": "1.0.0", "scripts": { "lint": "echo lint" } }),
        )],
    );
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        concat!(
            "packages:\n  - project-1\n",
            "tasks:\n",
            "  commitlint:\n    dependsOn: ['lint']\n",
            "  lint:\n    dependsOn: ['commitlint']\n",
        ),
    )
    .expect("write workspace settings");
    write_commitlint_bins(&workspace, &["project-1"]);

    pacquet
        .with_args(["-r", "commitlint"])
        .assert()
        .success();

    assert!(
        workspace
            .join("project-1")
            .join("bin-ran.txt")
            .exists(),
        "the local binary should run, since exec does not follow the tasks declarations",
    );

    drop(root);
}

#[test]
fn explicit_recursive_run_does_not_exec_local_bin() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[
            ("project-1", json!({ "name": "project-1", "version": "1.0.0" })),
            ("project-2", json!({ "name": "project-2", "version": "1.0.0" })),
        ],
    );
    write_commitlint_bins(&workspace, &["project-1", "project-2"]);

    let output = pacquet
        .with_args(["-r", "run", "commitlint"])
        .output()
        .expect("spawn pacquet");
    assert!(!output.status.success(), "an explicit run without matching scripts must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_RECURSIVE_RUN_NO_SCRIPT"),
        "an explicit run must report the recursive no-script error, got: {stderr}",
    );
    for name in ["project-1", "project-2"] {
        assert!(
            !workspace
                .join(name)
                .join("bin-ran.txt")
                .exists(),
            "{name} local binary must not run from an explicit run",
        );
    }

    drop(root);
}

/// Recursive `run` must resolve each package's `node_modules/.bin` on
/// PATH so locally-installed bins (e.g. `tsc`, `eslint`) work, for every
/// project. Without it, `pnpm -r run build` would fail with
/// `command not found` for any bare bin name living under `.bin`.
#[test]
fn recursive_run_resolves_local_bin_on_path_per_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[(
            "pkg-with-local-bin",
            json!({
                "name": "pkg-with-local-bin",
                "version": "1.0.0",
                "scripts": { "build": "say-hi" },
            }),
        )],
    );
    let pkg_root = workspace.join("pkg-with-local-bin");
    let bin_dir = pkg_root.join("node_modules").join(".bin");
    write_node_bin(&bin_dir, "say-hi", "require('fs').writeFileSync('hi.txt', '')\n");

    pacquet
        .with_arg("-r")
        .with_arg("run")
        .with_arg("build")
        .assert()
        .success();
    assert!(
        pkg_root.join("hi.txt").exists(),
        "recursive run should resolve `say-hi` from the package's node_modules/.bin",
    );

    drop(root);
}
