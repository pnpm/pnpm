//! Refetching a fresh cached packument that does not list a requested
//! version.

use super::{
    super::{
        AppState,
        package_reads::RegistrySource,
        package_responses::processing::admission::DocumentSource,
        request_access::{
            authorized_upstream,
            upstream_cache_namespace,
        },
    },
    AdmittedPackument,
    PackumentFetchError,
    PackumentFlightKind,
    PackumentRead,
    coalesce_upstream_packument_keyed,
    fetch_and_cache_upstream_packument,
    fetch_coalesced_upstream_packument,
    purge::read_unpurged_upstream_document,
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_upstream::Upstream;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        Mutex,
    },
    time::{
        Duration,
        Instant,
    },
};
use tokio::sync::{
    OwnedSemaphorePermit,
    Semaphore,
};

#[cfg(test)]
mod tests;

/// Minimum age of cached metadata before a missing version triggers a refetch.
pub(in crate::server) const REFETCH_INTERVAL: Duration = Duration::from_secs(60);

const CAPACITY: usize = 16 * 1024;
const MAX_BACKGROUND_REVALIDATIONS: usize = 8;

type RefetchKey = (String, CanonicalPackageName);

pub(in crate::server) struct PackumentRefetches {
    forced_attempts: Mutex<HashMap<RefetchKey, Instant>>,
    revalidation_attempts: Mutex<HashMap<RefetchKey, Instant>>,
    background_slots: Arc<Semaphore>,
}

impl Default for PackumentRefetches {
    fn default() -> Self {
        Self {
            forced_attempts: Mutex::default(),
            revalidation_attempts: Mutex::default(),
            background_slots: Arc::new(Semaphore::new(MAX_BACKGROUND_REVALIDATIONS)),
        }
    }
}

impl PackumentRefetches {
    fn claim_forced(&self, namespace: String, name: &CanonicalPackageName) -> bool {
        claim_attempt(&self.forced_attempts, namespace, name)
    }

    /// Claim one bounded background slot and a per-package revalidation attempt.
    /// When the background slots are all in use, skip this attempt rather than
    /// queue a detached task that competes with foreground reads.
    pub(super) fn try_claim_revalidation(
        &self,
        namespace: String,
        name: &CanonicalPackageName,
    ) -> Option<OwnedSemaphorePermit> {
        let slot = Arc::clone(&self.background_slots).try_acquire_owned().ok()?;
        claim_attempt(&self.revalidation_attempts, namespace, name).then_some(slot)
    }
}

fn claim_attempt(
    attempts: &Mutex<HashMap<RefetchKey, Instant>>,
    namespace: String,
    name: &CanonicalPackageName,
) -> bool {
    let mut attempts = attempts.lock().expect("packument refetch lock poisoned");
    let key = (namespace, name.clone());
    if attempts
        .get(&key)
        .is_some_and(|attempted| attempted.elapsed() < REFETCH_INTERVAL)
    {
        return false;
    }
    insert_attempt(&mut attempts, key);
    true
}

fn insert_attempt(attempts: &mut HashMap<RefetchKey, Instant>, key: RefetchKey) {
    if attempts.len() >= CAPACITY {
        attempts.retain(|_, attempted| attempted.elapsed() < REFETCH_INTERVAL);
    }
    if attempts.len() >= CAPACITY {
        let evicted: Vec<_> = attempts
            .keys()
            .take(CAPACITY / 4)
            .cloned()
            .collect();
        for evicted in evicted {
            attempts.remove(&evicted);
        }
    }
    attempts.insert(key, Instant::now());
}

/// [`reload_upstream_packument_lacking_version`] for the upstream `source`
/// routes the package to. `None` for any other source.
pub(in crate::server) async fn reload_source_packument_lacking_version(
    state: &AppState,
    identity: &Identity,
    source: &RegistrySource,
    name: &CanonicalPackageName,
) -> Result<Option<Vec<u8>>, RegistryError> {
    let RegistrySource::Upstream(id) = source else { return Ok(None) };
    let namespace = upstream_cache_namespace(state, id);
    let upstream = authorized_upstream(state, identity, id)?;
    reload_upstream_packument_lacking_version(state, &namespace, &upstream, name).await
}

/// Read a sufficiently recent packument, revalidating older metadata upstream.
pub(in crate::server) async fn reload_upstream_packument_lacking_version(
    state: &AppState,
    namespace: &str,
    upstream: &Upstream,
    name: &CanonicalPackageName,
) -> Result<Option<Vec<u8>>, RegistryError> {
    if !upstream.caches() {
        return Ok(None);
    }
    if let Some(recent) =
        read_unpurged_upstream_document(state, namespace, name, REFETCH_INTERVAL).await?
    {
        return Ok(Some(recent));
    }
    let document = fetch_coalesced_upstream_packument(
        state,
        namespace,
        upstream,
        name,
        PackumentRead::MissingVersion,
    )
    .await?;
    Ok(document.map(|document| document.bytes.to_vec()))
}

/// Refetch a package's packument after a signed tarball URL failed with
/// `401`/`403`/`410`. Coordinated per package on [`PackumentFlightKind::ForcedRefresh`]
/// so concurrent expired downloads across versions share one post-rejection
/// refresh without joining an earlier [`PackumentFlightKind::Read`], while
/// throttling sequential forced refreshes via [`PackumentRefetches::claim_forced`].
pub(in crate::server) async fn reload_upstream_packument_for_expired_tarball(
    state: &AppState,
    namespace: &str,
    upstream: &Upstream,
    name: &CanonicalPackageName,
) -> Result<Option<Vec<u8>>, RegistryError> {
    upstream.ensure_may_fetch()?;
    let key = (namespace.to_string(), name.clone(), PackumentFlightKind::ForcedRefresh);
    let document = coalesce_upstream_packument_keyed(state, key, || async {
        let admissions = &state.inner.packuments.admissions;
        let upstream_admission = admissions.acquire(DocumentSource::Upstream(namespace)).await;
        if !state.inner.proxy.packument_refetches.claim_forced(namespace.to_owned(), name) {
            drop(upstream_admission);
            if !upstream.caches() {
                return Ok(None);
            }
            let admission = admissions.acquire(DocumentSource::Stored).await;
            let cached = read_unpurged_upstream_document(state, namespace, name, REFETCH_INTERVAL)
                .await
                .map_err(|err| PackumentFetchError { seq: 0, error: Arc::new(err) })?;
            return Ok(cached.map(|bytes| AdmittedPackument::new(bytes, admission)));
        }
        let fetched = fetch_and_cache_upstream_packument(
            state,
            namespace,
            upstream,
            name,
            PackumentRead::Revalidate,
        )
        .await?;
        Ok(fetched.map(|bytes| AdmittedPackument::new(bytes, upstream_admission)))
    })
    .await
    .map_err(|failure| failure.error)?;
    Ok(document.map(|document| document.bytes.to_vec()))
}
