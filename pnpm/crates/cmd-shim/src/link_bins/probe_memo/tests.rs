use super::ProbeMemo;
use std::{
    path::Path,
    sync::{
        Barrier,
        atomic::{
            AtomicUsize,
            Ordering,
        },
    },
    thread,
    time::Duration,
};

#[test]
fn concurrent_callers_share_one_probe() {
    const CALLERS: usize = 8;
    let memo = ProbeMemo::<u32>::default();
    let probes = AtomicUsize::new(0);
    let start = Barrier::new(CALLERS);
    thread::scope(|scope| {
        for _ in 0..CALLERS {
            scope.spawn(|| probe_after(&start, &memo, &probes));
        }
    });
    assert_eq!(probes.load(Ordering::SeqCst), 1);
}

fn probe_after(start: &Barrier, memo: &ProbeMemo<u32>, probes: &AtomicUsize) {
    start.wait();
    let value = memo.get_or_probe(Path::new("/bin/target"), || {
        probes.fetch_add(1, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(50));
        Ok::<_, ()>(7)
    });
    assert_eq!(value, Ok(7));
}

#[test]
fn failed_probe_is_retried() {
    let memo = ProbeMemo::<u32>::default();
    let path = Path::new("/bin/target");
    assert_eq!(memo.get_or_probe(path, || Err("transient")), Err("transient"));
    assert_eq!(memo.get_or_probe(path, || Ok::<_, &str>(3)), Ok(3));
    assert_eq!(memo.get_or_probe(path, || Err("not probed again")), Ok(3));
}

#[test]
fn paths_are_probed_separately() {
    let memo = ProbeMemo::<u32>::default();
    assert_eq!(memo.get_or_probe(Path::new("/a"), || Ok::<_, ()>(1)), Ok(1));
    assert_eq!(memo.get_or_probe(Path::new("/b"), || Ok::<_, ()>(2)), Ok(2));
}
