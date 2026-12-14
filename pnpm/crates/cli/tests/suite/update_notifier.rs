//! The `updateNotifier` setting end to end: an install asks the
//! package-manager registry for pnpm's `latest` once a day and says so when
//! it is newer than the running pnpm.

#[cfg(unix)]
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
#[cfg(unix)]
use pnpm_testing_utils_registry::command_env::CommandTestExt;
use serde_json::Value;
use std::{
    fs,
    net::TcpListener,
    path::{
        Path,
        PathBuf,
    },
    process::{
        Command,
        Output,
    },
    time::{
        Duration,
        Instant,
    },
};

/// A pnpm the mocked registry can serve as `latest`, far enough ahead that
/// it stays newer than the running version through every release.
const NEWER_PNPM: &str = "99.0.0";

struct Fixture {
    pacquet: Command,
    state_dir: PathBuf,
    workspace: PathBuf,
    root: tempfile::TempDir,
    npmrc_info: AddMockedRegistry,
}

/// A fixture with the notifier on: the shared command harness turns it off
/// for every other suite, so these tests opt back in.
fn fixture() -> Fixture {
    let CommandTempCwd {
        mut pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry_with_pnpm_version(NEWER_PNPM);
    pacquet = pacquet.with_env("PNPM_CONFIG_UPDATE_NOTIFIER", "true");
    let state_dir = root.path().join("pnpm-state");
    Fixture { pacquet, state_dir, workspace, root, npmrc_info }
}

fn install(pacquet: Command, state_dir: &Path) -> Output {
    run(pacquet, state_dir, "install")
}

fn run(pacquet: Command, state_dir: &Path, command: &str) -> Output {
    pacquet
        .with_args([command, "--state-dir"])
        .with_arg(state_dir)
        .output()
        .expect("run pacquet")
}

fn state_file(state_dir: &Path) -> PathBuf {
    state_dir.join("pnpm-state.json")
}

fn output_text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

fn append_to_workspace_yaml(workspace: &Path, line: &str) {
    let path = workspace.join("pnpm-workspace.yaml");
    let mut text = fs::read_to_string(&path).expect("read pnpm-workspace.yaml");
    text.push_str(line);
    fs::write(&path, text).expect("write pnpm-workspace.yaml");
}

/// The command does not wait for the check, so the install has to outlast
/// the registry's answer: an empty workspace is done in milliseconds, a
/// dependency to fetch, extract, and link is not.
#[test]
fn an_install_announces_a_newer_pnpm_and_records_the_check() {
    let Fixture {
        pacquet,
        state_dir,
        workspace,
        root,
        npmrc_info,
    } = fixture();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "@pnpm.e2e/foo": "100.0.0" } }).to_string(),
    )
    .expect("write package.json");

    let output = install(pacquet, &state_dir);

    let text = output_text(&output);
    assert!(output.status.success(), "install should succeed: {text}");
    assert!(text.contains("Update available!"), "no update notice: {text}");
    assert!(text.contains(NEWER_PNPM), "the notice should name the newer version: {text}");

    let state: Value = fs::read_to_string(state_file(&state_dir))
        .expect("read pnpm-state.json")
        .parse::<serde_json::Value>()
        .expect("parse pnpm-state.json");
    assert!(state["lastUpdateCheck"].is_string(), "the check should be recorded: {state}");

    drop((root, npmrc_info));
}

#[test]
fn update_notifier_off_skips_the_check_entirely() {
    let Fixture {
        mut pacquet,
        state_dir,
        workspace,
        root,
        npmrc_info,
    } = fixture();
    // Drop the fixture's opt-in so the workspace manifest is what decides.
    pacquet = pacquet.without_env("PNPM_CONFIG_UPDATE_NOTIFIER");
    append_to_workspace_yaml(&workspace, "updateNotifier: false\n");

    let output = install(pacquet, &state_dir);

    let text = output_text(&output);
    assert!(output.status.success(), "install should succeed: {text}");
    assert!(!text.contains("Update available!"), "the notice should be suppressed: {text}");
    assert!(!state_file(&state_dir).exists(), "no check means nothing to record");

    drop((root, npmrc_info));
}

/// A registry that accepts the connection and never answers. The check
/// sits in the registry client's timeouts, a minute each; the install has
/// nothing else to do and does not wait for it. Nothing was learned, so
/// nothing is recorded and the next install asks again
/// ([#16839](https://github.com/pnpm/pnpm/issues/16839)).
#[test]
fn a_registry_that_never_answers_does_not_hold_the_install() {
    let Fixture {
        pacquet,
        state_dir,
        root,
        npmrc_info,
        ..
    } = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind the silent registry");
    let silent_registry =
        format!("http://{}/", listener.local_addr().expect("silent registry address"));
    // Every connection is accepted and held open without an answer; the
    // thread ends with the test process.
    std::thread::spawn(move || {
        #[expect(clippy::collection_is_never_read, reason = "holds each accepted connection open")]
        let mut held = Vec::new();
        for connection in listener.incoming() {
            held.extend(connection.ok());
        }
    });
    fs::write(
        &npmrc_info.npmrc_path,
        format!(
            "registry={silent_registry}\nstore-dir=../pacquet-store\ncache-dir=../pacquet-cache\n",
        ),
    )
    .expect("point .npmrc at the silent registry");

    let started = Instant::now();
    let output = install(pacquet, &state_dir);
    let elapsed = started.elapsed();

    let text = output_text(&output);
    assert!(output.status.success(), "install should succeed: {text}");
    assert!(
        elapsed < Duration::from_secs(30),
        "the install waited {elapsed:?} on a registry that never answered: {text}",
    );
    assert!(!text.contains("Update available!"), "nothing was learned: {text}");
    assert!(!state_file(&state_dir).exists(), "an unanswered check records nothing");

    drop((root, npmrc_info));
}

/// The recorded timestamp is what keeps the check to once a day, so a
/// fresh one silences the very next install.
#[test]
fn a_check_recorded_today_silences_the_next_install() {
    let Fixture {
        pacquet,
        state_dir,
        root,
        npmrc_info,
        ..
    } = fixture();
    fs::create_dir_all(&state_dir).expect("create the state dir");
    let today = jiff::Timestamp::now().strftime("%a, %d %b %Y %H:%M:%S GMT").to_string();
    fs::write(state_file(&state_dir), serde_json::json!({ "lastUpdateCheck": today }).to_string())
        .expect("write pnpm-state.json");

    let output = install(pacquet, &state_dir);

    let text = output_text(&output);
    assert!(output.status.success(), "install should succeed: {text}");
    assert!(!text.contains("Update available!"), "the check was already made today: {text}");

    drop((root, npmrc_info));
}

/// `ci` and `install-test` drive the same install pipeline, but they are
/// their own commands: pnpm checks for a newer pnpm on `install` and `add`
/// only.
#[test]
fn the_other_commands_on_the_install_pipeline_do_not_check() {
    for command in ["ci", "install-test"] {
        let Fixture {
            pacquet,
            state_dir,
            root,
            npmrc_info,
            ..
        } = fixture();

        let output = run(pacquet, &state_dir, command);

        let text = output_text(&output);
        assert!(output.status.success(), "{command} should succeed: {text}");
        assert!(!text.contains("Update available!"), "{command} should not check: {text}");
        assert!(!state_file(&state_dir).exists(), "{command} should record no check");

        drop((root, npmrc_info));
    }
}

/// `add` is the other command pnpm checks on, and it reaches the notifier
/// through its own dispatch arm.
#[test]
fn an_add_announces_a_newer_pnpm_and_records_the_check() {
    let Fixture {
        pacquet,
        state_dir,
        root,
        npmrc_info,
        ..
    } = fixture();

    let output = pacquet
        .with_args(["add", "@pnpm.e2e/foo", "--state-dir"])
        .with_arg(&state_dir)
        .output()
        .expect("run pacquet add");

    let text = output_text(&output);
    assert!(output.status.success(), "add should succeed: {text}");
    assert!(text.contains("Update available!"), "no update notice: {text}");
    assert!(state_file(&state_dir).exists(), "the check should be recorded");

    drop((root, npmrc_info));
}

/// A global `add` takes a dispatch arm of its own, anchored at the pnpm
/// home rather than the project.
#[cfg(unix)]
#[test]
fn a_global_add_announces_a_newer_pnpm() {
    let Fixture {
        state_dir,
        root,
        npmrc_info,
        workspace,
        ..
    } = fixture();
    let pnpm_home = root.path().join("pnpm-home");
    fs::create_dir_all(pnpm_home.join("bin")).expect("create the global bin dir");
    fs::write(pnpm_home.join(".npmrc"), format!("registry={}\n", npmrc_info.mock_instance.url()))
        .expect("seed the pnpm-home npmrc");
    let config_home = root.path().join("config-home");
    fs::create_dir_all(config_home.join("pnpm")).expect("create the global config dir");
    fs::write(
        config_home.join("pnpm").join("config.yaml"),
        format!(
            "storeDir: {}\ncacheDir: {}\nvirtualStoreType: project\n",
            npmrc_info.store_dir.display(),
            npmrc_info.cache_dir.display(),
        ),
    )
    .expect("seed the global config");
    let path = format!("{}:{}", pnpm_home.join("bin").display(), std::env::var("PATH").unwrap());

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .without_ambient_pnpm_config()
        .with_env("PNPM_CONFIG_UPDATE_NOTIFIER", "true")
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("XDG_CONFIG_HOME", &config_home)
        .with_env("PATH", path)
        .with_args(["add", "-g", "@pnpm.e2e/foo", "--state-dir"])
        .with_arg(&state_dir)
        .output()
        .expect("run pacquet add -g");

    let text = output_text(&output);
    assert!(output.status.success(), "global add should succeed: {text}");
    assert!(text.contains("Update available!"), "no update notice: {text}");
    assert!(state_file(&state_dir).exists(), "the check should be recorded");

    drop((root, npmrc_info));
}
