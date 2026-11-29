use std::sync::{
    LazyLock,
    atomic::{
        AtomicUsize,
        Ordering,
    },
};

const PARALLEL_EXTRACTION_CONCURRENCY: usize = 2;

pub(super) fn cas_write_gate() -> &'static CasWriteGate {
    static GATE: LazyLock<CasWriteGate> = LazyLock::new(CasWriteGate::new);
    &GATE
}

pub(super) struct CasWriteGate {
    active_extractions: AtomicUsize,
}

impl CasWriteGate {
    pub(super) fn new() -> Self {
        Self { active_extractions: AtomicUsize::new(0) }
    }

    pub(super) fn enter_extraction(&self) -> CasWriteExtraction<'_> {
        self.active_extractions.fetch_add(1, Ordering::Relaxed);
        CasWriteExtraction { gate: self }
    }

    pub(super) fn should_run_sequentially(&self) -> bool {
        self.active_extractions.load(Ordering::Relaxed) > PARALLEL_EXTRACTION_CONCURRENCY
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
