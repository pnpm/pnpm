use super::{
    CanonicalPackageName,
    TarballDist,
};
use pnpr_storage::{
    BoundedCache,
    DocumentStamp,
};
use std::sync::Mutex;

/// Bindings kept before the oldest are dropped.
const CAPACITY: usize = 64 * 1024;

/// The dists tarball requests bound from a fresh cached upstream packument,
/// so a repeated request reads and parses no metadata. A binding answers
/// while the packument keeps the stamp and its package the generation it was
/// read under. A refresh or purge changes one of them, so a version removed
/// from the packument stops answering.
#[derive(Default)]
pub(in super::super) struct BoundTarballDists {
    entries: Mutex<BoundedCache<(String, CanonicalPackageName, String), BoundDist>>,
}

struct BoundDist {
    stamp: DocumentStamp,
    generation: u64,
    dist: TarballDist,
}

impl BoundTarballDists {
    pub(super) fn get(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        filename: &str,
        stamp: DocumentStamp,
        generation: u64,
    ) -> Option<TarballDist> {
        let entries = self.entries.lock().expect("bound tarball dists lock poisoned");
        let bound = entries.get(&(namespace.to_owned(), name.clone(), filename.to_owned()))?;
        (bound.stamp == stamp && bound.generation == generation).then(|| {
            bound.dist.clone()
        })
    }

    pub(super) fn put(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        filename: &str,
        stamp: DocumentStamp,
        generation: u64,
        dist: &TarballDist,
    ) {
        let mut entries = self.entries.lock().expect("bound tarball dists lock poisoned");
        entries.insert(
            (namespace.to_owned(), name.clone(), filename.to_owned()),
            BoundDist { stamp, generation, dist: dist.clone() },
            1,
            CAPACITY,
        );
    }
}

#[cfg(test)]
mod tests;
