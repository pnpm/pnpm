use std::cell::Cell;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) parse: usize,
    pub(crate) full_verify: usize,
    pub(crate) scoped_verify: usize,
    pub(crate) document_new: usize,
    pub(crate) source_keys: usize,
}

thread_local! {
    static COUNTS: Cell<Counts> = Cell::new(Counts::default());
}

pub(crate) fn reset() {
    COUNTS.with(|counts| counts.set(Counts::default()));
}

pub(crate) fn snapshot() -> Counts {
    COUNTS.with(Cell::get)
}

pub(crate) fn inc_parse() {
    COUNTS.with(|counts| {
        let mut current = counts.get();
        current.parse += 1;
        counts.set(current);
    });
}

pub(crate) fn inc_full_verify() {
    COUNTS.with(|counts| {
        let mut current = counts.get();
        current.full_verify += 1;
        counts.set(current);
    });
}

pub(crate) fn inc_scoped_verify() {
    COUNTS.with(|counts| {
        let mut current = counts.get();
        current.scoped_verify += 1;
        counts.set(current);
    });
}

pub(crate) fn inc_document_new() {
    COUNTS.with(|counts| {
        let mut current = counts.get();
        current.document_new += 1;
        counts.set(current);
    });
}

pub(crate) fn inc_source_keys() {
    COUNTS.with(|counts| {
        let mut current = counts.get();
        current.source_keys += 1;
        counts.set(current);
    });
}
