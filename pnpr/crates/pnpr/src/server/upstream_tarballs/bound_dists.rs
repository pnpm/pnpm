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
    sync::Mutex,
};

/// Bindings kept before the oldest packages' bindings are dropped.
const CAPACITY: usize = 64 * 1024;

/// The dists tarball requests bound from a fresh cached upstream packument,
/// so a repeated request reads and parses no metadata.
///
/// A package's bindings answer while its packument keeps the stamp they were
/// read under. A refresh or purge calls [`Self::invalidate`] before it evicts
/// blobs or rewrites the document, so a version removed from the packument
/// stops answering even if the rewrite keeps the stamp.
#[derive(Default)]
pub(in super::super) struct BoundTarballDists {
    packages: Mutex<BoundedCache<(String, CanonicalPackageName), PackageBindings>>,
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

    /// Store a binding read under `stamp`. `unchanged` reports whether the
    /// package was left uninvalidated since the read began. It runs under the
    /// cache lock, so a read that overlapped [`Self::invalidate`] stores
    /// nothing.
    pub(super) fn put(
        &self,
        namespace: String,
        name: &CanonicalPackageName,
        filename: String,
        stamp: DocumentStamp,
        dist: &TarballDist,
        unchanged: impl FnOnce() -> bool,
    ) {
        let mut packages = self.packages.lock().expect("bound tarball dists lock poisoned");
        if !unchanged() {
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
    pub(in super::super) fn invalidate(&self, namespace: &str, name: &CanonicalPackageName) {
        let mut packages = self.packages.lock().expect("bound tarball dists lock poisoned");
        packages.remove(&(namespace.to_owned(), name.clone()));
    }
}

#[cfg(test)]
mod tests;
