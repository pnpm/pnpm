use super::{
    ModulesSwapLock,
    lock_path,
};
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
    SilentReporter,
};
use std::{
    fs,
    path::Path,
    sync::Mutex,
    time::Duration,
};

#[test]
fn aliases_of_one_modules_dir_share_the_lock_path() {
    let temp_dir = tempfile::tempdir().unwrap();
    let real_root = temp_dir.path().join("real");
    let alias_root = temp_dir.path().join("alias");
    fs::create_dir(&real_root).unwrap();
    pnpm_fs::symlink_dir(&real_root, &alias_root).unwrap();

    let real = lock_path(&real_root.join("node_modules")).unwrap();
    let alias = lock_path(&alias_root.join("node_modules")).unwrap();
    let other = lock_path(&real_root.join("other_modules")).unwrap();

    assert_eq!(real, alias);
    assert_ne!(real, other);
}

#[test]
fn the_lock_is_taken_once_and_free_again_after_release() {
    let temp_dir = tempfile::tempdir().unwrap();
    let modules_dir = temp_dir.path().join("node_modules");

    let first = ModulesSwapLock::new::<SilentReporter>(modules_dir.clone());
    assert!(first.hold());
    assert!(first.hold(), "a second hold reuses the lock the install already holds");
    first.release();

    let second = ModulesSwapLock::new::<SilentReporter>(modules_dir);
    assert!(second.hold(), "a released lock is free for the next install");
    drop(second);
    assert!(first.hold(), "a released lock can be taken again once it is free");
}

#[test]
fn an_install_that_could_not_take_the_lock_does_not_try_again() {
    let temp_dir = tempfile::tempdir().unwrap();
    let lock = ModulesSwapLock::new::<SilentReporter>(temp_dir.path().join("node_modules"));
    // The outcome of an acquisition that waited out `WAIT`, which a test
    // cannot wait for.
    *lock.state.lock().unwrap() = super::State::Unserialized;

    assert!(!lock.hold());
    lock.release();
    assert!(!lock.hold(), "a failed acquisition is not retried after a release either");
}

#[test]
fn waiting_for_another_holder_is_reported() {
    static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            if let LogEvent::Global(GlobalLog { level: LogLevel::Warn, message }) = event {
                WARNINGS
                    .lock()
                    .unwrap()
                    .push(message.clone());
            }
        }
    }

    let temp_dir = tempfile::tempdir().unwrap();
    let modules_dir = temp_dir.path().join("node_modules");
    let holder = ModulesSwapLock::new::<SilentReporter>(modules_dir.clone());
    assert!(holder.hold());

    let warn = ModulesSwapLock::new::<RecordingReporter>(modules_dir.clone()).warn;
    assert!(super::acquire(&modules_dir, warn, Duration::ZERO).is_none());

    let location = modules_dir.display();
    assert_eq!(
        *WARNINGS.lock().unwrap(),
        [
            format!("Waiting for another pnpm process to finish replacing packages in {location}"),
            format!(
                "Timed out waiting for another pnpm process to finish replacing packages in {location}. Continuing without waiting.",
            ),
        ],
    );
}

#[test]
fn a_warning_drops_control_characters_from_the_path() {
    let displayed = super::displayed(Path::new("project/\u{1b}[2Jnode_modules"));

    assert!(!displayed.contains('\u{1b}'), "{displayed:?}");
}
