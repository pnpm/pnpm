pub(super) use self::{
    background_scan::{
        BackgroundTarScans,
        schedule_cached_tarball_scan,
    },
    bound_dists::{
        BoundTarballDists,
        InvalidateOnDrop,
    },
    cached::verified_cached_tarball,
    swr::{
        expired_document_stamp,
        open_recent_cached_upstream_tarball,
    },
};

use self::background_scan::{
    PromotedTarballScan,
    schedule_deferred_cached_tarball_scan,
};
use super::{
    AppState,
    not_found,
    osv_filtering::ensure_osv_allowed,
    package_responses::{
        TarballDist,
        expected_tarball_dist,
        expected_timed_tarball_dist,
        tarball_response,
        tarball_stream_error,
    },
    release_age::{
        ensure_upstream_version_allowed,
        may_hold_back,
    },
    request_access::{
        authorized_upstream,
        upstream_cache_namespace,
    },
    timed,
    upstream_packuments::{
        load_upstream_packument,
        reload_upstream_packument_lacking_version,
    },
};
use axum::response::{
    IntoResponse,
    Response,
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_storage::streaming;
use pnpr_upstream::{
    FetchOutcome,
    Upstream,
    UpstreamTarballRoute,
};
use ssri::Integrity;
use std::time::Duration;

mod background_scan;
mod bound_dists;
mod cached;
mod expired_signature;
mod swr;

use self::expired_signature::{
    retry_expired_signed_tarball,
    should_refresh_signed_tarball_url,
};

/// Serve a tarball through an upstream's `/~<name>/` endpoint. The version's
/// `dist.integrity` is read from the upstream's own packument (served from the
/// private cache when fresh), and the bytes are verified against it. Both the
/// packument and the verified tarball are cached under the upstream's private
/// namespace, so a private upstream's content never lands in the shared proxy
/// mirror yet is not re-fetched on every request.
pub(super) async fn serve_tarball_via_upstream(
    state: &AppState,
    identity: &Identity,
    upstream: &str,
    raw_name: &str,
    filename: &str,
) -> Response {
    let name = match CanonicalPackageName::parse(raw_name, pnpr_package_name::Ecosystem::Npm) {
        Ok(name) => name,
        Err(err) => return err.into_response(),
    };
    let (filename, parsed_version) = match tarball_cache_name(&name, filename) {
        Ok(named) => named,
        Err(err) => return err.into_response(),
    };
    let client = match authorized_upstream(state, identity, upstream) {
        Ok(upstream) => upstream,
        Err(err) => return err.into_response(),
    };
    if let Err(err) = screen_parsed_version(state, &name, parsed_version.as_deref()) {
        return err.into_response();
    }
    if let Some(cache) =
        super::version_tarballs::ImmutablePackage::for_upstream(state, upstream, &name)
    {
        match cache.by_filename(&client, &filename, parsed_version.as_deref()).await {
            Ok(Some(response)) => return response,
            Ok(None) => {}
            Err(err) => return err.into_response(),
        }
    }
    let namespace = upstream_cache_namespace(state, upstream);
    Box::pin(serve_authorized_upstream_tarball(
        state,
        &client,
        &namespace,
        &name,
        &filename,
        parsed_version.as_deref(),
    ))
    .await
}

pub(super) async fn serve_authorized_upstream_tarball(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
    parsed_version: Option<&str>,
) -> Response {
    if let Some(response) =
        Box::pin(serve_swr_tarball(state, upstream, namespace, name, filename, parsed_version))
            .await
    {
        return response;
    }
    let ttl = upstream.packument_ttl().unwrap_or(state.inner.config.http.packument_ttl);
    let dist =
        Box::pin(bind_tarball_to_packument(state, upstream, namespace, name, filename, ttl)).await;
    let dist = match dist {
        Ok(Some(dist)) => dist,
        Ok(None) => return not_found(),
        Err(err) => return err.into_response(),
    };
    if let Err(err) =
        screen_bound_version(state, (upstream, namespace, name), &dist, parsed_version).await
    {
        return err.into_response();
    }
    let TarballDist { route, integrity, unpacked_size, .. } = dist;
    let tarball = UpstreamTarball {
        namespace,
        name,
        filename,
        route: &route,
        integrity: &integrity,
        unpacked_size,
        manifest_generation: None,
    };
    if upstream.caches()
        && let Some(response) = cached_upstream_tarball(state, namespace, name, filename).await
    {
        schedule_cached_tarball_scan(state, tarball);
        return response;
    }

    fetch_upstream_tarball(state, upstream, tarball).await
}

async fn serve_swr_tarball(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
    parsed_version: Option<&str>,
) -> Option<Response> {
    match Box::pin(swr::serve_stale_while_revalidating_tarball(
        state,
        upstream,
        namespace,
        name,
        filename,
        parsed_version,
    ))
    .await
    {
        Ok(Some(response)) => Some(response),
        Ok(None) => None,
        Err(err) => Some(err.into_response()),
    }
}

/// The cache path segment a tarball request names, and the version its
/// filename declares when it is canonical.
///
/// A canonical `<basename>-<version>.tgz` (or the scoped wire form) is
/// normalized as usual. A non-canonical basename preserved verbatim from the
/// upstream's `dist.tarball` (see `pnpr_upstream::rewrite_tarball_urls`) is
/// accepted opaquely so long as it is safe as a cache path segment, the
/// packument match is what authorizes it, binding it to a declared version and
/// integrity. Rejecting it here would make such a version un-fetchable through
/// the very URL this server advertised.
pub(super) fn tarball_cache_name(
    name: &CanonicalPackageName,
    filename: &str,
) -> Result<(String, Option<String>), RegistryError> {
    match name.parse_tarball_name(filename) {
        Ok((canonical, version)) => Ok((canonical, Some(version))),
        Err(_) if pnpr_package_name::is_safe_path_segment(filename) => {
            Ok((filename.to_string(), None))
        }
        Err(err) => Err(err),
    }
}

/// Where a served upstream tarball's bytes came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TarballOrigin {
    /// The namespaced cache, verified when it was written.
    Cache,
    /// The upstream, verified against `dist.integrity` as it streams.
    Upstream,
}

/// Serve an upstream tarball whose version and integrity the caller already
/// read from the packument, so it is not parsed again.
pub(super) async fn serve_bound_upstream_tarball(
    state: &AppState,
    upstream: &Upstream,
    tarball: UpstreamTarball<'_>,
    version: &str,
) -> (Response, TarballOrigin) {
    if let Err(err) = ensure_osv_allowed(state, tarball.name, version) {
        return (err.into_response(), TarballOrigin::Upstream);
    }
    if upstream.caches() {
        match cached::bound_cached_tarball(state, &tarball).await {
            Ok(Some(response)) => {
                schedule_cached_tarball_scan(state, tarball);
                return (response, TarballOrigin::Cache);
            }
            Ok(None) => {}
            Err(err) => return (err.into_response(), TarballOrigin::Cache),
        }
    }
    (fetch_upstream_tarball(state, upstream, tarball).await, TarballOrigin::Upstream)
}

/// Bind a tarball request to the version and integrity the upstream's own
/// packument declares for it. `None` means the packument names no such
/// tarball. A binding read under a fresh cached packument answers from
/// [`BoundTarballDists`] until that packument changes.
pub(super) async fn bind_tarball_to_packument(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
    ttl: Duration,
) -> Result<Option<TarballDist>, RegistryError> {
    let bound = &state.inner.proxy.dists.tarball_dists;
    let epoch = bound.epoch(namespace, name);
    let stamp = if upstream.caches() {
        state.inner.storage.fresh_upstream_document_stamp(namespace, name, ttl).await?
    } else {
        None
    };
    if let Some(stamp) = stamp
        && let Some(dist) = bound.get(namespace, name, filename, stamp)
    {
        return Ok(Some(dist));
    }
    let dist = read_tarball_dist(state, upstream, namespace, name, filename, ttl).await?;
    if let (Some(stamp), Some(dist)) = (stamp, &dist) {
        bound.put(namespace.to_owned(), name, filename.to_owned(), stamp, dist, epoch);
    }
    Ok(dist)
}

async fn read_tarball_dist(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
    ttl: Duration,
) -> Result<Option<TarballDist>, RegistryError> {
    let packument = timed(
        "tarball:packument_load",
        name.as_str(),
        load_upstream_packument(state, namespace, upstream, name, ttl),
    )
    .await?;
    let Some(packument) = packument else {
        return Ok(None);
    };
    let mut result = parse_tarball_dist(state, packument.bytes, (upstream, name), filename).await;
    if matches!(result, Ok(None))
        && let Some(err) = packument.stale_error
    {
        return Err(RegistryError::Shared(err));
    }
    if matches!(result, Ok(None))
        && let Some(packument) =
            reload_upstream_packument_lacking_version(state, namespace, upstream, name).await?
    {
        result = parse_tarball_dist(state, packument, (upstream, name), filename).await;
    }
    if result.is_ok() {
        return result;
    }
    super::upstream_integrity::wait_for_pin(state, namespace, upstream, name, filename).await?;
    let Some(packument) = state.inner.storage.read_upstream_document_any(namespace, name).await?
    else {
        return result;
    };
    parse_tarball_dist(state, packument, (upstream, name), filename).await
}

/// The dist `filename` binds to in `packument`, with the version's publish
/// time when `upstream` has a `minimumReleaseAge`.
async fn parse_tarball_dist(
    state: &AppState,
    packument: Vec<u8>,
    (upstream, name): (&Upstream, &CanonicalPackageName),
    filename: &str,
) -> Result<Option<TarballDist>, RegistryError> {
    let name = name.clone();
    let filename = filename.to_string();
    let bind = if may_hold_back(state, (upstream.name(), &name)) {
        expected_timed_tarball_dist
    } else {
        expected_tarball_dist
    };
    state.inner.packuments.workers.run(move || bind(&packument, &name, &filename)).await?
}

/// Screen the version a canonical filename declares, so an advisory-blocked
/// version fails before the packument is loaded.
pub(super) fn screen_parsed_version(
    state: &AppState,
    name: &CanonicalPackageName,
    parsed_version: Option<&str>,
) -> Result<(), RegistryError> {
    let Some(version) = parsed_version else {
        return Ok(());
    };
    ensure_osv_allowed(state, name, version)
}

/// Screen the version a tarball request bound to: against OSV advisories,
/// unless [`screen_parsed_version`] already did, and against the upstream's
/// `minimumReleaseAge`.
pub(super) async fn screen_bound_version(
    state: &AppState,
    bound: (&Upstream, &str, &CanonicalPackageName),
    dist: &TarballDist,
    parsed_version: Option<&str>,
) -> Result<(), RegistryError> {
    recheck_osv(state, bound.2, &dist.version, parsed_version)?;
    ensure_upstream_version_allowed(state, bound, &dist.version, &dist.published).await
}

/// Screen the packument-resolved version when the filename declared a
/// different one; the filename's own version was already screened.
pub(super) fn recheck_osv(
    state: &AppState,
    name: &CanonicalPackageName,
    version: &str,
    parsed_version: Option<&str>,
) -> Result<(), RegistryError> {
    if parsed_version == Some(version) {
        return Ok(());
    }
    ensure_osv_allowed(state, name, version)
}

/// The tarball an upstream fetch is about to stream.
#[derive(Clone, Copy)]
pub(super) struct UpstreamTarball<'a> {
    pub(super) namespace: &'a str,
    pub(super) name: &'a CanonicalPackageName,
    pub(super) filename: &'a str,
    pub(super) route: &'a UpstreamTarballRoute,
    pub(super) integrity: &'a Integrity,
    pub(super) unpacked_size: Option<u64>,
    pub(super) manifest_generation: Option<u64>,
}

/// Fetch the tarball from the upstream and stream it to the client, teeing it
/// into the namespaced cache when the upstream is cacheable.
pub(super) async fn fetch_upstream_tarball(
    state: &AppState,
    upstream: &Upstream,
    tarball: UpstreamTarball<'_>,
) -> Response {
    let UpstreamTarball {
        namespace, name, filename, route, ..
    } = tarball;
    let fetched = timed(
        "tarball:upstream_fetch",
        name.as_str(),
        upstream.fetch_declared_tarball_response(name, filename, route),
    )
    .await;
    let fetched = match fetched {
        Err(err) if should_refresh_signed_tarball_url(route, &err) => {
            retry_expired_signed_tarball(state, upstream, tarball, err).await
        }
        other => other,
    };
    let response = match fetched {
        Ok(FetchOutcome::Ok(response)) => response,
        Ok(FetchOutcome::NotFound) => return not_found(),
        Err(err) => return err.into_response(),
    };
    let write = match state.inner.storage.open_upstream_blob_tmp(namespace, name, filename).await {
        Ok(write) => write,
        Err(err) => return err.into_response(),
    };
    if !upstream.caches() {
        return stream_verified_without_caching(
            response,
            write,
            tarball,
            state.max_tarball_bytes(),
        )
        .await;
    }
    stream_and_record_upstream_tarball(state, response, write, tarball)
}

fn stream_and_record_upstream_tarball(
    state: &AppState,
    response: pnpm_network::ThrottledResponse,
    write: pnpr_storage::BlobWrite,
    tarball: UpstreamTarball<'_>,
) -> Response {
    // The entry is promoted only on an SRI match (see
    // `stream_verified_to_cache`). No `Content-Length` is set: the upstream's
    // is attacker-controlled and unverifiable before streaming, so the body is
    // chunked and the client reads to EOF (then re-verifies the integrity).
    let cached_path = write.final_path().to_path_buf();
    let scan = PromotedTarballScan::new(state, tarball);
    let manifest_generation = tarball.manifest_generation;
    let state = state.clone();
    let max_bytes = state.max_tarball_bytes();
    let streamed = streaming::stream_verified_with_promotion(
        response,
        write,
        tarball.integrity,
        max_bytes,
        move |blob| scan.promote_if_current(state, blob, cached_path, manifest_generation),
    );
    match streamed {
        Ok(body) => tarball_response(body, None),
        Err(err) => tarball_stream_error(err, tarball.name, tarball.filename).into_response(),
    }
}

/// Fetch-through: verify and stream from the temp file, then remove it, so a
/// `cache: false` upstream's tarball is never persisted. `max_bytes` is the
/// most the download may hold.
pub(super) async fn stream_verified_without_caching(
    response: pnpm_network::ThrottledResponse,
    write: pnpr_storage::BlobWrite,
    tarball: UpstreamTarball<'_>,
    max_bytes: u64,
) -> Response {
    let downloaded =
        streaming::download_verified_to_temp(response, write, tarball.integrity, max_bytes).await;
    match downloaded {
        Ok((file, len, tmp_path)) => {
            tarball_response(streaming::stream_file_and_remove(file, tmp_path), Some(len))
        }
        Err(err) => tarball_stream_error(err, tarball.name, tarball.filename).into_response(),
    }
}

/// The response for a cached upstream tarball, or `None` on a cache miss. A
/// cache-open fault is logged and treated as a miss so the caller falls back
/// to the upstream fetch rather than failing the request.
pub(super) async fn cached_upstream_tarball(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
) -> Option<Response> {
    match timed(
        "tarball:cache_read",
        name.as_str(),
        state.inner.storage.open_upstream_blob(namespace, name, filename),
    )
    .await
    {
        Ok(Some((file, len))) => {
            schedule_deferred_cached_tarball_scan(state, namespace, name, filename);
            Some(tarball_response(streaming::stream_file(file), Some(len)))
        }
        Ok(None) => None,
        Err(err) => {
            tracing::warn!(?err, package = %name.as_str(), %filename, "upstream tarball cache open failed");
            None
        }
    }
}
