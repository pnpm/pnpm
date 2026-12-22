use super::super::package_responses::TarballDist;
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::{
    BoundedCache,
    DocumentStamp,
};
use std::{
    collections::HashMap,
    hash::{
        BuildHasher,
        RandomState,
    },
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

/// Invalidation counters. A put is rejected by an invalidation of any package
/// sharing its counter, so more counters mean fewer bindings lost to an
/// unrelated refresh.
const INVALIDATION_STRIPES: usize = 1024;

/// The dists tarball requests bound from a cached upstream packument,
/// so a repeated request reads and parses no metadata.
///
/// A package's bindings answer while its packument keeps the stamp they were
/// read under. A refresh or purge holds an [`InvalidateOnDrop`] across its
/// blob eviction and document rewrite, so a version removed from the
/// packument stops answering even if the rewrite keeps the stamp.
pub(in super::super) struct BoundTarballDists {
    packages: Mutex<BoundedCache<(String, CanonicalPackageName), PackageBindings>>,
    /// Advanced by every [`Self::invalidate`] of a package hashing to the stripe.
    invalidations: Box<[AtomicU64]>,
    hasher: RandomState,
}

impl Default for BoundTarballDists {
    fn default() -> Self {
        Self {
            packages: Mutex::default(),
            invalidations: (0..INVALIDATION_STRIPES).map(|_| AtomicU64::new(0)).collect(),
            hasher: RandomState::new(),
        }
    }
}

struct PackageBindings {
    stamp: DocumentStamp,
    dists: HashMap<String, TarballDist>,
}

impl BoundTarballDists {
    pub(in crate::server) fn get(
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

    /// The package's invalidation count to pass to [`Self::put`], taken
    /// before the packument read.
    pub(in crate::server) fn epoch(&self, namespace: &str, name: &CanonicalPackageName) -> u64 {
        self.invalidations(namespace, name).load(Ordering::Acquire)
    }

    /// Store a binding read under `stamp`. A read that overlapped an
    /// [`Self::invalidate`] of the package since `epoch` stores nothing.
    pub(in crate::server) fn put(
        &self,
        namespace: String,
        name: &CanonicalPackageName,
        filename: String,
        stamp: DocumentStamp,
        dist: &TarballDist,
        epoch: u64,
    ) {
        let mut packages = self.packages.lock().expect("bound tarball dists lock poisoned");
        if self.invalidations(&namespace, name).load(Ordering::Acquire) != epoch {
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
    pub(super) fn invalidate(&self, namespace: String, name: &CanonicalPackageName) {
        let mut packages = self.packages.lock().expect("bound tarball dists lock poisoned");
        self.invalidations(&namespace, name).fetch_add(1, Ordering::AcqRel);
        packages.remove(&(namespace, name.clone()));
    }

    fn invalidations(&self, namespace: &str, name: &CanonicalPackageName) -> &AtomicU64 {
        let hash = self.hasher.hash_one((namespace, name.as_str()));
        let stripe = usize::try_from(hash % INVALIDATION_STRIPES as u64)
            .expect("a stripe index below INVALIDATION_STRIPES fits in usize");
        &self.invalidations[stripe]
    }

    /// Drop every binding of the package now and again when the returned
    /// guard drops.
    pub(in super::super) fn invalidate_until_dropped(
        &self,
        namespace: String,
        name: &CanonicalPackageName,
    ) -> InvalidateOnDrop<'_> {
        self.invalidate(namespace.clone(), name);
        InvalidateOnDrop { dists: self, namespace, name: name.clone() }
    }
}

/// Drops a package's bindings when dropped. A refresh or purge holds it until
/// the package's document is rewritten or removed. The drop runs on every
/// exit, including an error or a cancelled future, so a binding read from
/// the old document in the meantime never survives.
#[must_use = "dropping the guard at once skips the invalidation after the rewrite"]
pub(in super::super) struct InvalidateOnDrop<'dists> {
    dists: &'dists BoundTarballDists,
    namespace: String,
    name: CanonicalPackageName,
}

impl Drop for InvalidateOnDrop<'_> {
    fn drop(&mut self) {
        self.dists.invalidate(std::mem::take(&mut self.namespace), &self.name);
    }
}

#[cfg(test)]
mod tests;
