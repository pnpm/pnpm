use super::{
    super::{
        authentication::Action,
        package_reads::RegistrySource,
        release_age::PublishTime,
        request_access::authorized_upstream,
        tar_responses::{
            CachedTgz,
            TgzTrust,
            tar_response,
        },
        upstream_tarballs::tarball_cache_name,
    },
    ResponseFormat,
    VersionRequest,
    cache::{
        DistOrigin,
        VersionTgz,
        timed_version_tgz,
        version_tgz,
    },
};
use crate::server::{
    AppState,
    authentication::authorize,
    package_responses::{
        TarballDist,
        declared_tarball_integrity,
        expected_tarball_dist,
        expected_timed_tarball_dist,
        processing::admission::DocumentSource,
    },
    release_age::{
        ensure_upstream_version_allowed,
        needs_publish_time,
        reads_publish_time,
    },
    request_access::upstream_cache_namespace,
    upstream_packuments::{
        lock_upstream_package,
        upstream_package_generation,
    },
    upstream_tarballs::{
        UpstreamTarball,
        cached_upstream_tarball,
        schedule_cached_tarball_scan,
        screen_bound_version,
        verified_cached_tarball,
    },
};
use axum::{
    http::HeaderMap,
    response::Response,
};
use jiff::Timestamp;
use pnpr_config::TarballTrust;
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::DocumentStamp;
use pnpr_upstream::Upstream;
use ssri::Integrity;
use std::{
    sync::Arc,
    time::Duration,
};

#[cfg(test)]
mod tests;

pub(super) struct SettledHit {
    tgz: Arc<VersionTgz>,
    blob: CachedTgz,
    integrity: Integrity,
    response: Response,
}

struct Snapshot {
    epoch: u64,
    stamp: Option<DocumentStamp>,
}

struct VersionBinding {
    tgz: Arc<VersionTgz>,
    /// The stamp of the packument this was parsed from, to cache it under
    /// once the package lock confirms that packument is still current.
    parsed_under: Option<DocumentStamp>,
}

/// A package whose settled versions are served from the cache whatever the age
/// of its metadata. A version is settled once the upstream still listed it
/// `trust_age` after it was published. See [`TarballTrust`].
pub(in crate::server) struct SettledPackage<'a> {
    state: &'a AppState,
    name: &'a CanonicalPackageName,
    upstream: &'a str,
    namespace: String,
    trust_age: Duration,
}

impl<'a> SettledPackage<'a> {
    pub(in crate::server) fn for_upstream(
        state: &'a AppState,
        upstream: &'a str,
        name: &'a CanonicalPackageName,
    ) -> Option<Self> {
        let routing = state.routing();
        let config = routing.upstreams.get(upstream)?;
        let TarballTrust::After(trust_age) = config.caching.tarball_trust else { return None };
        config.caching.tarballs.then(|| Self {
            state,
            name,
            upstream,
            namespace: upstream_cache_namespace(state, upstream),
            trust_age,
        })
    }

    fn is_purged(&self) -> bool {
        self.state.inner.proxy.packument_writes.is_purged(self.namespace.clone(), self.name)
    }

    async fn document_stamp(&self) -> Result<Option<DocumentStamp>, RegistryError> {
        self.state.inner.storage.upstream_document_stamp(&self.namespace, self.name).await
    }

    fn invalidation_epoch(&self) -> u64 {
        self.state.inner.proxy.dists.tarball_dists.epoch(&self.namespace, self.name)
    }

    /// Taken before reading a binding, which is parsed without the package
    /// lock.
    async fn snapshot(&self) -> Result<Snapshot, RegistryError> {
        let epoch = self.invalidation_epoch();
        Ok(Snapshot { epoch, stamp: self.document_stamp().await? })
    }

    /// Call under the package lock: whether the packument is the one
    /// `snapshot` saw. A refresh or purge advances the epoch when it starts
    /// and again when it ends, so this also catches a rewrite that keeps the
    /// stamp.
    async fn is_unchanged(&self, snapshot: &Snapshot) -> Result<bool, RegistryError> {
        Ok(!self.is_purged()
            && self.invalidation_epoch() == snapshot.epoch
            && self.document_stamp().await? == snapshot.stamp)
    }

    pub(in crate::server) async fn by_filename(
        &self,
        upstream: &Upstream,
        filename: &str,
        parsed_version: Option<&str>,
    ) -> Result<Option<Response>, RegistryError> {
        let Some((response, dist)) = self.cached_filename(filename).await? else { return Ok(None) };
        screen_bound_version(
            self.state,
            (upstream, &self.namespace, self.name),
            &dist,
            parsed_version,
        )
        .await?;
        schedule_cached_tarball_scan(
            self.state,
            UpstreamTarball {
                namespace: &self.namespace,
                name: self.name,
                filename,
                route: &dist.route,
                integrity: &dist.integrity,
                unpacked_size: dist.unpacked_size,
                manifest_generation: None,
            },
        );
        Ok(Some(response))
    }

    async fn cached_filename(
        &self,
        filename: &str,
    ) -> Result<Option<(Response, TarballDist)>, RegistryError> {
        let snapshot = self.snapshot().await?;
        let Some(stamp) = snapshot.stamp else { return Ok(None) };
        let Some(dist) = self.filename_binding(filename, stamp, snapshot.epoch).await? else {
            return Ok(None);
        };
        if !self.is_settled(&dist.published, Some(stamp)).await? {
            return Ok(None);
        }
        // A refresh evicts blobs under the same lock.
        let _lock = lock_upstream_package(self.state, &self.namespace, self.name).await;
        if !self.is_unchanged(&snapshot).await? {
            return Ok(None);
        }
        let response =
            cached_upstream_tarball(self.state, &self.namespace, self.name, filename).await;
        Ok(response.map(|response| (response, dist)))
    }

    /// Whether the packument with `stamp` was fetched at least the trust age
    /// after `published`. The age now is no evidence: the version may have
    /// been removed since the fetch.
    async fn is_settled(
        &self,
        published: &PublishTime,
        stamp: Option<DocumentStamp>,
    ) -> Result<bool, RegistryError> {
        if self.trust_age.is_zero() {
            return Ok(true);
        }
        let (PublishTime::Read(Some(published)), Some(stamp)) = (published, stamp) else {
            return Ok(false);
        };
        let fetched = self.state.inner.storage.upstream_document_fetched_at(
            &self.namespace,
            self.name,
            stamp,
        )
        .await?;
        Ok(published
            .checked_add(self.trust_age)
            .ok()
            .zip(Timestamp::try_from(fetched).ok())
            .is_some_and(|(settles, fetched)| settles <= fetched))
    }

    /// Whether a binding with `published` answers for `version`, or has to be
    /// read again with its publish time.
    fn has_publish_time(&self, version: &str, published: &PublishTime) -> bool {
        let bound = (self.upstream, self.name);
        match published {
            PublishTime::Read(Some(_)) => true,
            PublishTime::Read(None) => !needs_publish_time(self.state, bound, version),
            PublishTime::Unread => !reads_publish_time(self.state, bound),
        }
    }

    async fn filename_binding(
        &self,
        filename: &str,
        stamp: DocumentStamp,
        epoch: u64,
    ) -> Result<Option<TarballDist>, RegistryError> {
        let cache = &self.state.inner.proxy.dists.tarball_dists;
        if let Some(dist) = cache.get(&self.namespace, self.name, filename, stamp)
            && self.has_publish_time(&dist.version, &dist.published)
        {
            return Ok(Some(dist));
        }
        let bind = if reads_publish_time(self.state, (self.upstream, self.name)) {
            expected_timed_tarball_dist
        } else {
            expected_tarball_dist
        };
        let file = filename.to_owned();
        let parsed = self.select(move |bytes, name| bind(bytes, name, &file)).await?;
        // Incomplete bindings follow the regular refresh and integrity-backfill path.
        let Some(Ok(Some(dist))) = parsed else { return Ok(None) };
        cache.put(self.namespace.clone(), self.name, filename.to_owned(), stamp, &dist, epoch);
        Ok(self.has_publish_time(&dist.version, &dist.published).then_some(dist))
    }

    pub(super) async fn by_version(
        &self,
        version: &str,
    ) -> Result<Option<SettledHit>, RegistryError> {
        let state = self.state;
        let snapshot = self.snapshot().await?;
        let Some(VersionBinding { tgz, parsed_under }) =
            self.version_binding(version, snapshot.stamp).await?
        else {
            return Ok(None);
        };
        let (filename, _) = tarball_cache_name(self.name, &tgz.filename)?;
        let integrity = declared_tarball_integrity(&tgz.dist, self.name, &filename, version)?;
        let settled = self.is_settled(&tgz.published, snapshot.stamp).await?;
        if !settled && parsed_under.is_none() {
            return Ok(None);
        }
        // A refresh evicts blobs under the same lock.
        let _lock = lock_upstream_package(state, &self.namespace, self.name).await;
        let generation = upstream_package_generation(state, &self.namespace, self.name);
        if !self.is_unchanged(&snapshot).await? || !tgz.is_current(generation) {
            return Ok(None);
        }
        if let Some(stamp) = parsed_under {
            self.cache_version_binding(version.to_owned(), stamp, &tgz);
        }
        if !settled {
            return Ok(None);
        }
        let response = if tgz.manifest_generation.is_some() {
            verified_cached_tarball(state, &self.namespace, self.name, &filename, &integrity).await?
        } else {
            cached_upstream_tarball(state, &self.namespace, self.name, &filename).await
        };
        Ok(response.map(|response| SettledHit {
            tgz,
            blob: CachedTgz { namespace: self.namespace.clone(), filename },
            integrity,
            response,
        }))
    }

    fn cache_version_binding(&self, version: String, stamp: DocumentStamp, tgz: &Arc<VersionTgz>) {
        self.state.inner.proxy.dists.version_tgzs.put(
            self.namespace.clone(),
            self.name,
            version,
            DistOrigin::Packument(stamp),
            Arc::clone(tgz),
        );
    }

    async fn version_binding(
        &self,
        version: &str,
        stamp: Option<DocumentStamp>,
    ) -> Result<Option<VersionBinding>, RegistryError> {
        let cache = &self.state.inner.proxy.dists.version_tgzs;
        let generation = upstream_package_generation(self.state, &self.namespace, self.name);
        if let Some(tgz) =
            cache.get(self.namespace.clone(), self.name, version.to_owned(), stamp, Duration::MAX)
            && tgz.is_current(generation)
            && self.has_publish_time(version, &tgz.published)
        {
            let found = VersionBinding { tgz, parsed_under: None };
            return Ok(found.tgz.integrity_key.is_some().then_some(found));
        }
        let Some(stamp) = stamp else { return Ok(None) };
        let bind = if reads_publish_time(self.state, (self.upstream, self.name)) {
            timed_version_tgz
        } else {
            version_tgz
        };
        let requested = version.to_owned();
        let Some(mut tgz) =
            self.select(move |bytes, name| bind(bytes, name, &requested)).await?.flatten()
        else {
            return Ok(None);
        };
        if tgz.integrity_key.is_none() || !self.has_publish_time(version, &tgz.published) {
            return Ok(None);
        }
        tgz.packument_generation = Some(generation);
        Ok(Some(VersionBinding { tgz: Arc::new(tgz), parsed_under: Some(stamp) }))
    }

    async fn select<Found: Send + 'static>(
        &self,
        select: impl FnOnce(&[u8], &CanonicalPackageName) -> Found + Send + 'static,
    ) -> Result<Option<Found>, RegistryError> {
        let _admission =
            self.state.inner.packuments.admissions.acquire(DocumentSource::Stored).await;
        let Some(bytes) =
            self.state.inner.storage.read_upstream_document_any(&self.namespace, self.name).await?
        else {
            return Ok(None);
        };
        let name = self.name.clone();
        self.state.inner.packuments.workers.run(move || select(&bytes, &name)).await.map(Some)
    }
}

impl VersionRequest<'_> {
    pub(super) async fn settled_response(
        &self,
        cache: &SettledPackage<'_>,
        source: &RegistrySource,
        headers: &HeaderMap,
        format: ResponseFormat,
    ) -> Result<Option<Response>, RegistryError> {
        authorize(self.state, self.identity, source, cache.name.as_str(), Action::Read)?;
        let upstream =
            authorized_upstream(self.state, self.identity, cache.upstream, &[cache.name.as_str()])?;
        let Some(SettledHit { tgz, blob, integrity, response }) =
            cache.by_version(self.version).await?
        else {
            return Ok(None);
        };
        ensure_upstream_version_allowed(
            self.state,
            (&upstream, &cache.namespace, cache.name),
            self.version,
            &tgz.published,
        )
        .await?;
        schedule_cached_tarball_scan(
            self.state,
            UpstreamTarball {
                namespace: &blob.namespace,
                name: cache.name,
                filename: &blob.filename,
                route: &tgz.route,
                integrity: &integrity,
                unpacked_size: tgz.dist.unpacked_size,
                manifest_generation: tgz.manifest_generation,
            },
        );
        match format {
            ResponseFormat::Tgz => Ok(Some(response)),
            ResponseFormat::Tar => {
                let source =
                    self.tar_source(cache.name.clone(), &tgz, source, TgzTrust::Cached(blob)).await;
                Ok(Some(tar_response(self.state, headers, response, source).await))
            }
        }
    }
}
