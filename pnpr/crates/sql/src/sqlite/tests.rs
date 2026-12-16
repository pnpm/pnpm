use super::{
    ReaderPool,
    lock,
};
use std::{
    sync::{
        Arc,
        Barrier,
        mpsc,
    },
    thread,
    time::Duration,
};

fn database() -> (tempfile::TempDir, std::path::PathBuf) {
    let directory = tempfile::tempdir().expect("create a temporary directory");
    let path = directory.path().join("pool.db");
    rusqlite::Connection::open(&path)
        .and_then(|connection| connection.pragma_update(None, "journal_mode", "WAL"))
        .expect("create the database");
    (directory, path)
}

fn read_once(pool: &ReaderPool, path: &std::path::Path) {
    let reader = pool.acquire(path).expect("acquire a reader");
    let one: i64 = reader
        .connection()
        .query_row("SELECT 1", [], |row| row.get(0))
        .expect("read");
    assert_eq!(one, 1);
}

#[test]
fn concurrent_reads_beyond_the_limit_wait_for_a_free_connection() {
    let (_directory, path) = database();
    let pool = ReaderPool::with_limit(2);
    let readers = 16;
    let start = Barrier::new(readers);
    thread::scope(|scope| {
        for _ in 0..readers {
            scope.spawn(|| {
                start.wait();
                read_once(&pool, &path);
                assert!(lock(&pool.state).open <= 2);
            });
        }
    });
    let state = lock(&pool.state);
    assert!(state.open <= 2);
    assert_eq!(state.idle.len(), state.open);
}

#[test]
fn a_read_on_a_full_pool_waits_until_a_connection_is_released() {
    let (_directory, path) = database();
    let pool = Arc::new(ReaderPool::with_limit(1));
    let held = pool.acquire(&path).expect("acquire the only reader");
    let (finished, finishes) = mpsc::channel();
    // Detached, so a read that never wakes fails the test instead of hanging it.
    thread::spawn({
        let pool = Arc::clone(&pool);
        let path = path.clone();
        move || {
            read_once(&pool, &path);
            finished
                .send(())
                .expect("report the finished read");
        }
    });
    let early = finishes.recv_timeout(Duration::from_millis(200));
    assert!(early.is_err(), "a read finished while the pool was full");
    drop(held);
    finishes
        .recv_timeout(Duration::from_secs(10))
        .expect("the waiting read finishes");
    assert_eq!(lock(&pool.state).open, 1);
}

#[test]
fn a_connection_left_in_a_transaction_is_closed_and_frees_its_slot() {
    let (_directory, path) = database();
    let pool = ReaderPool::with_limit(1);
    let reader = pool.acquire(&path).expect("acquire a reader");
    reader
        .connection()
        .execute_batch("BEGIN")
        .expect("begin");
    drop(reader);
    {
        let state = lock(&pool.state);
        assert_eq!(state.open, 0);
        assert!(state.idle.is_empty());
    }
    let reader = pool.acquire(&path).expect("acquire a reader after the close");
    assert!(reader.connection().is_autocommit());
}

#[test]
fn a_failed_open_frees_its_slot() {
    let directory = tempfile::tempdir().expect("create a temporary directory");
    let pool = ReaderPool::with_limit(1);
    let unopenable = directory
        .path()
        .join("missing")
        .join("pool.db");
    assert!(pool.acquire(&unopenable).is_err());
    assert_eq!(lock(&pool.state).open, 0);
    let (_database, path) = database();
    pool.acquire(&path).expect("acquire a reader after the failed open");
}
