//! Parallel parsing for the tab-indented JSON lockfile.

pub(crate) use json::parse_json_in_parallel;

use crate::PackageKey;
use serde::Deserialize;
use std::collections::HashMap;

mod json;

#[derive(Deserialize)]
#[serde(bound(deserialize = "Importer: Deserialize<'de>"))]
struct Importers<Importer> {
    #[serde(default = "HashMap::new", alias = "projects")]
    importers: HashMap<String, Importer>,
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "Package: Deserialize<'de>"))]
struct Packages<Package> {
    packages: Option<HashMap<PackageKey, Package>>,
}

/// The pool the lockfile's parallel work runs on. Parsing happens before
/// pnpm configures rayon's global pool, and using that pool first would fix
/// its size, so this crate keeps a pool of its own.
pub(crate) fn pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|index| format!("pnpm-lockfile-{index}"))
            .build()
            .expect("build the lockfile thread pool")
    })
}

/// Enough chunks to spread a section over the threads, each at least
/// [`CHUNK_TARGET_BYTES`] so that the merge of the maps stays cheap.
fn chunk_count(len: usize) -> usize {
    let by_size = len.div_ceil(CHUNK_TARGET_BYTES);
    by_size.clamp(2, pool().current_num_threads() * 4)
}

const CHUNKED_SECTION_BYTES: usize = 128 * 1024;
const CHUNK_TARGET_BYTES: usize = 32 * 1024;

#[cfg(test)]
mod tests;
