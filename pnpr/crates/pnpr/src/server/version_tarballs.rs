//! The `<name>@<version>` tarball route every registry serves: the published
//! `.tgz`, and on a tar registry the tar it decodes to.
//!
//! A `.tgz` registry serves a hosted version's blob, or an upstream version's
//! cached `.tgz`, under the canonical filename, so a warm hit loads no
//! packument. Otherwise the route reads the version's dist, which a tar
//! registry also needs for the `.tgz` integrity: from a fresh cached upstream
//! packument, else from the upstream's version manifest, else from the
//! packument. A dist read from an upstream is kept in a [`VersionTgzCache`].
//! A hosted tar registry stores no `.tgz`: its stored tar is served instead.

pub(super) use cache::VersionTgzCache;
pub(super) use immutable::ImmutablePackage;

use super::{
    AppState,
    ecosystem::{
        addressed_registry,
        caller_scoped,
    },
    not_found,
    osv_filtering::ensure_osv_allowed,
    package_reads::{
        RegistrySource,
        hosted_read_namespace,
        resolve_registry_source,
        serve_hosted_version_blob,
        serve_registry_tarball,
    },
    package_responses::declared_tarball_integrity,
    release_age::{
        ensure_upstream_version_allowed,
        upstream_policy,
    },
    request_access::{
        authorized_upstream,
        upstream_cache_namespace,
    },
    revision_tarballs::serve_revision_tarball,
    tar_registry::is_tar_registry,
    tar_responses::{
        CachedTgz,
        TarSource,
        TgzTrust,
        stored_tar_response,
        tar_decode_limit,
        tar_response,
    },
    upstream_tarballs::{
        TarballOrigin,
        UpstreamTarball,
        cached_upstream_tarball,
        serve_bound_upstream_tarball,
        tarball_cache_name,
    },
};
use axum::{
    http::{
        HeaderMap,
        StatusCode,
    },
    response::{
        IntoResponse,
        Response,
    },
};
use cache::VersionTgz;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_registry::Ecosystem;
use std::time::Duration;

mod cache;
mod dist;
mod immutable;
mod swr;

/// `GET {base}/<name>@<version>`: the version's tarball, as the published
/// `.tgz` on a `.tgz` registry, as its tar on a tar registry, and as a
/// revision's tar when `<version>` carries `+r<revision>`.
pub(super) async fn serve_package_tarball(
    state: &AppState,
    identity: &Identity,
    headers: &HeaderMap,
    registry: Option<&str>,
    package: (&str, &str),
) -> Response {
    let (raw_name, version) = package;
    let Some(target) = addressed_registry(state, registry, Ecosystem::Npm) else {
        return not_found();
    };
    if let Some(parsed) = super::revision_tarballs::parse_revision_version(version) {
        let response = match parsed {
            Ok((base_version, revision)) => {
                serve_revision_tarball(
                    state,
                    identity,
                    headers,
                    &target,
                    (raw_name, base_version, revision),
                )
                .await
            }
            Err(()) => not_found(),
        };
        return caller_scoped(state, Ecosystem::Npm, registry, Some(raw_name), response);
    }
    let request = VersionRequest { state, identity, target: &target, raw_name, version };
    let response = request.serve(headers).await;
    caller_scoped(state, Ecosystem::Npm, registry, Some(raw_name), response)
}

/// What a version download answers with.
#[derive(Clone, Copy)]
enum ResponseFormat {
    /// The `.tgz` the dist names.
    Tgz,
    /// The tar it decodes to, on a tar registry.
    Tar,
}

struct VersionRequest<'a> {
    state: &'a AppState,
    identity: &'a Identity,
    target: &'a str,
    raw_name: &'a str,
    version: &'a str,
}

impl VersionRequest<'_> {
    async fn serve(&self, headers: &HeaderMap) -> Response {
        let name =
            match CanonicalPackageName::parse(self.raw_name, pnpr_package_name::Ecosystem::Npm) {
                Ok(name) => name,
                Err(err) => return err.into_response(),
            };
        // The version names cache files and upstream URLs.
        if !pnpr_package_name::is_safe_path_segment(self.version) {
            return not_found();
        }
        // Screen the requested version: a hosted manifest's tarball filename
        // may name another version.
        if let Err(err) = ensure_osv_allowed(self.state, &name, self.version) {
            return err.into_response();
        }
        let format = if is_tar_registry(self.state, self.target) {
            ResponseFormat::Tar
        } else {
            ResponseFormat::Tgz
        };
        let source = resolve_registry_source(self.state, self.target, name.as_str());
        if let RegistrySource::Hosted(hosted) = &source
            && is_tar_registry(self.state, hosted)
        {
            return self.serve_stored_tar(headers, hosted, &name).await;
        }
        if let Some(response) =
            Box::pin(self.serve_cached_upstream(headers, &source, &name, format)).await
        {
            return response;
        }
        let canonical = match format {
            ResponseFormat::Tgz => self.serve_canonical_tgz(&name, &source).await,
            ResponseFormat::Tar => None,
        };
        if let Some(response) = canonical {
            return response;
        }
        self.serve_from_dist(headers, name, &source, format).await
    }

    async fn serve_cached_upstream(
        &self,
        headers: &HeaderMap,
        source: &RegistrySource,
        name: &CanonicalPackageName,
        format: ResponseFormat,
    ) -> Option<Response> {
        if let Some(response) = self.serve_immutable(headers, source, name, format).await {
            return Some(response);
        }
        Box::pin(self.serve_swr(headers, source, name, format)).await
    }

    async fn serve_immutable(
        &self,
        headers: &HeaderMap,
        source: &RegistrySource,
        name: &CanonicalPackageName,
        format: ResponseFormat,
    ) -> Option<Response> {
        let RegistrySource::Upstream(upstream) = source else { return None };
        let cache = ImmutablePackage::for_upstream(self.state, upstream, name)?;
        match self.immutable_response(&cache, source, headers, format).await {
            Ok(response) => response,
            Err(err) => Some(err.into_response()),
        }
    }

    async fn serve_swr(
        &self,
        headers: &HeaderMap,
        source: &RegistrySource,
        name: &CanonicalPackageName,
        format: ResponseFormat,
    ) -> Option<Response> {
        match Box::pin(self.swr_response(headers, source, name, format)).await {
            Ok(Some(response)) => Some(response),
            Ok(None) => None,
            Err(err) => Some(err.into_response()),
        }
    }

    /// Serve the `.tgz` the version's dist names, and on a tar registry the
    /// tar it decodes to.
    async fn serve_from_dist(
        &self,
        headers: &HeaderMap,
        name: CanonicalPackageName,
        source: &RegistrySource,
        format: ResponseFormat,
    ) -> Response {
        let tgz = match self.version_tgz(source, &name).await {
            Ok(Some(tgz)) => tgz,
            Ok(None) => return not_found(),
            Err(err) => return err.into_response(),
        };
        let (response, trust) = match source {
            RegistrySource::Upstream(upstream) => self.serve_upstream(upstream, &name, &tgz).await,
            RegistrySource::Hosted(_) | RegistrySource::Unclaimed | RegistrySource::NotFound => {
                let response = serve_registry_tarball(
                    self.state,
                    self.identity,
                    self.target,
                    self.raw_name,
                    &tgz.filename,
                )
                .await;
                (response, TgzTrust::Verified)
            }
        };
        match format {
            ResponseFormat::Tgz => response,
            ResponseFormat::Tar if response.status() != StatusCode::OK => response,
            ResponseFormat::Tar => {
                let source = self.tar_source(name, &tgz, source, trust).await;
                tar_response(self.state, headers, response, source).await
            }
        }
    }

    /// Serve the version's stored tar from the hosted tar registry `hosted`
    /// (see [`CanonicalPackageName::tar_name_for_version`]).
    async fn serve_stored_tar(
        &self,
        headers: &HeaderMap,
        hosted: &str,
        name: &CanonicalPackageName,
    ) -> Response {
        let namespace =
            match hosted_read_namespace(self.state, self.identity, hosted, name.as_str()) {
                Ok(namespace) => namespace,
                Err(err) => return err.into_response(),
            };
        let blob = name.tar_name_for_version(self.version);
        let response =
            serve_hosted_version_blob(self.state, &namespace, name, self.version, &blob).await;
        if response.status() != StatusCode::OK {
            return response;
        }
        stored_tar_response(self.state, headers, response)
    }

    /// Whether a version served from `upstream` is screened against its
    /// packument before it is served: by OSV checks, or by the upstream's
    /// `minimumReleaseAge`.
    fn is_screened(&self, upstream: &str) -> bool {
        self.state.inner.osv_index.is_some() || upstream_policy(self.state, upstream).is_some()
    }

    /// Serve the version's `.tgz` without reading its packument: a hosted
    /// blob, which publish names canonically, or a cached upstream `.tgz`
    /// whose filename [`VersionTgzCache`] already bound to this version.
    /// `None` leaves the version to its packument, including a `dist.tarball`
    /// that names another file.
    async fn serve_canonical_tgz(
        &self,
        name: &CanonicalPackageName,
        source: &RegistrySource,
    ) -> Option<Response> {
        match source {
            RegistrySource::Hosted(_) => {
                let canonical = name.tarball_name_for_version(self.version);
                let response = serve_registry_tarball(
                    self.state,
                    self.identity,
                    self.target,
                    self.raw_name,
                    &canonical,
                )
                .await;
                (response.status() != StatusCode::NOT_FOUND).then_some(response)
            }
            RegistrySource::Upstream(upstream) if !self.is_screened(upstream) => {
                let cached = match self.cached_packument(source, name) {
                    Ok(cached) => cached?,
                    Err(err) => return Some(err.into_response()),
                };
                let stamp = match self.fresh_packument_stamp(&cached, name).await {
                    Ok(Some(stamp)) => stamp,
                    Ok(None) => return None,
                    Err(err) => return Some(err.into_response()),
                };
                let tgz = self.state.inner.proxy.dists.version_tgzs.get(
                    cached.namespace.clone(),
                    name,
                    self.version.to_owned(),
                    Some(stamp),
                    cached.ttl,
                )?;
                if !self.cached_tgz_is_current(&cached, name, &tgz) {
                    return None;
                }
                let (filename, _) = tarball_cache_name(name, &tgz.filename).ok()?;
                cached_upstream_tarball(self.state, &cached.namespace, name, &filename).await
            }
            _ => None,
        }
    }

    async fn tar_source(
        &self,
        name: CanonicalPackageName,
        tgz: &VersionTgz,
        source: &RegistrySource,
        trust: TgzTrust,
    ) -> TarSource {
        let (tar_integrity_known, derived_unpacked_size) = match &tgz.integrity_key {
            Some(key) => self.state.inner.storage
                .read_tar_integrities(&name)
                .await
                .ok()
                .and_then(|table| {
                    table
                        .get(key)
                        .map(|derived| (derived.is_fully_scanned(), derived.unpacked_size))
                })
                .unwrap_or((false, None)),
            None => (false, None),
        };
        let unpacked_size = derived_unpacked_size.or(tgz.dist.unpacked_size);
        TarSource {
            name: Some(name),
            tgz_integrity: tgz.integrity_key.clone(),
            keeps_content: keeps_content(self.state, source),
            trust,
            tar_integrity_known,
            decode_limit: tar_decode_limit(unpacked_size),
        }
    }

    /// Serve an upstream version from the dist already read, so the packument
    /// is not parsed a second time.
    async fn serve_upstream(
        &self,
        upstream_name: &str,
        name: &CanonicalPackageName,
        tgz: &VersionTgz,
    ) -> (Response, TgzTrust) {
        let upstream = match authorized_upstream(self.state, self.identity, upstream_name) {
            Ok(upstream) => upstream,
            Err(err) => return (err.into_response(), TgzTrust::Verified),
        };
        let namespace = upstream_cache_namespace(self.state, upstream_name);
        let bound = (&upstream, namespace.as_str(), name);
        if let Err(err) =
            ensure_upstream_version_allowed(self.state, bound, self.version, &tgz.published).await
        {
            return (err.into_response(), TgzTrust::Verified);
        }
        let filename = match tarball_cache_name(name, &tgz.filename) {
            Ok((filename, _)) => filename,
            Err(err) => return (err.into_response(), TgzTrust::Verified),
        };
        let integrity = match declared_tarball_integrity(&tgz.dist, name, &filename, self.version) {
            Ok(integrity) => integrity,
            Err(err) => return (err.into_response(), TgzTrust::Verified),
        };
        let tarball = UpstreamTarball {
            namespace: &namespace,
            name,
            filename: &filename,
            route: &tgz.route,
            integrity: &integrity,
            unpacked_size: tgz.dist.unpacked_size,
            manifest_generation: tgz.manifest_generation,
        };
        let (response, origin) =
            serve_bound_upstream_tarball(self.state, &upstream, tarball, self.version).await;
        let trust = match origin {
            TarballOrigin::Cache => TgzTrust::Cached(CachedTgz { namespace, filename }),
            TarballOrigin::Upstream => TgzTrust::Verified,
        };
        (response, trust)
    }
}

/// Whether the version's source may persist package content: every hosted
/// registry, and an upstream unless it is `cache: false`.
fn keeps_content(state: &AppState, source: &RegistrySource) -> bool {
    match source {
        RegistrySource::Upstream(upstream) => state
            .routing()
            .upstream_clients
            .get(upstream)
            .is_some_and(pnpr_upstream::Upstream::caches),
        RegistrySource::Hosted(_) => true,
        RegistrySource::Unclaimed | RegistrySource::NotFound => false,
    }
}

/// Where an upstream's cached packument lives, and how long it stays fresh.
struct CachedPackument {
    namespace: String,
    ttl: Duration,
}
