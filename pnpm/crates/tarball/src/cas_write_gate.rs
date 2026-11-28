use std::sync::{
    Condvar,
    LazyLock,
    Mutex,
    atomic::{
        AtomicUsize,
        Ordering,
    },
};

const PARALLEL_EXTRACTION_CONCURRENCY: usize = 2;

pub(super) fn cas_write_gate() -> &'static CasWriteGate {
    static GATE: LazyLock<CasWriteGate> = LazyLock::new(|| {
        let parallelism =
            std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        CasWriteGate::new(parallelism.saturating_mul(2))
    });
    &GATE
}

pub(super) struct CasWriteGate {
    limit: usize,
    active: AtomicUsize,
    active_extractions: AtomicUsize,
    waiters: AtomicUsize,
    wait_lock: Mutex<()>,
    available: Condvar,
}

impl CasWriteGate {
    pub(super) fn new(limit: usize) -> Self {
        assert!(limit > 0);
        Self {
            limit,
            active: AtomicUsize::new(0),
            active_extractions: AtomicUsize::new(0),
            waiters: AtomicUsize::new(0),
            wait_lock: Mutex::new(()),
            available: Condvar::new(),
        }
    }

    pub(super) fn enter_extraction(&self) -> CasWriteExtraction<'_> {
        self.active_extractions.fetch_add(1, Ordering::Relaxed);
        CasWriteExtraction { gate: self }
    }

    pub(super) fn should_limit(&self) -> bool {
        self.active_extractions.load(Ordering::Relaxed) > PARALLEL_EXTRACTION_CONCURRENCY
    }

    pub(super) fn with_permit<ResultValue>(
        &self,
        write: impl FnOnce() -> ResultValue,
    ) -> ResultValue {
        if !self.try_acquire() {
            let mut wait_lock =
                self.wait_lock.lock().expect("CAS write gate mutex is not poisoned");
            self.waiters.fetch_add(1, Ordering::Relaxed);
            while !self.try_acquire() {
                wait_lock =
                    self.available.wait(wait_lock).expect("CAS write gate mutex is not poisoned");
            }
            self.waiters.fetch_sub(1, Ordering::Relaxed);
        }

        let _permit = CasWritePermit { gate: self };
        write()
    }

    fn try_acquire(&self) -> bool {
        let mut active = self.active.load(Ordering::Relaxed);
        while active < self.limit {
            match self.active.compare_exchange_weak(
                active,
                active + 1,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(current) => active = current,
            }
        }
        false
    }
}

pub(super) struct CasWriteExtraction<'a> {
    gate: &'a CasWriteGate,
}

impl Drop for CasWriteExtraction<'_> {
    fn drop(&mut self) {
        self.gate.active_extractions.fetch_sub(1, Ordering::Relaxed);
    }
}

struct CasWritePermit<'a> {
    gate: &'a CasWriteGate,
}

impl Drop for CasWritePermit<'_> {
    fn drop(&mut self) {
        if self.gate.waiters.load(Ordering::Relaxed) == 0 {
            self.gate.active.fetch_sub(1, Ordering::Release);
            return;
        }
        let _wait_lock = self.gate.wait_lock.lock().expect("CAS write gate mutex is not poisoned");
        self.gate.active.fetch_sub(1, Ordering::Release);
        self.gate.available.notify_one();
    }
}
