//! Test-only per-path counters for mirror header probes and index loads.

use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
    sync::{
        LazyLock,
        Mutex,
        PoisonError,
    },
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MirrorIoCounts {
    pub header_probes: usize,
    pub meta_loads: usize,
}

static MIRROR_IO_COUNTS: LazyLock<Mutex<HashMap<PathBuf, MirrorIoCounts>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn reset(path: &Path) {
    counts().remove(path);
}

pub(crate) fn snapshot(path: &Path) -> MirrorIoCounts {
    counts()
        .get(path)
        .copied()
        .unwrap_or_default()
}

/// Call once the open has settled what the probe sees: tests change the
/// mirror as soon as they observe the count.
pub(crate) fn record_header_probe(path: &Path) {
    counts().entry(path.to_path_buf()).or_default().header_probes += 1;
}

/// Call after the open, as [`record_header_probe`] is.
pub(crate) fn record_meta_load(path: &Path) {
    counts().entry(path.to_path_buf()).or_default().meta_loads += 1;
}

fn counts() -> std::sync::MutexGuard<'static, HashMap<PathBuf, MirrorIoCounts>> {
    MIRROR_IO_COUNTS.lock().unwrap_or_else(PoisonError::into_inner)
}
