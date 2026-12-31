//! What a pinned pnpm waits for, and what it says when it does. Each test
//! holds the lock that another pnpm process would.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_fs::DirLock;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
};
use std::{
    fs,
    io::{
        BufRead,
        BufReader,
        Read,
    },
    path::{
        Path,
        PathBuf,
    },
    process::{
        Child,
        Command,
        ExitStatus,
        Stdio,
    },
    sync::mpsc,
    time::{
        Duration,
        Instant,
    },
};

const PINNED: &str = "9.3.0";

/// Longer than any run that waits for no lock, and shorter than the time
/// after which pnpm goes on without the lock of the record.
const LIMIT: Duration = Duration::from_mins(2);

#[test]
fn a_recorded_pin_does_not_wait_for_the_lock_of_its_record() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_pin(&workspace);
    let pnpm = || PinnedPnpm::spawn(root.path(), &workspace, mock_instance.url());
    pnpm().assert_prints_the_pinned_version();
    assert!(env_root(root.path()).join("pnpm-lock.yaml").is_file());

    let _lookup = hold_record_lock(root.path());

    pnpm().assert_prints_the_pinned_version();
}

#[test]
fn a_pin_that_waits_for_the_lookup_of_another_process_says_so() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_pin(&workspace);
    let lookup = hold_record_lock(root.path());

    let pnpm = PinnedPnpm::spawn(root.path(), &workspace, mock_instance.url());
    pnpm.wait_for_stderr("Waiting for another pnpm process to look up the package manager version");
    drop(lookup);

    pnpm.assert_prints_the_pinned_version();
}

#[test]
#[cfg_attr(not(unix), ignore = "the store locks move with XDG_RUNTIME_DIR only on Unix")]
fn an_installed_pin_does_not_wait_for_the_prune_of_another_store() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_pin(&workspace);
    let pnpm = || PinnedPnpm::spawn(root.path(), &workspace, mock_instance.url());
    pnpm().assert_prints_the_pinned_version();

    let _prune = hold_prune_lock(root.path());

    pnpm().assert_prints_the_pinned_version();
}

#[test]
#[cfg_attr(not(unix), ignore = "the store locks move with XDG_RUNTIME_DIR only on Unix")]
fn a_pin_whose_install_waits_for_a_prune_says_so() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_pin(&workspace);
    PinnedPnpm::spawn(root.path(), &workspace, mock_instance.url())
        .assert_prints_the_pinned_version();
    fs::remove_dir_all(root.path().join("pnpm-home/package-manager-store/v11/links"))
        .expect("remove the installed pnpm");
    let prune = hold_prune_lock(root.path());

    let pnpm = PinnedPnpm::spawn(root.path(), &workspace, mock_instance.url());
    pnpm.wait_for_stderr(r#"Waiting for "pnpm store prune" to finish in another pnpm process"#);
    drop(prune);

    pnpm.assert_prints_the_pinned_version();
}

#[test]
fn a_global_record_that_the_signatures_disprove_is_looked_up_again() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_pin(&workspace);
    let pnpm = || PinnedPnpm::spawn(root.path(), &workspace, mock_instance.url());
    pnpm().assert_prints_the_pinned_version();
    let record = env_root(root.path()).join("pnpm-lock.yaml");
    let recorded = fs::read_to_string(&record).expect("read the record");
    let env = pnpm_lockfile::EnvLockfile::read(&env_root(root.path())).unwrap().unwrap();
    let invalid = format!("sha512-{}==", "A".repeat(86));
    let mut wrong = recorded.clone();
    for package in env.packages.values() {
        let integrity = package.resolution.integrity().expect("pinned integrity");
        wrong = wrong.replace(&integrity.to_string(), &invalid);
    }
    assert_ne!(wrong, recorded);
    fs::write(&record, wrong).expect("record the wrong integrity");
    fs::remove_dir_all(root.path().join("pnpm-home/package-manager-store"))
        .expect("remove the installed pnpm");

    // `pnpm --version` prints its own version when the pin cannot be used.
    let (_, version) = pnpm().wait();
    assert_ne!(version.trim_end(), PINNED);
    pnpm().assert_prints_the_pinned_version();

    assert_eq!(fs::read_to_string(&record).expect("read the new record"), recorded);
}

fn write_pin(workspace: &Path) {
    let manifest = serde_json::json!({ "packageManager": format!("pnpm@{PINNED}") });
    fs::write(workspace.join("package.json"), manifest.to_string()).expect("write package.json");
}

fn env_root(root: &Path) -> PathBuf {
    root.join("pnpm-home/package-manager-envs/pnpm").join(PINNED)
}

fn hold_record_lock(root: &Path) -> DirLock {
    let record = pnpm_fs::realpath_missing(&env_root(root).join("pnpm-lock.yaml"))
        .expect("resolve the record");
    let id = pnpm_crypto_hash::create_short_hash(&record.to_string_lossy());
    let path = root
        .join("pnpm-home/package-manager-store/v11/tmp/engine-locks")
        .join(format!("package-manager-env-{id}.lock"));
    DirLock::acquire(path, Duration::ZERO, Duration::from_hours(1))
        .expect("lock the record")
        .expect("nothing else holds the lock of the record")
}

fn runtime_dir(root: &Path) -> PathBuf {
    root.join("runtime")
}

/// Hold the lock that the prune of any store holds.
fn hold_prune_lock(root: &Path) -> fs::File {
    let runtime_dir = runtime_dir(root);
    // The user lock directory is named for the user id.
    let lock_dir = || {
        fs::read_dir(&runtime_dir)
            .expect("read the runtime directory")
            .map(|entry| entry.expect("read the runtime directory entry"))
            .map(|entry| entry.path())
            .find(|path| path.to_string_lossy().contains("pnpm-store-operation-locks-"))
            .expect("an earlier run created the store lock directory")
    };
    let lock = pnpm_fs::open_secure_lock_file(&lock_dir().join("all-stores.lock"))
        .expect("open the lock of every store");
    pnpm_fs::lock_file(&lock, pnpm_fs::LockMode::Exclusive).expect("lock every store");
    lock
}

/// `pnpm --version` in a project that pins another pnpm.
struct PinnedPnpm {
    child: Child,
    stderr: mpsc::Receiver<String>,
    deadline: Instant,
}

impl PinnedPnpm {
    fn spawn(root: &Path, workspace: &Path, registry: &str) -> Self {
        fs::create_dir_all(runtime_dir(root)).expect("create the runtime directory");
        // pnpm ignores one that the group can write to, as some umasks allow.
        #[cfg(unix)]
        fs::set_permissions(runtime_dir(root), std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .expect("restrict the runtime directory");
        let mut child = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(workspace)
            .without_ambient_pnpm_config()
            .with_env("PNPM_HOME", root.join("pnpm-home"))
            .with_env("HOME", root)
            .with_env("XDG_CONFIG_HOME", root.join("xdg-config"))
            .with_env("XDG_RUNTIME_DIR", runtime_dir(root))
            .with_env("PNPM_CONFIG_REGISTRY", registry)
            .without_env("COREPACK_ROOT")
            .with_arg("--version")
            .with_stdout(Stdio::piped())
            .with_stderr(Stdio::piped())
            .spawn()
            .expect("spawn pnpm --version");
        let lines = BufReader::new(child.stderr.take().expect("stderr is piped")).lines();
        let (sender, stderr) = mpsc::channel();
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                eprintln!("pnpm: {line}");
                let _ = sender.send(line);
            }
        });
        Self { child, stderr, deadline: Instant::now() + LIMIT }
    }

    fn wait_for_stderr(&self, message: &str) {
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            let line = self.stderr
                .recv_timeout(left)
                .unwrap_or_else(|error| panic!("pnpm did not print {message:?}: {error}"));
            if line.contains(message) {
                return;
            }
        }
    }

    fn assert_prints_the_pinned_version(self) {
        let (status, stdout) = self.wait();
        assert!(status.success(), "{status}");
        assert_eq!(stdout.trim_end(), PINNED);
    }

    fn wait(mut self) -> (ExitStatus, String) {
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("poll pnpm --version") {
                break status;
            }
            assert!(Instant::now() < self.deadline, "pnpm --version is still waiting");
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut stdout = String::new();
        self.child.stdout
            .take()
            .expect("stdout is piped")
            .read_to_string(&mut stdout)
            .expect("read stdout");
        (status, stdout)
    }
}

impl Drop for PinnedPnpm {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
