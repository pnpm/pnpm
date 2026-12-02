use super::{
    CanonicalPackageName,
    TarballDist,
};
use pnpr_storage::{
    BoundedCache,
    DocumentStamp,
};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{
            AtomicU64,
            Ordering,
        },
    },
};

/// Bindings kept before the oldest packages' bindings are dropped.
const CAPACITY: usize = 64 * 1024;

/// The dists tarball requests bound from a fresh cached upstream packument,
/// so a repeated request reads and parses no metadata.
///
/// A package's bindings answer while its packument keeps the stamp they were
/// read under. A refresh or purge calls [`Self::invalidate`] before it evicts
/// blobs and again once the document is rewritten, so a version removed from
/// the packument stops answering even if the rewrite keeps the stamp.
#[derive(Default)]
pub(in super::super) struct BoundTarballDists {
    packages: Mutex<BoundedCache<(String, CanonicalPackageName), PackageBindings>>,
    /// Advanced by every [`Self::invalidate`], of any package.
    invalidations: AtomicU64,
}

struct PackageBindings {
    stamp: DocumentStamp,
    dists: HashMap<String, TarballDist>,
}

impl BoundTarballDists {
    pub(super) fn get(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        filename: &str,
        stamp: DocumentStamp,
    ) -> Option<TarballDist> {
        let packages = self.packages.lock().expect("bound tarball dists lock poisoned");
        let bindings = packages.get(&(namespace.to_owned(), name.clone()))?;
        if bindings.stamp != stamp {
            return None;
        }
        bindings.dists.get(filename).cloned()
    }

    /// The invalidation count to pass to [`Self::put`], taken before the
    /// packument read.
    pub(super) fn epoch(&self) -> u64 {
        self.invalidations.load(Ordering::Acquire)
    }

    /// Store a binding read under `stamp`. A read that overlapped any
    /// [`Self::invalidate`] since `epoch` stores nothing.
    pub(super) fn put(
        &self,
        namespace: String,
        name: &CanonicalPackageName,
        filename: String,
        stamp: DocumentStamp,
        dist: &TarballDist,
        epoch: u64,
    ) {
        let mut packages = self.packages.lock().expect("bound tarball dists lock poisoned");
        if self.invalidations.load(Ordering::Acquire) != epoch {
            return;
        }
        let key = (namespace, name.clone());
        let mut bindings = packages
            .remove(&key)
            .filter(|bindings| bindings.stamp == stamp)
            .unwrap_or_else(|| PackageBindings { stamp, dists: HashMap::new() });
        bindings.dists.insert(filename, dist.clone());
        let weight = bindings.dists.len();
        packages.insert(key, bindings, weight, CAPACITY);
    }

    /// Drop every binding of the package.
    pub(in super::super) fn invalidate(&self, namespace: String, name: &CanonicalPackageName) {
        let mut packages = self.packages.lock().expect("bound tarball dists lock poisoned");
        self.invalidations.fetch_add(1, Ordering::AcqRel);
        packages.remove(&(namespace, name.clone()));
    }
}

#[cfg(test)]
mod tests;
