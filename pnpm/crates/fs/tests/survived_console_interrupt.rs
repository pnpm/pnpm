//! A `Ctrl+C` that a handler registered before pnpm's keeps from ending the
//! process, as Node.js does for a host with a `SIGINT` listener when pnpm
//! runs as its addon. Writes after it must still settle.
//!
//! A file under `tests/` is its own binary, so this test gets a process
//! whose cleanup is not yet installed. The private console's handler, which
//! reports every event as handled, then goes underneath pnpm's.
#![cfg(windows)]

use pnpm_testing_utils::console::PrivateConsole;
use std::{
    fs,
    sync::mpsc,
    thread,
    time::{
        Duration,
        Instant,
    },
};

#[test]
fn writes_settle_after_a_ctrl_c_the_process_survives() {
    let console = PrivateConsole::attach();
    let dir = tempfile::tempdir().expect("tempdir");
    let staged = dir.path().join("staged.tmp");
    fs::write(&staged, "partial").expect("stage a temp file");
    let guard = pnpm_fs::track_temp_file(&staged, || Ok(())).expect("track the staged temp file");

    console.press_ctrl_c();
    let deadline = Instant::now() + Duration::from_secs(30);
    while staged.exists() {
        assert!(Instant::now() < deadline, "the interrupt cleanup did not run in 30s");
        thread::sleep(Duration::from_millis(1));
    }
    drop(guard);

    let target = dir.path().join("lock.yaml");
    let (written, written_receiver) = mpsc::channel();
    thread::spawn({
        let target = target.clone();
        move || written.send(pnpm_fs::write_atomic(&target, b"after the interrupt"))
    });
    written_receiver
        .recv_timeout(Duration::from_secs(30))
        .expect("a write after a survived Ctrl+C must settle")
        .expect("a write after a survived Ctrl+C must succeed");
    assert_eq!(fs::read(&target).expect("read the target"), b"after the interrupt");
}
