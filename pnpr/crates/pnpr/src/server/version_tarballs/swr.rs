use super::{
    super::{
        authentication::Action,
        package_reads::RegistrySource,
        package_responses::declared_tarball_integrity,
        request_access::{
            authorized_upstream,
            upstream_cache_namespace,
        },
        tar_responses::{
            CachedTgz,
            TgzTrust,
            tar_response,
        },
        upstream_packuments::{
            lock_upstream_package,
            schedule_packument_revalidation,
            upstream_package_generation,
        },
        upstream_tarballs::{
            UpstreamTarball,
            expired_document_stamp,
            open_recent_cached_upstream_tarball,
            schedule_cached_tarball_scan,
            tarball_cache_name,
        },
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
    authentication::authorize,
    package_responses::{
        processing::admission::DocumentSource,
        tarball_response,
    },
    release_age::{
        PublishTime,
        ensure_upstream_version_allowed,
        needs_publish_time,
    },
};
use axum::{
    http::HeaderMap,
    response::Response,
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::{
    DocumentStamp,
    streaming,
};
use pnpr_upstream::Upstream;
use ssri::Integrity;
use std::{
    sync::Arc,
    time::Duration,
};

struct SwrSource {
    upstream: Upstream,
    namespace: String,
    ttl: Duration,
    stamp: DocumentStamp,
    generation: u64,
}

/// How a stale version tarball was resolved: from the binding cache or by
/// parsing the stored packument.
enum StaleTgzSource {
    Cached,
    Parsed,
}

struct StaleVersionTgz {
    file: tokio::fs::File,
    len: u64,
    filename: String,
    integrity: Integrity,
    tgz: Arc<VersionTgz>,
}

impl VersionRequest<'_> {
    /// Serve a cached version tarball immediately using expired local metadata,
    /// then revalidate that metadata in the background. Fresh metadata and
    /// cache misses stay on the regular route.
    pub(super) async fn swr_response(
        &self,
        headers: &HeaderMap,
        source: &RegistrySource,
        name: &CanonicalPackageName,
        format: ResponseFormat,
    ) -> Result<Option<Response>, RegistryError> {
        let Some(swr) = self.prepare_swr(source, name).await? else {
            return Ok(None);
        };
        let Some(cached) = self.open_stale_version_tgz(&swr, name).await? else {
            return Ok(None);
        };
        self.schedule_swr(&swr, name, &cached);
        let response = tarball_response(streaming::stream_file(cached.file), Some(cached.len));
        match format {
            ResponseFormat::Tgz => Ok(Some(response)),
            ResponseFormat::Tar => {
                let blob = CachedTgz { namespace: swr.namespace, filename: cached.filename };
                let tar_source =
                    self.tar_source(name.clone(), &cached.tgz, source, TgzTrust::Cached(blob))
                        .await;
                Ok(Some(tar_response(self.state, headers, response, tar_source).await))
            }
        }
    }

    async fn prepare_swr(
        &self,
        source: &RegistrySource,
        name: &CanonicalPackageName,
    ) -> Result<Option<SwrSource>, RegistryError> {
        let RegistrySource::Upstream(id) = source else {
            return Ok(None);
        };
        authorize(self.state, self.identity, source, name.as_str(), Action::Read)?;
        let upstream = authorized_upstream(self.state, self.identity, id)?;
        if !upstream.caches() {
            return Ok(None);
        }
        let namespace = upstream_cache_namespace(self.state, id);
        let ttl = upstream.packument_ttl().unwrap_or(self.state.inner.config.http.packument_ttl);
        let Some(stamp) = expired_document_stamp(self.state, &namespace, name, ttl).await? else {
            return Ok(None);
        };
        Ok(Some(SwrSource {
            generation: upstream_package_generation(self.state, &namespace, name),
            upstream,
            namespace,
            ttl,
            stamp,
        }))
    }

    async fn resolve_stale_version_tgz(
        &self,
        swr: &SwrSource,
        name: &CanonicalPackageName,
    ) -> Result<Option<(Arc<VersionTgz>, StaleTgzSource)>, RegistryError> {
        let needs_time = needs_publish_time(self.state, (swr.upstream.name(), name), self.version);
        let cache = &self.state.inner.proxy.dists.version_tgzs;
        let cached = cache
            .get(
                swr.namespace.clone(),
                name,
                self.version.to_owned(),
                Some(swr.stamp),
                Duration::MAX,
            )
            .filter(|tgz| tgz.is_current(swr.generation))
            .filter(|tgz| tgz.integrity_key.is_some())
            .filter(|tgz| !needs_time || matches!(tgz.published, PublishTime::Read(Some(_))));
        if let Some(tgz) = cached {
            return Ok(Some((tgz, StaleTgzSource::Cached)));
        }
        Ok(self
            .parse_stale_version_tgz(swr, name, needs_time)
            .await?
            .map(|tgz| (Arc::new(tgz), StaleTgzSource::Parsed)))
    }

    async fn parse_stale_version_tgz(
        &self,
        swr: &SwrSource,
        name: &CanonicalPackageName,
        needs_time: bool,
    ) -> Result<Option<VersionTgz>, RegistryError> {
        let _admission =
            self.state.inner.packuments.admissions.acquire(DocumentSource::Stored).await;
        let Some(bytes) =
            self.state.inner.storage.read_upstream_document_any(&swr.namespace, name).await?
        else {
            return Ok(None);
        };
        let bind = if needs_time { timed_version_tgz } else { version_tgz };
        let key = (name.clone(), self.version.to_owned());
        let read =
            self.state.inner.packuments.workers.run(move || bind(&bytes, &key.0, &key.1)).await?;
        let Some(mut tgz) = read else {
            return Ok(None);
        };
        if tgz.integrity_key.is_none()
            || (needs_time && !matches!(tgz.published, PublishTime::Read(Some(_))))
        {
            return Ok(None);
        }
        tgz.packument_generation = Some(swr.generation);
        Ok(Some(tgz))
    }

    async fn commit_stale_version_tgz(
        &self,
        swr: &SwrSource,
        name: &CanonicalPackageName,
        tgz: &Arc<VersionTgz>,
        source: &StaleTgzSource,
    ) -> Result<bool, RegistryError> {
        let lock = lock_upstream_package(self.state, &swr.namespace, name).await;
        let current = upstream_package_generation(self.state, &swr.namespace, name)
            == swr.generation
            && self.state.inner.storage.upstream_document_stamp(&swr.namespace, name).await?
                == Some(swr.stamp)
            && !self.state.inner.proxy.packument_writes.is_purged(swr.namespace.clone(), name)
            && !self.state.inner.storage.is_upstream_package_purged(&swr.namespace, name).await?;
        let should_commit = match source {
            StaleTgzSource::Cached => false,
            StaleTgzSource::Parsed => true,
        };
        if current && should_commit {
            self.state.inner.proxy.dists.version_tgzs.put(
                swr.namespace.clone(),
                name,
                self.version.to_owned(),
                DistOrigin::Packument(swr.stamp),
                Arc::clone(tgz),
            );
        }
        drop(lock);
        Ok(current)
    }

    async fn open_stale_version_tgz(
        &self,
        swr: &SwrSource,
        name: &CanonicalPackageName,
    ) -> Result<Option<StaleVersionTgz>, RegistryError> {
        let Some((tgz, source)) = self.resolve_stale_version_tgz(swr, name).await? else {
            return Ok(None);
        };
        let (filename, _) = tarball_cache_name(name, &tgz.filename)?;
        let integrity = declared_tarball_integrity(&tgz.dist, name, &filename, self.version)?;
        match ensure_upstream_version_allowed(
            self.state,
            (&swr.upstream, &swr.namespace, name),
            self.version,
            &tgz.published,
        )
        .await
        {
            Ok(()) => {}
            Err(RegistryError::ImmatureVersion { .. }) => return Ok(None),
            Err(err) => return Err(err),
        }
        let Some((file, len)) =
            open_recent_cached_upstream_tarball(self.state, &swr.namespace, name, &filename).await?
        else {
            return Ok(None);
        };
        if !self.commit_stale_version_tgz(swr, name, &tgz, &source).await? {
            return Ok(None);
        }
        Ok(Some(StaleVersionTgz { file, len, filename, integrity, tgz }))
    }

    fn schedule_swr(&self, swr: &SwrSource, name: &CanonicalPackageName, cached: &StaleVersionTgz) {
        schedule_cached_tarball_scan(
            self.state,
            UpstreamTarball {
                namespace: &swr.namespace,
                name,
                filename: &cached.filename,
                route: &cached.tgz.route,
                integrity: &cached.integrity,
                unpacked_size: cached.tgz.dist.unpacked_size,
                manifest_generation: cached.tgz.manifest_generation,
            },
        );
        schedule_packument_revalidation(
            self.state,
            swr.namespace.clone(),
            swr.upstream.clone(),
            name.clone(),
            swr.ttl,
        );
    }
}
