use super::{
    QUIET_WAIT,
    announce_lock_wait,
    lock_file_announcing_wait,
};
use crate::{
    LockMode,
    lock_file,
};
use std::{
    cell::Cell,
    fs::File,
    sync::mpsc,
    time::Duration,
};

#[test]
fn a_lock_taken_within_the_quiet_wait_is_not_announced() {
    let announced = Cell::new(false);

    let lock = announce_lock_wait(
        Duration::from_mins(5),
        || announced.set(true),
        |wait| {
            assert_eq!(wait, QUIET_WAIT);
            Ok(Some("lock"))
        },
    )
    .unwrap();

    assert_eq!(lock, Some("lock"));
    assert!(!announced.get());
}

#[test]
fn a_longer_wait_is_announced_and_uses_the_rest_of_the_time() {
    let rest = Duration::from_mins(5);
    let announced = Cell::new(false);
    let mut waits = Vec::new();

    let lock = announce_lock_wait(
        QUIET_WAIT + rest,
        || announced.set(true),
        |wait| {
            waits.push((wait, announced.get()));
            Ok(None::<()>)
        },
    )
    .unwrap();

    assert_eq!(lock, None);
    assert_eq!(waits, [(QUIET_WAIT, false), (rest, true)]);
}

#[test]
fn a_held_file_lock_is_announced_and_then_waited_for() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lock");
    let holder = File::create(&path).unwrap();
    lock_file(&holder, LockMode::Exclusive).unwrap();
    let waiter = File::options()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let (announce, announced) = mpsc::channel();

    let waiting = std::thread::spawn(move || {
        lock_file_announcing_wait(&waiter, LockMode::Shared, || announce.send(()).unwrap())
    });
    announced.recv().expect("the wait is announced while the lock is held");
    drop(holder);

    waiting
        .join()
        .unwrap()
        .expect("the lock is taken once it is released");
}
