use super::{
    super::{
        AppState,
        package_responses::{
            TarballDist,
            processing::admission::DocumentSource,
            tarball_response,
        },
        upstream_packuments::{
            lock_upstream_package,
            schedule_packument_revalidation,
        },
    },
    UpstreamTarball,
    parse_tarball_dist,
    schedule_cached_tarball_scan,
    screen_bound_version,
};
use crate::server::release_age::{
    PublishTime,
    needs_publish_time,
};
use axum::response::Response;
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::{
    DocumentStamp,
    streaming,
};
use pnpr_upstream::Upstream;
use std::time::{
    Duration,
    SystemTime,
};

/// The longest a cached tarball is served stale when `storage.cache.maxAge`
/// does not set a shorter retention window.
const DEFAULT_STALE_TARBALL_MAX_AGE: Duration = Duration::from_hours(24 * 30);

struct StaleDocument {
    stamp: DocumentStamp,
    epoch: u64,
}

struct StaleBinding {
    file: tokio::fs::File,
    len: u64,
    dist: TarballDist,
}

/// How a stale dist was resolved: from the binding cache or by parsing the
/// stored packument.
enum StaleDistSource {
    Cached,
    Parsed,
}

/// Serve a cached upstream tarball immediately using stale cached metadata,
/// and refresh that metadata in the background when it has expired.
///
/// A fresh metadata entry stays on the regular binding path, which already
/// answers without an upstream fetch. If the tarball is missing or older than
/// the cache retention window, or stale metadata cannot bind the filename, the
/// caller falls back to the regular path that refreshes metadata first.
pub(super) async fn serve_stale_while_revalidating_tarball(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
    parsed_version: Option<&str>,
) -> Result<Option<Response>, RegistryError> {
    if !upstream.caches() {
        return Ok(None);
    }
    let ttl = upstream.packument_ttl().unwrap_or(state.inner.config.http.packument_ttl);
    let Some(stamp) = expired_document_stamp(state, namespace, name, ttl).await? else {
        return Ok(None);
    };
    let document = StaleDocument {
        stamp,
        epoch: state.inner.proxy.dists.tarball_dists.epoch(namespace, name),
    };
    let Some(binding) =
        open_stale_binding(state, upstream, namespace, name, filename, parsed_version, document)
            .await?
    else {
        return Ok(None);
    };
    schedule_swr(state, upstream, namespace, name, filename, &binding.dist, ttl);
    Ok(Some(tarball_response(streaming::stream_file(binding.file), Some(binding.len))))
}

fn schedule_swr(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
    dist: &TarballDist,
    ttl: Duration,
) {
    schedule_cached_tarball_scan(
        state,
        UpstreamTarball {
            namespace,
            name,
            filename,
            route: &dist.route,
            integrity: &dist.integrity,
            unpacked_size: dist.unpacked_size,
            manifest_generation: None,
        },
    );
    schedule_packument_revalidation(
        state,
        namespace.to_owned(),
        upstream.clone(),
        name.clone(),
        ttl,
    );
}

pub(in crate::server) async fn expired_document_stamp(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
    ttl: Duration,
) -> Result<Option<DocumentStamp>, RegistryError> {
    let Some(stamp) = state.inner.storage.upstream_document_stamp(namespace, name).await? else {
        return Ok(None);
    };
    let fresh = state.inner.storage.fresh_upstream_document_stamp(namespace, name, ttl).await?;
    Ok(fresh.is_none().then_some(stamp))
}

async fn open_stale_binding(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
    parsed_version: Option<&str>,
    document: StaleDocument,
) -> Result<Option<StaleBinding>, RegistryError> {
    let Some((dist, source)) = resolve_stale_dist(
        state,
        upstream,
        namespace,
        name,
        filename,
        parsed_version,
        document.stamp,
    )
    .await?
    else {
        return Ok(None);
    };
    let Some((file, len)) =
        open_recent_cached_upstream_tarball(state, namespace, name, filename).await?
    else {
        return Ok(None);
    };
    // A refresh or purge evicts blobs while holding this lock. Taking it here
    // keeps a binding from before the write from serving a new package state.
    let lock = lock_upstream_package(state, namespace, name).await;
    let current = state.inner.proxy.dists.tarball_dists.epoch(namespace, name) == document.epoch
        && state.inner.storage.upstream_document_stamp(namespace, name).await?
            == Some(document.stamp)
        && !state.inner.proxy.packument_writes.is_purged(namespace.to_owned(), name)
        && !state.inner.storage.is_upstream_package_purged(namespace, name).await?;
    let should_commit = match source {
        StaleDistSource::Cached => false,
        StaleDistSource::Parsed => true,
    };
    if current && should_commit {
        state.inner.proxy.dists.tarball_dists.put(
            namespace.to_owned(),
            name,
            filename.to_owned(),
            document.stamp,
            &dist,
            document.epoch,
        );
    }
    drop(lock);
    Ok(current.then_some(StaleBinding { file, len, dist }))
}

async fn resolve_stale_dist(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
    parsed_version: Option<&str>,
    stamp: DocumentStamp,
) -> Result<Option<(TarballDist, StaleDistSource)>, RegistryError> {
    let dists = &state.inner.proxy.dists.tarball_dists;
    let cached = dists
        .get(namespace, name, filename, stamp)
        .filter(|dist| publish_time_ready(state, upstream, name, &dist.version, &dist.published));
    let (dist, source) = if let Some(dist) = cached {
        (dist, StaleDistSource::Cached)
    } else {
        let _admission = state.inner.packuments.admissions.acquire(DocumentSource::Stored).await;
        let Some(bytes) = state.inner.storage.read_upstream_document_any(namespace, name).await?
        else {
            return Ok(None);
        };
        let Ok(Some(dist)) = parse_tarball_dist(state, bytes, (upstream, name), filename).await
        else {
            return Ok(None);
        };
        if !publish_time_ready(state, upstream, name, &dist.version, &dist.published) {
            return Ok(None);
        }
        (dist, StaleDistSource::Parsed)
    };
    match screen_bound_version(state, (upstream, namespace, name), &dist, parsed_version).await {
        Ok(()) => {}
        Err(RegistryError::ImmatureVersion { .. }) => return Ok(None),
        Err(err) => return Err(err),
    }
    Ok(Some((dist, source)))
}

/// Whether the binding carries the publish time its version needs for release
/// age screening. A binding cached before an upstream enabled
/// `minimumReleaseAge`, or whose stored packument lacks the version's `time`
/// entry, is rebuilt from a refreshed packument instead.
pub(in crate::server) fn publish_time_ready(
    state: &AppState,
    upstream: &Upstream,
    name: &CanonicalPackageName,
    version: &str,
    published: &PublishTime,
) -> bool {
    !needs_publish_time(state, (upstream.name(), name), version)
        || matches!(published, PublishTime::Read(Some(_)))
}

/// Open a cached upstream tarball only while it is within the serving age
/// bound. Older cached tarballs fall back to waiting for metadata refresh.
pub(in crate::server) async fn open_recent_cached_upstream_tarball(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
) -> Result<Option<(tokio::fs::File, u64)>, RegistryError> {
    let found = match state.inner.storage.open_upstream_blob(namespace, name, filename).await {
        Ok(found) => found,
        Err(err) => {
            tracing::warn!(?err, package = %name.as_str(), %filename, "upstream tarball cache open failed");
            return Ok(None);
        }
    };
    let Some((file, len)) = found else {
        return Ok(None);
    };
    let modified = match file.metadata().await.and_then(|metadata| metadata.modified()) {
        Ok(modified) => modified,
        Err(err) => {
            tracing::warn!(?err, package = %name.as_str(), %filename, "upstream tarball cache stat failed");
            return Ok(None);
        }
    };
    let age = SystemTime::now().duration_since(modified).unwrap_or(Duration::ZERO);
    let max_age = state.inner.config.storage.cache.max_age.unwrap_or(DEFAULT_STALE_TARBALL_MAX_AGE);
    if age > max_age {
        return Ok(None);
    }
    Ok(Some((file, len)))
}
