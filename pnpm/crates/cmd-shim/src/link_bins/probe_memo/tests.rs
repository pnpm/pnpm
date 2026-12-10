use super::ProbeMemo;
use std::{
    path::Path,
    sync::{
        Barrier,
        atomic::{
            AtomicUsize,
            Ordering,
        },
        mpsc::{
            self,
            Receiver,
            Sender,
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
fn a_running_probe_does_not_block_other_paths() {
    let memo = &ProbeMemo::<u32>::default();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(move || hold_probe_open(memo, &started_tx, &release_rx));
        started_rx.recv().expect("the held probe starts");
        scope.spawn(move || done_tx.send(memo.get_or_probe(Path::new("/b"), || Ok::<_, ()>(2))));
        let other = done_rx.recv_timeout(Duration::from_secs(10));
        release_tx
            .send(())
            .expect("the held probe is waiting");
        assert_eq!(other, Ok(Ok(2)));
    });
}

fn hold_probe_open(memo: &ProbeMemo<u32>, started: &Sender<()>, release: &Receiver<()>) {
    let value = memo.get_or_probe(Path::new("/a"), || {
        started
            .send(())
            .expect("the test waits for the start");
        release.recv().expect("the test releases the probe");
        Ok::<_, ()>(1)
    });
    assert_eq!(value, Ok(1));
}
