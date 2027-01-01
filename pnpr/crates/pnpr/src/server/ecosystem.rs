//! What the non-npm registry surfaces share.
//!
//! Each ecosystem answers under its own prefix ([`Ecosystem::base_path`]).
//! The registry graph is consulted for the selected ecosystem only, so one
//! router can front every ecosystem. This module holds the pieces the Cargo and Python
//! surfaces both need: addressing (which registry, which endpoint URL, which
//! cache headers), the anonymous-readability check, hosted blob downloads,
//! and the proxy cache for an upstream's metadata documents and artifacts.
//! The documents themselves live in [`super::documents`].

use super::{
    AppState,
    authentication::{
        Action,
        authorize,
    },
    not_found,
    package_reads::{
        RegistrySource,
        default_registry_target,
        hosted_read_namespace,
        resolves_to_private_source,
    },
    package_responses::{
        tarball_response,
        tarball_stream_error,
    },
    private_no_cache,
    private_no_cache_keep_immutable,
    request_access::{
        authorized_upstream,
        upstream_cache_namespace,
    },
    upstream_tarballs::cached_upstream_tarball,
};
use axum::response::{
    IntoResponse,
    Response,
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_registry::{
    Ecosystem,
    PackagePattern,
    Registry,
};
use pnpr_storage::streaming;
use pnpr_upstream::{
    FetchOutcome,
    FetchedDocument,
    Upstream,
};
use sha2::{
    Digest,
    Sha256,
};
use ssri::{
    Algorithm,
    Integrity,
};
use std::sync::Arc;

/// The registry a request addressed: the `~<name>` it named, else the
/// configured default target. `None` when the path-less form has no default.
pub(super) fn addressed_registry(
    state: &AppState,
    registry: Option<&str>,
    ecosystem: Ecosystem,
) -> Option<String> {
    match registry {
        Some(name) => state
            .routing()
            .registries
            .addressed(name, ecosystem)
            .map(str::to_string),
        None => default_registry_target(state, ecosystem),
    }
}

/// The two addresses a surface answers on: the default target, and one named
/// registry.
///
/// Route templates rather than URLs, `{registry}` is a path parameter the
/// [`TargetRegistry`](super::TargetRegistry) extractor reads back.
pub(super) fn mount_bases(ecosystem: Ecosystem) -> [String; 2] {
    let prefix = ecosystem.base_path();
    [prefix.clone(), format!("{prefix}/~{{registry}}")]
}

/// The `~<name>` a catch-all path starts with, and the path after it.
pub(super) fn split_registry_prefix(raw_path: &str) -> (Option<&str>, &str) {
    let Some(after_tilde) = raw_path.strip_prefix('~') else {
        return (None, raw_path);
    };
    match after_tilde.split_once('/') {
        Some((registry, rest)) if !registry.is_empty() => (Some(registry), rest),
        _ => (Some(after_tilde), ""),
    }
}

/// The URL clients reach the addressed registry at for `ecosystem`, for the
/// URLs a surface writes into the metadata it serves (a Cargo `config.json`,
/// a Simple API page).
pub(super) fn registry_endpoint(
    state: &AppState,
    ecosystem: Ecosystem,
    registry: Option<&str>,
) -> String {
    let public_url = state.inner.config.http.public_url();
    let public_url = public_url.trim_end_matches('/');
    let base = format!("{public_url}{}", ecosystem.base_path());
    match registry {
        Some(registry) => format!("{base}/~{registry}"),
        None => base,
    }
}

/// The cache headers a response needs so a shared HTTP cache can never replay
/// an authenticated response to an anonymous caller. A response is scoped
/// when `package` resolves, through the addressed registry, to a source whose
/// grants do not let anonymous callers read it, so a URL that
/// answers differently depending on `Authorization` says so. A
/// publicly-readable resolution stays cacheable on both the path-less base
/// (the hot install path) and a named one.
pub(super) fn caller_scoped(
    state: &AppState,
    ecosystem: Ecosystem,
    registry: Option<&str>,
    package: Option<&str>,
    response: Response,
) -> Response {
    caller_scoped_with(state, ecosystem, registry, package, response, Gating::Plain)
}

/// [`caller_scoped`] for the route that serves release records: a gated
/// accepted record keeps its `immutable` signal beside the gating, so a
/// client's own disk cache can keep it for the caller while no shared cache
/// stores it.
pub(super) fn caller_scoped_record(
    state: &AppState,
    ecosystem: Ecosystem,
    registry: Option<&str>,
    package: Option<&str>,
    response: Response,
) -> Response {
    caller_scoped_with(state, ecosystem, registry, package, response, Gating::KeepImmutable)
}

/// How a caller-gated response is marked.
#[derive(Clone, Copy)]
enum Gating {
    Plain,
    KeepImmutable,
}

fn caller_scoped_with(
    state: &AppState,
    ecosystem: Ecosystem,
    registry: Option<&str>,
    package: Option<&str>,
    response: Response,
    gating: Gating,
) -> Response {
    let target = registry.map(str::to_string).or_else(|| default_registry_target(state, ecosystem));
    match (target, package) {
        (Some(target), Some(package))
            if resolves_to_private_source(state, &target, ecosystem, package) =>
        {
            match gating {
                Gating::Plain => private_no_cache(response),
                Gating::KeepImmutable => private_no_cache_keep_immutable(response),
            }
        }
        _ if ecosystem == Ecosystem::Npm
            && state.inner.config.http.cloudflare_cdn.is_some() =>
        {
            super::cdn::public_tarball_response(response)
        }
        _ => response,
    }
}

/// Whether some read of `ecosystem` through `registry` is closed to anonymous
/// callers: a source that no grant lets them read in full, or an upstream
/// source that sends a credential or claims a package they may not have
/// fetched. Drives the Cargo `auth-required` flag, which makes `cargo` send its
/// token on index and download requests too.
pub(super) fn registry_requires_auth(
    state: &AppState,
    registry: &str,
    ecosystem: Ecosystem,
) -> bool {
    let routing = state.routing();
    routing.registries
        .sources(registry, ecosystem)
        .into_iter()
        .any(|source| match routing.registries.get(source) {
            Some(Registry::Hosted { .. }) => routing.hosted
                .get(source)
                .is_some_and(|hosted| !hosted.rules.all_access_admit(&Identity::Anonymous)),
            Some(Registry::Upstream { patterns }) => routing.upstreams
                .get(source)
                .is_some_and(|upstream| !serves_anonymous_callers(upstream, patterns)),
            Some(Registry::Router { .. }) | None => false,
        })
}

/// Whether anonymous callers may read, and have fetched, every package that
/// `upstream` claims with `patterns`.
fn serves_anonymous_callers(
    upstream: &pnpr_config::UpstreamConfig,
    patterns: &[PackagePattern],
) -> bool {
    let claims = if patterns.is_empty() { &[PackagePattern::All][..] } else { patterns };
    let rules = upstream.rules.snapshot();
    upstream.public
        && [Action::Read, Action::Cache]
            .into_iter()
            .all(|action| rules.all_admit_in(action, &Identity::Anonymous, claims))
}

/// The hosted registries of `ecosystem` a request through `registry` can land on.
pub(super) fn hosted_sources(
    state: &AppState,
    registry: &str,
    ecosystem: Ecosystem,
) -> Vec<String> {
    let routing = state.routing();
    let registries = &routing.registries;
    registries
        .sources(registry, ecosystem)
        .into_iter()
        .filter(|source| matches!(registries.get(source), Some(Registry::Hosted { .. })))
        .map(str::to_string)
        .collect()
}

/// The upstream registries of `ecosystem` a request through `registry` can land on.
pub(super) fn upstream_sources(
    state: &AppState,
    registry: &str,
    ecosystem: Ecosystem,
) -> Vec<String> {
    let routing = state.routing();
    let registries = &routing.registries;
    registries
        .sources(registry, ecosystem)
        .into_iter()
        .filter(|source| matches!(registries.get(source), Some(Registry::Upstream { .. })))
        .map(str::to_string)
        .collect()
}

/// A hosted blob of `key` through `source`'s read gate, as a download
/// response; a 404 when the blob is absent.
pub(super) async fn serve_hosted_blob(
    state: &AppState,
    identity: &Identity,
    source: &str,
    key: &CanonicalPackageName,
    filename: &str,
) -> Result<Response, RegistryError> {
    let namespace = hosted_read_namespace(state, identity, source, key.as_str())?;
    let blob = state.inner.storage
        .for_hosted(&namespace, key.ecosystem())
        .open_hosted_blob(key, filename)
        .await?;
    Ok(match blob {
        Some((body, len)) => tarball_response(body, len),
        None => not_found(),
    })
}

/// The upstream behind `source`, authorized for `identity` to read `key`,
/// with its cache namespace.
pub(super) fn upstream_for(
    state: &AppState,
    identity: &Identity,
    source: &RegistrySource,
    key: &CanonicalPackageName,
) -> Result<(Upstream, String), RegistryError> {
    let RegistrySource::Upstream(name) = source else {
        return Err(RegistryError::NotFound);
    };
    authorize(state, identity, source, key.as_str(), Action::Read)?;
    let upstream = authorized_upstream(state, identity, name, &[key.as_str()])?;
    Ok((upstream, upstream_cache_namespace(state, name)))
}

/// An upstream metadata document to read through the proxy cache.
pub(super) struct UpstreamDocument<'request> {
    /// The cache key.
    pub(super) name: &'request CanonicalPackageName,
    /// The path relative to the upstream's base URL.
    pub(super) relative_path: &'request str,
    pub(super) accept: Option<&'request str>,
    pub(super) limit: usize,
}

/// A fresh cached copy of an upstream document, else the document fetched
/// and cached, `encode` turns the fetched response into the cached bytes,
/// so a surface can keep the response URL beside the body. A definitive
/// upstream 404 purges the cache entry. On an upstream failure a stale
/// cached copy is served instead, so a transient outage does not break
/// resolution of what was already known.
pub(super) async fn load_upstream_document(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    request: UpstreamDocument<'_>,
    encode: impl FnOnce(FetchedDocument) -> Result<Vec<u8>, RegistryError>,
) -> Result<Option<Vec<u8>>, RegistryError> {
    let storage = &state.inner.storage;
    let ttl = upstream.packument_ttl().unwrap_or(state.inner.config.http.packument_ttl);
    if let Some(bytes) = storage.read_upstream_document(namespace, request.name, ttl).await? {
        return Ok(Some(bytes));
    }
    let fetched = upstream.fetch_document(request.relative_path, request.accept, request.limit);
    match fetched.await.and_then(|outcome| match outcome {
        FetchOutcome::Ok(document) => encode(document).map(Some),
        FetchOutcome::NotFound => Ok(None),
    }) {
        Ok(Some(bytes)) => {
            storage.write_upstream_document(namespace, request.name, &bytes).await?;
            Ok(Some(bytes))
        }
        Ok(None) => {
            storage.remove_upstream_package(namespace, request.name).await?;
            Ok(None)
        }
        Err(err) => match storage.read_upstream_document_any(namespace, request.name).await? {
            Some(stale) => {
                tracing::warn!(
                    ?err,
                    package = %request.name.as_str(),
                    "upstream document refresh failed; serving the stale cached copy",
                );
                Ok(Some(stale))
            }
            None => Err(err),
        },
    }
}

/// Sub-caches nested inside an upstream's cache namespace directory so
/// [`crate::cache_maintenance::active_cache_namespaces`] and orphan pruning
/// retain and reclaim the upstream's whole tree under `<cache>/<namespace>/`
/// without colliding with `<cache>/<namespace>/packages/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpstreamCacheSubtree<'key> {
    /// Cargo `.crate` and Python wheel or sdist blobs keyed by SRI integrity.
    Artifact(&'key [u8]),
    /// Python PEP 658 `.metadata` documents keyed by URL and descriptor.
    Metadata(&'key [u8]),
    /// OCI upstream manifests keyed by tag or digest reference.
    OciManifest(&'key [u8]),
    /// OCI upstream blobs.
    OciBlobs,
}

impl UpstreamCacheSubtree<'_> {
    #[must_use]
    pub(crate) fn within(self, namespace: &str) -> String {
        match self {
            Self::Artifact(key) => format!("{namespace}/artifacts/{}", sha256_hex(key)),
            Self::Metadata(key) => format!("{namespace}/metadata/{}", sha256_hex(key)),
            Self::OciManifest(key) => format!("{namespace}/oci-manifests/{}", sha256_hex(key)),
            Self::OciBlobs => format!("{namespace}/oci-blobs"),
        }
    }
}

/// Serve an upstream artifact: the cached copy when there is one, else the
/// bytes streamed from `url` into the cache while verified against
/// `integrity` (see `streaming::stream_verified_to_cache` for what a
/// mismatch can and cannot do). A `cache: false` upstream streams through a
/// verified temp file instead.
pub(super) async fn serve_upstream_artifact(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
    url: &str,
    integrity: &Integrity,
) -> Response {
    if let Some(response) =
        cached_upstream_artifact(state, upstream, namespace, (name, filename), integrity).await
    {
        return response;
    }
    let namespace = artifact_namespace(namespace, integrity);
    let namespace = namespace.as_str();
    let response = match upstream.fetch_artifact_response(url).await {
        Ok(FetchOutcome::Ok(response)) => response,
        Ok(FetchOutcome::NotFound) => return not_found(),
        Err(err) => return err.into_response(),
    };
    let write = match state.inner.storage.open_upstream_blob_tmp(namespace, name, filename).await {
        Ok(write) => write,
        Err(err) => return err.into_response(),
    };
    let max_bytes = state.max_tarball_bytes();
    if !upstream.caches() {
        return match streaming::download_verified_to_temp(response, write, integrity, max_bytes)
            .await
        {
            Ok((file, len, tmp_path)) => {
                tarball_response(streaming::stream_file_and_remove(file, tmp_path), Some(len))
            }
            Err(err) => tarball_stream_error(err, name, filename).into_response(),
        };
    }
    match streaming::stream_verified_to_cache(response, write, integrity, max_bytes) {
        Ok(body) => tarball_response(body, None),
        Err(err) => tarball_stream_error(err, name, filename).into_response(),
    }
}

/// The cached copy of an upstream artifact, when `upstream` caches and one is
/// stored.
pub(super) async fn cached_upstream_artifact(
    state: &AppState,
    upstream: &Upstream,
    namespace: &str,
    (name, filename): (&CanonicalPackageName, &str),
    integrity: &Integrity,
) -> Option<Response> {
    if !upstream.caches() {
        return None;
    }
    let namespace = artifact_namespace(namespace, integrity);
    cached_upstream_tarball(state, &namespace, name, filename).await
}

fn artifact_namespace(namespace: &str, integrity: &Integrity) -> String {
    UpstreamCacheSubtree::Artifact(integrity.to_string().as_bytes()).within(namespace)
}

/// The SRI form of a lowercase hex SHA-256, or `None` when it is not one.
pub(super) fn sha256_integrity(hex: &str) -> Option<Integrity> {
    Integrity::from_hex(hex, Algorithm::Sha256).ok()
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The redirect guard of an upstream client: the upstream's own origin, the
/// well-known artifact hosts of its ecosystem, and the registries the current
/// graph allows.
pub(super) fn upstream_fetch_guard(
    guard_context: &super::registry_graph::UpstreamGuardContext,
    upstream: &pnpr_config::UpstreamConfig,
) -> pnpm_network::RedirectGuard {
    let guard_context = Arc::clone(guard_context);
    let base = url::Url::parse(&upstream.url).ok();
    Arc::new(move |url| {
        let Some(base) = &base else { return false };
        let allows_registry = || {
            guard_context
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .allows_registry(url.as_str())
        };
        is_fetchable_artifact_url(url)
            && (url.origin() == base.origin()
                || pnpr_upstream::oci_download_allowed(base, url)
                || allows_registry()
                || (base.as_str() == "https://index.crates.io/"
                    && url.origin().ascii_serialization() == "https://static.crates.io")
                || (base.origin().ascii_serialization() == "https://pypi.org"
                    && base.path().trim_end_matches('/') == "/simple"
                    && url.origin().ascii_serialization() == "https://files.pythonhosted.org")
                || github_download_allowed(base, url))
    })
}

/// Whether a GitHub upstream may fetch `url`: a release download on
/// github.com for the API, and GitHub's release storage, where both redirect.
fn github_download_allowed(base: &url::Url, url: &url::Url) -> bool {
    let target = url.origin().ascii_serialization();
    match base
        .origin()
        .ascii_serialization()
        .as_str()
    {
        "https://api.github.com" => {
            matches!(
                target.as_str(),
                "https://github.com" | "https://release-assets.githubusercontent.com",
            )
        }
        "https://github.com" => target == "https://release-assets.githubusercontent.com",
        _ => false,
    }
}

/// Whether an artifact URL published by an upstream may be fetched: HTTP(S)
/// without embedded credentials.
pub(super) fn is_fetchable_artifact_url(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
}

#[cfg(test)]
mod tests;
