use super::{
    FIRST_PAUSE,
    LONGEST_PAUSE,
    wait_until_drained,
};
use std::{
    cell::{
        Cell,
        RefCell,
    },
    time::Duration,
};

/// The wait ends when the group drains and at no other time, however long
/// that takes. A week stands in for any grace period a container runtime
/// or service manager may allow
/// ([pnpm/pnpm#18874](https://github.com/pnpm/pnpm/issues/18874)).
#[test]
fn a_running_group_is_waited_for_however_long_it_runs() {
    const WEEK: Duration = Duration::from_hours(24 * 7);
    let waited = Cell::new(Duration::ZERO);
    let drained_checks = Cell::new(0);

    wait_until_drained(
        || {
            let running = waited.get() < WEEK;
            drained_checks.set(drained_checks.get() + usize::from(!running));
            running
        },
        |interval| waited.set(waited.get() + interval),
    );

    let waited = waited.get();
    assert!(waited >= WEEK, "the wait ended after {waited:?} with the group still running");
    assert_eq!(
        drained_checks.get(),
        1,
        "the wait must end at the first check that finds no member",
    );
}

#[test]
fn a_drained_group_is_not_waited_for() {
    let mut pauses = 0;

    wait_until_drained(|| false, |_| pauses += 1);

    assert_eq!(pauses, 0);
}

/// A quick shutdown is noticed quickly, and a long one does not keep
/// reading the process table every few milliseconds.
#[test]
fn the_pauses_between_checks_back_off_to_the_longest_pause() {
    let pauses = RefCell::new(Vec::new());

    wait_until_drained(
        || pauses.borrow().len() < 10,
        |interval| pauses.borrow_mut().push(interval),
    );

    let pauses = pauses.into_inner();
    assert_eq!(pauses.first(), Some(&FIRST_PAUSE));
    assert!(pauses.is_sorted(), "{pauses:?}");
    assert_eq!(pauses.last(), Some(&LONGEST_PAUSE));
}
