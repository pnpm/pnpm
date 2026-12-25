pub(in crate::server) mod purge;

pub(super) use missing_versions::{
    PackumentRefetches,
    REFETCH_INTERVAL,
    reload_source_packument_lacking_version,
    reload_upstream_packument_for_expired_tarball,
    reload_upstream_packument_lacking_version,
};
pub(super) use purge::cache_upstream_packument;
pub(super) use serving::serve_packument_via_upstream;
pub(super) use write_order::{
    CommitMark,
    Currency,
    PackumentWriteOrder,
    PurgeRemoval,
    WriteVerdict,
};

use super::{
    AppState,
    authentication::{
        Action,
        authorize,
    },
    package_reads::{
        HostedGate,
        RegistrySource,
        default_registry_target,
        hosted_gate,
        hosted_read_namespace,
        resolve_registry_source,
    },
    package_responses::processing::admission::{
        DocumentSource,
        SourceAdmission,
    },
    release_age::{
        filter_source_packument,
        record_dist_tags,
    },
    request_access::{
        authorized_upstream,
        upstream_cache_namespace,
    },
    timed,
};
use axum::body::Bytes;
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_registry::Ecosystem;
use pnpr_upstream::{
    CacheValidators,
    Upstream,
};
use purge::{
    purge_cached_package,
    read_unpurged_upstream_document,
    read_unpurged_upstream_document_any,
};
use std::{
    future::Future,
    sync::Arc,
    time::Duration,
};

mod missing_versions;
mod serving;
mod write_order;

/// The stored packument of whichever source a registry routes this package to.
///
/// An upstream registry's per-package rules gate the read, and the hosted gate
/// answers a denial itself, a not-found mask or an explicit-rule 401/403.
/// Both are the same checks the registry packument handler applies.
pub(super) async fn read_source_packument(
    state: &AppState,
    identity: &Identity,
    resolved_source: &RegistrySource,
    name: &CanonicalPackageName,
) -> Result<Option<LoadedPackument>, RegistryError> {
    match resolved_source {
        RegistrySource::Upstream(source) => {
            authorize(state, identity, resolved_source, name.as_str(), Action::Read)?;
            load_upstream_packument_for(state, identity, source, name).await
        }
        RegistrySource::Hosted(source) => {
            let namespace = hosted_read_namespace(state, identity, source, name.as_str())?;
            state.inner.storage
                .for_hosted(&namespace, pnpr_registry::Ecosystem::Npm)
                .read_hosted_document(name)
                .await
                .map(|bytes| bytes.map(LoadedPackument::fresh))
        }
        RegistrySource::Unclaimed | RegistrySource::NotFound => Ok(None),
    }
}

/// Load an upstream route's packument: a fresh per-registry cache entry when one
/// exists, otherwise a coalesced fetch through the registry (with its server-side credential)
/// written back to the same namespace. Concurrent requests for the same package/namespace
/// are coalesced so concurrent cache misses do not hammer the upstream registry.
pub(super) async fn load_upstream_packument(
    state: &AppState,
    namespace: &str,
    upstream: &Upstream,
    name: &CanonicalPackageName,
    ttl: Duration,
) -> Result<Option<LoadedPackument>, RegistryError> {
    if upstream.caches() {
        let cached = read_cached_upstream_packument(state, namespace, name, ttl);
        if let Some(bytes) =
            state.inner.packuments.admissions.serve(DocumentSource::Stored, cached).await?
        {
            return Ok(Some(LoadedPackument::fresh(bytes)));
        }
    }
    let document = Box::pin(fetch_coalesced_upstream_packument(
        state,
        namespace,
        upstream,
        name,
        PackumentRead::Cached(ttl),
    ))
    .await?;
    Ok(document.map(|document| document.loaded()))
}

async fn read_cached_upstream_packument(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
    ttl: Duration,
) -> Result<Option<Vec<u8>>, RegistryError> {
    let bytes = timed(
        "packument:cache_read",
        name.as_str(),
        read_unpurged_upstream_document(state, namespace, name, ttl),
    )
    .await?;
    if bytes.is_some() {
        state.inner.metrics.record_cache_hit();
    } else {
        state.inner.metrics.record_cache_miss();
    }
    Ok(bytes)
}

pub(super) struct LoadedPackument {
    pub(super) bytes: Vec<u8>,
    pub(super) stale_error: Option<Arc<RegistryError>>,
}

impl LoadedPackument {
    fn fresh(bytes: Vec<u8>) -> Self {
        Self { bytes, stale_error: None }
    }
}

pub(super) struct AdmittedPackument {
    stale_error: Option<Arc<RegistryError>>,
    pub(super) bytes: Bytes,
    _admission: SourceAdmission,
}

impl AdmittedPackument {
    fn new(bytes: Vec<u8>, admission: SourceAdmission) -> Arc<Self> {
        Arc::new(Self { bytes: bytes.into(), stale_error: None, _admission: admission })
    }

    fn loaded(&self) -> LoadedPackument {
        LoadedPackument { bytes: self.bytes.to_vec(), stale_error: self.stale_error.clone() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PackumentRead {
    Cached(Duration),
    MissingVersion,
    Revalidate,
}

impl PackumentRead {
    fn ttl(self) -> Option<Duration> {
        match self {
            Self::Cached(ttl) => Some(ttl),
            Self::MissingVersion => Some(REFETCH_INTERVAL),
            Self::Revalidate => None,
        }
    }
}

/// A flight failure paired with the start sequence of the fetch that observed
/// it, so an authoritative rejection is ordered against later writes.
#[derive(Clone)]
pub(super) struct PackumentFetchError {
    pub(super) seq: u64,
    pub(super) error: Arc<RegistryError>,
}

pub(super) async fn fetch_coalesced_upstream_packument(
    state: &AppState,
    namespace: &str,
    upstream: &Upstream,
    name: &CanonicalPackageName,
    read: PackumentRead,
) -> Result<Option<Arc<AdmittedPackument>>, RegistryError> {
    upstream.ensure_may_fetch()?;
    fetch_coalesced_upstream_packument_keyed(state, namespace, upstream, name, read)
        .await
        .map_err(|failure| RegistryError::Shared(failure.error))
}

async fn fetch_coalesced_upstream_packument_keyed(
    state: &AppState,
    namespace: &str,
    upstream: &Upstream,
    name: &CanonicalPackageName,
    read: PackumentRead,
) -> Result<Option<Arc<AdmittedPackument>>, PackumentFetchError> {
    let key = (namespace.to_string(), name.clone(), PackumentFlightKind::Read(read));
    coalesce_upstream_packument_keyed(state, key, || async {
        let admission =
            state.inner.packuments.admissions.acquire(DocumentSource::Upstream(namespace)).await;
        match fetch_and_cache_upstream_packument(state, namespace, upstream, name, read).await {
            Ok(fetched) => Ok(fetched.map(|bytes| AdmittedPackument::new(bytes, admission))),
            Err(failure) if matches!(read, PackumentRead::Cached(_)) => {
                let stale = recover_stale_upstream_packument(
                    state,
                    namespace,
                    upstream,
                    name,
                    RegistryError::Shared(Arc::clone(&failure.error)),
                )
                .await
                .map_err(|err| PackumentFetchError { seq: failure.seq, error: Arc::new(err) })?;
                Ok(stale.map(|bytes| {
                    Arc::new(AdmittedPackument {
                        bytes: bytes.into(),
                        stale_error: Some(failure.error),
                        _admission: admission,
                    })
                }))
            }
            Err(failure) => Err(failure),
        }
    })
    .await
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PackumentFlightKind {
    Read(PackumentRead),
    ForcedRefresh,
}

/// Run `read` as the one in-flight read of an upstream package's packument,
/// or wait for the read already in flight for it.
async fn coalesce_upstream_packument_keyed<Read, Pending>(
    state: &AppState,
    key: (String, CanonicalPackageName, PackumentFlightKind),
    read: Read,
) -> Result<Option<Arc<AdmittedPackument>>, PackumentFetchError>
where
    Read: FnOnce() -> Pending + Send,
    Pending: Future<Output = Result<Option<Arc<AdmittedPackument>>, PackumentFetchError>> + Send,
{
    Box::pin(state.inner.proxy.packument_singleflight.work(key, || Box::pin(read()))).await
}

/// Refresh expired metadata in the background after serving a cached tarball.
/// The singleflight coalesces with foreground reads, and a per-package claim
/// throttles retries after an upstream failure leaves the metadata stale.
pub(in crate::server) fn schedule_packument_revalidation(
    state: &AppState,
    namespace: String,
    upstream: Upstream,
    name: CanonicalPackageName,
    ttl: Duration,
) {
    if upstream.ensure_may_fetch().is_err() {
        return;
    }
    let Some(slot) =
        state.inner.proxy.packument_refetches.try_claim_revalidation(namespace.clone(), &name)
    else {
        return;
    };
    let state = state.clone();
    tokio::spawn(async move {
        let _slot = slot;
        if let Err(failure) = fetch_coalesced_upstream_packument_keyed(
            &state,
            &namespace,
            &upstream,
            &name,
            PackumentRead::Cached(ttl),
        )
        .await
        {
            if is_auth_rejection(&failure.error) {
                // An authoritative access rejection (401/403/410) means the
                // cached document must not keep serving stale bytes.
                let _ = purge_cached_package(&state, &namespace, &name, failure.seq).await;
            }
            tracing::debug!(
                error = %failure.error.log_message(),
                package = %name.as_str(),
                "background packument revalidation failed",
            );
        }
    });
}

/// Whether an upstream fetch error is an authoritative access rejection
/// (401/403/410) that invalidates any cached copy of the package.
fn is_auth_rejection(err: &RegistryError) -> bool {
    match err {
        RegistryError::UpstreamStatus { status, .. } => matches!(status, 401 | 403 | 410),
        RegistryError::Shared(inner) => is_auth_rejection(inner),
        _ => false,
    }
}

async fn fetch_and_cache_upstream_packument(
    state: &AppState,
    namespace: &str,
    upstream: &Upstream,
    name: &CanonicalPackageName,
    read: PackumentRead,
) -> Result<Option<Vec<u8>>, PackumentFetchError> {
    if let Some(ttl) = read.ttl()
        && upstream.caches()
        && let Ok(Some(bytes)) = read_unpurged_upstream_document(state, namespace, name, ttl).await
    {
        return Ok(Some(bytes));
    }

    let fetch_seq = state.inner.proxy.packument_writes.begin_fetch();
    let fail = |err: RegistryError| PackumentFetchError { seq: fetch_seq, error: Arc::new(err) };
    let fetched = timed("packument:upstream_fetch", name.as_str(), async {
        match read {
            PackumentRead::Cached(_) => {
                upstream.fetch_packument(name, &CacheValidators::default()).await
            }
            PackumentRead::MissingVersion | PackumentRead::Revalidate => {
                upstream.revalidate_packument(name).await
            }
        }
    })
    .await
    .map_err(fail)?;
    let cached = cache_upstream_packument(state, namespace, upstream, name, fetched, fetch_seq)
        .await
        .map_err(fail)?;
    // An upstream that caches nothing stores no document for the history to
    // follow.
    if upstream.caches()
        && let Some(bytes) = &cached
    {
        record_dist_tags(state, (upstream.name(), namespace), name, (bytes, fetch_seq));
    }
    Ok(cached)
}

/// Serializes the writes to one upstream package's cached packument: a refresh,
/// a purge, and publishing computed integrities. The lock is striped and shared
/// with hosted publishes, so no network I/O may run under it.
pub(super) async fn lock_upstream_package<'a>(
    state: &'a AppState,
    namespace: &str,
    name: &CanonicalPackageName,
) -> tokio::sync::MutexGuard<'a, ()> {
    let lock_key = upstream_package_key(namespace, name);
    state.inner.locks.packages.lock(&lock_key).await
}

pub(super) fn upstream_package_generation(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
) -> u64 {
    state.inner.locks.packages.generation(&upstream_package_key(namespace, name))
}

/// Retire what was derived from the package's cached document before a
/// refresh or purge changes it. Hold the returned guard until the change is
/// written.
pub(super) fn invalidate_upstream_package<'state>(
    state: &'state AppState,
    namespace: &str,
    name: &CanonicalPackageName,
) -> crate::server::upstream_tarballs::InvalidateOnDrop<'state> {
    state.inner.locks.packages.advance_generation(&upstream_package_key(namespace, name));
    state.inner.proxy.dists.tarball_dists.invalidate_until_dropped(namespace.to_owned(), name)
}

fn upstream_package_key(namespace: &str, name: &CanonicalPackageName) -> String {
    format!("upstream:{namespace}:{}", name.as_str())
}

/// Serve a stale cache entry only when an upstream fetch failed transiently.
/// Authoritative client errors and cache-disabled upstreams preserve the fetch
/// error, while transport, server, and open-circuit failures may use bytes from
/// the same upstream namespace.
pub(super) async fn recover_stale_upstream_packument(
    state: &AppState,
    namespace: &str,
    upstream: &Upstream,
    name: &CanonicalPackageName,
    err: RegistryError,
) -> Result<Option<Vec<u8>>, RegistryError> {
    if !err.is_transient_upstream_error() || !upstream.caches() {
        return Err(err);
    }
    let Some(bytes) = read_unpurged_upstream_document_any(state, namespace, name).await? else {
        return Err(err);
    };
    // The upstream error may embed credentials in its request URL, so only its
    // credential-redacted rendering is safe to log.
    tracing::warn!(
        error = %err.log_message(),
        package = %name.as_str(),
        "upstream packument refetch failed; serving stale cache",
    );
    Ok(Some(bytes))
}

/// Authorize and load an upstream registry's packument bytes (from its per-registry
/// private cache, else a fresh fetch through the registry), or a [`Response`](axum::response::Response)
/// error the caller should return. Shared by the packument and version-manifest
/// serving paths.
pub(super) async fn load_upstream_packument_for(
    state: &AppState,
    identity: &Identity,
    upstream: &str,
    name: &CanonicalPackageName,
) -> Result<Option<LoadedPackument>, RegistryError> {
    let namespace = upstream_cache_namespace(state, upstream);
    let upstream = authorized_upstream(state, identity, upstream)?;
    let ttl = upstream.packument_ttl().unwrap_or(state.inner.config.http.packument_ttl);
    load_upstream_packument(state, &namespace, &upstream, name, ttl).await
}

/// Load a package's packument through the addressed `/~<name>/` (or,
/// path-less, the default-target registry), resolving to one concrete origin and
/// reading there, with no fall-through, then hide what the origin's
/// `minimumReleaseAge` holds back. `Ok(None)` is a definitive not-found
/// (unknown package, no route, no default target, or an unauthorized private
/// hosted registry). Used by the readers that aren't
/// packument/tarball/version-manifest (e.g. `dist-tags`).
pub(super) async fn load_packument_for_read(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    name: &CanonicalPackageName,
) -> Result<Option<serde_json::Value>, RegistryError> {
    let target = match registry {
        Some(registry) => registry.to_string(),
        None => match default_registry_target(state, Ecosystem::Npm) {
            Some(target) => target,
            None => return Ok(None),
        },
    };
    let resolved_source = resolve_registry_source(state, &target, name.as_str());
    let Some(bytes) = load_source_packument_bytes(state, identity, &resolved_source, name).await?
    else {
        return Ok(None);
    };
    let mut packument = serde_json::from_slice(&bytes)?;
    filter_source_packument(state, &resolved_source, name, &mut packument).await?;
    Ok(Some(packument))
}

async fn load_source_packument_bytes(
    state: &AppState,
    identity: &Identity,
    resolved_source: &RegistrySource,
    name: &CanonicalPackageName,
) -> Result<Option<Vec<u8>>, RegistryError> {
    // The resolved registry's per-package rules apply to every served read,
    // upstream or hosted; otherwise a restricted package would leak (e.g.
    // its dist-tags) through these path-less readers. A hosted denial is a
    // not-found mask rather than a 401/403 that reveals existence (see
    // `serve_registry_packument`).
    match resolved_source {
        RegistrySource::Upstream(source) => {
            authorize(state, identity, resolved_source, name.as_str(), Action::Read)?;
            load_upstream_packument_for(state, identity, source, name).await
                .map(|doc| doc.map(|doc| doc.bytes))
        }
        RegistrySource::Hosted(source) => {
            let namespace = match hosted_gate(state, identity, source, name.as_str()) {
                HostedGate::Allowed(namespace) => namespace,
                HostedGate::MaskNotFound => return Ok(None),
                HostedGate::Denied(err) => return Err(err),
            };
            state.inner.storage
                .for_hosted(&namespace, pnpr_registry::Ecosystem::Npm)
                .read_hosted_document(name)
                .await
        }
        RegistrySource::Unclaimed | RegistrySource::NotFound => Ok(None),
    }
}
