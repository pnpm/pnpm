use super::{
    Action,
    CachedTgz,
    CanonicalPackageName,
    HeaderMap,
    PublishTime,
    RegistryError,
    RegistrySource,
    Response,
    TgzTrust,
    Upstream,
    VersionRequest,
    VersionTgz,
    authorized_upstream,
    cache::{
        DistOrigin,
        timed_version_tgz,
        version_tgz,
    },
    tar_response,
    tarball_cache_name,
};
use crate::server::{
    AppState,
    Integrity,
    TarballDist,
    UpstreamTarball,
    authorize,
    cached_upstream_tarball,
    declared_tarball_integrity,
    ensure_upstream_version_allowed,
    expected_tarball_dist,
    expected_timed_tarball_dist,
    may_hold_back,
    needs_publish_time,
    package_responses::processing::admission::{
        DocumentSource,
        SourceAdmission,
    },
    upstream_cache_namespace,
    upstream_packuments::{
        lock_upstream_package,
        upstream_package_generation,
    },
    upstream_tarballs::{
        schedule_cached_tarball_scan,
        screen_bound_version,
        verified_cached_tarball,
    },
};
use pnpr_storage::DocumentStamp;
use std::{
    future::Future,
    sync::{
        Arc,
        Mutex,
        MutexGuard,
    },
    time::Duration,
};

#[cfg(test)]
mod tests;

pub(super) struct ImmutableHit {
    tgz: Arc<VersionTgz>,
    blob: CachedTgz,
    integrity: Integrity,
    response: Response,
}

/// A stored-document admission for the next packument parse.
enum Admission {
    Unclaimed,
    /// The pool was full under the package lock.
    Busy,
    Reserved(SourceAdmission),
}

pub(in crate::server) struct ImmutablePackage<'a> {
    state: &'a AppState,
    name: &'a CanonicalPackageName,
    upstream: &'a str,
    namespace: String,
    admission: Mutex<Admission>,
}

impl<'a> ImmutablePackage<'a> {
    pub(in crate::server) fn for_upstream(
        state: &'a AppState,
        upstream: &'a str,
        name: &'a CanonicalPackageName,
    ) -> Option<Self> {
        let routing = state.routing();
        let config = routing.upstreams.get(upstream)?;
        (config.caching.tarballs && config.caching.immutable_tarballs).then(|| Self {
            state,
            name,
            upstream,
            namespace: upstream_cache_namespace(state, upstream),
            admission: Mutex::new(Admission::Unclaimed),
        })
    }

    /// Run `lookup`, and again with an admission reserved when it found the
    /// pool full. Waiting happens outside the package lock, the order cached
    /// packument reads take.
    async fn admitted<Found, Lookup>(
        &self,
        lookup: impl Fn() -> Lookup,
    ) -> Result<Option<Found>, RegistryError>
    where
        Lookup: Future<Output = Result<Option<Found>, RegistryError>>,
    {
        let found = lookup().await?;
        if found.is_some() || !matches!(*self.admission(), Admission::Busy) {
            return Ok(found);
        }
        let reserved = self.state.inner.packuments.admissions.acquire(DocumentSource::Stored).await;
        *self.admission() = Admission::Reserved(reserved);
        lookup().await
    }

    fn admission(&self) -> MutexGuard<'_, Admission> {
        self.admission.lock().expect("immutable admission poisoned")
    }

    /// The reserved admission, or one free now. Under the package lock,
    /// waiting for one could deadlock against cached reads that hold an
    /// admission and take the lock.
    fn claim_admission(&self) -> Option<SourceAdmission> {
        let mut admission = self.admission();
        if let Admission::Reserved(reserved) =
            std::mem::replace(&mut *admission, Admission::Unclaimed)
        {
            return Some(reserved);
        }
        let claimed = self.state.inner.packuments.admissions.try_acquire_stored();
        if claimed.is_none() {
            *admission = Admission::Busy;
        }
        claimed
    }

    fn is_purged(&self) -> bool {
        self.state.inner.proxy.packument_writes.is_purged(self.namespace.clone(), self.name)
    }

    pub(in crate::server) async fn by_filename(
        &self,
        upstream: &Upstream,
        filename: &str,
        parsed_version: Option<&str>,
    ) -> Result<Option<Response>, RegistryError> {
        let Some((response, dist)) = self.admitted(|| self.cached_filename(filename)).await? else {
            return Ok(None);
        };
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
        let state = self.state;
        // A refresh evicts blobs and replaces their bindings under the same lock.
        let _lock = lock_upstream_package(state, &self.namespace, self.name).await;
        if self.is_purged() {
            return Ok(None);
        }
        let Some(stamp) =
            state.inner.storage.upstream_document_stamp(&self.namespace, self.name).await?
        else {
            return Ok(None);
        };
        let Some(response) =
            cached_upstream_tarball(state, &self.namespace, self.name, filename).await
        else {
            return Ok(None);
        };
        let Some(dist) = self.filename_binding(filename, stamp).await? else { return Ok(None) };
        Ok(Some((response, dist)))
    }

    fn has_publish_time(&self, version: &str, published: &PublishTime) -> bool {
        matches!(published, PublishTime::Read(Some(_)))
            || !needs_publish_time(self.state, (self.upstream, self.name), version)
    }

    async fn filename_binding(
        &self,
        filename: &str,
        stamp: DocumentStamp,
    ) -> Result<Option<TarballDist>, RegistryError> {
        let cache = &self.state.inner.proxy.dists.tarball_dists;
        if let Some(dist) = cache.get(&self.namespace, self.name, filename, stamp)
            && self.has_publish_time(&dist.version, &dist.published)
        {
            return Ok(Some(dist));
        }
        let epoch = cache.epoch(&self.namespace, self.name);
        let bind = if may_hold_back(self.state, (self.upstream, self.name)) {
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
    ) -> Result<Option<ImmutableHit>, RegistryError> {
        self.admitted(|| self.version_hit(version)).await
    }

    async fn version_hit(&self, version: &str) -> Result<Option<ImmutableHit>, RegistryError> {
        let state = self.state;
        let _lock = lock_upstream_package(state, &self.namespace, self.name).await;
        if self.is_purged() {
            return Ok(None);
        }
        let stamp = state.inner.storage.upstream_document_stamp(&self.namespace, self.name).await?;
        let Some(tgz) = self.version_binding(version, stamp).await? else { return Ok(None) };
        let (filename, _) = tarball_cache_name(self.name, &tgz.filename)?;
        let integrity = declared_tarball_integrity(&tgz.dist, self.name, &filename, version)?;
        let response = if tgz.manifest_generation.is_some() {
            verified_cached_tarball(state, &self.namespace, self.name, &filename, &integrity).await?
        } else {
            cached_upstream_tarball(state, &self.namespace, self.name, &filename).await
        };
        Ok(response.map(|response| ImmutableHit {
            tgz,
            blob: CachedTgz { namespace: self.namespace.clone(), filename },
            integrity,
            response,
        }))
    }

    async fn version_binding(
        &self,
        version: &str,
        stamp: Option<DocumentStamp>,
    ) -> Result<Option<Arc<VersionTgz>>, RegistryError> {
        let cache = &self.state.inner.proxy.dists.version_tgzs;
        let generation = upstream_package_generation(self.state, &self.namespace, self.name);
        if let Some(tgz) =
            cache.get(self.namespace.clone(), self.name, version.to_owned(), stamp, Duration::MAX)
            && tgz.is_current(generation)
            && self.has_publish_time(version, &tgz.published)
        {
            return Ok(tgz.integrity_key.is_some().then_some(tgz));
        }
        let Some(stamp) = stamp else { return Ok(None) };
        let bind = if needs_publish_time(self.state, (self.upstream, self.name), version) {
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
        let tgz = Arc::new(tgz);
        cache.put(
            self.namespace.clone(),
            self.name,
            version.to_owned(),
            DistOrigin::Packument(stamp),
            Arc::clone(&tgz),
        );
        Ok(Some(tgz))
    }

    async fn select<Found: Send + 'static>(
        &self,
        select: impl FnOnce(&[u8], &CanonicalPackageName) -> Found + Send + 'static,
    ) -> Result<Option<Found>, RegistryError> {
        let Some(_admission) = self.claim_admission() else { return Ok(None) };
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
    pub(super) async fn immutable_response(
        &self,
        cache: &ImmutablePackage<'_>,
        source: &RegistrySource,
        headers: &HeaderMap,
        tar_registry: bool,
    ) -> Result<Option<Response>, RegistryError> {
        authorize(self.state, self.identity, source, cache.name.as_str(), Action::Read)?;
        let upstream = authorized_upstream(self.state, self.identity, cache.upstream)?;
        let Some(ImmutableHit { tgz, blob, integrity, response }) =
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
        if !tar_registry {
            return Ok(Some(response));
        }
        let source =
            self.tar_source(cache.name.clone(), &tgz, source, TgzTrust::Cached(blob)).await;
        Ok(Some(tar_response(self.state, headers, response, source).await))
    }
}
