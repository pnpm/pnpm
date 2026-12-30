use crate::{
    ArchiveIntegrity,
    ArchiveStoreProjection,
    CachedCasPaths,
    FetchedLocalTarball,
    FetchedTarball,
    IgnoreEntryFilter,
    SharedReportedProgressKeys,
    TarballError,
    apply_append_manifest,
    apply_placeholder_manifest,
    archive_integrity::{
        ArchiveVerification,
        IntegrityKind,
    },
    download::{
        ExtractedFiles,
        download_priority,
        emit_progress_fetched,
        fetch_and_extract_archive_with_retry,
        fetch_local_tarball_with_sha1,
        store_index_cache_key,
    },
    emit_progress_found_in_store,
    load_cached_cas_paths,
    load_legacy_synthesized_cas_paths,
    local_file_tarball_path,
    zip_archive::{
        BufferedLayout,
        fetch_and_extract_zip_with_retry,
    },
};
use pnpm_checkable_integrity::CheckableIntegrity;
use pnpm_package_manifest::PackageBin;
use pnpm_reporter::Reporter;
use pnpm_store_dir::PackageFilesIndex;
use ssri::Integrity;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::Arc,
};

#[derive(Clone, Copy)]
pub(crate) enum ArchiveFormat<'a> {
    TarGz { unpacked_size: Option<usize>, file_count: Option<usize>, revision_addressed: bool },
    Zip { integrity: CheckableIntegrity<'a>, layout: BufferedLayout<'a>, max_bytes: Option<usize> },
}

impl ArchiveFormat<'_> {
    fn is_local(self, url: &str) -> bool {
        matches!(self, Self::TarGz { .. }) && local_file_tarball_path(url).is_some()
    }
}

/// Cache reuse and publication are independent of the archive container.
/// A store row is published only after extraction and projection both succeed.
pub(crate) struct ArchiveIngestion<'a> {
    pub(crate) store: &'a crate::ArchiveStoreContext<'a>,
    pub(crate) fetching: crate::ArchiveFetchOptions<'a>,
    pub(crate) package: crate::TarballPackage<'a>,
    pub(crate) requester: &'a str,
    pub(crate) ignore_file_pattern: &'a Option<Arc<IgnoreEntryFilter>>,
    pub(crate) progress_reported: &'a Option<SharedReportedProgressKeys>,
    pub(crate) store_projection: ArchiveStoreProjection<'a>,
    pub(crate) format: ArchiveFormat<'a>,
}

impl ArchiveIngestion<'_> {
    pub(crate) async fn run<Reporter: self::Reporter>(
        &self,
    ) -> Result<pnpm_fs::CasPaths, TarballError> {
        self.load_or_fetch::<Reporter>().await.map(|cached| Arc::unwrap_or_clone(cached.files))
    }

    pub(crate) async fn load_or_fetch<Reporter: self::Reporter>(
        &self,
    ) -> Result<CachedCasPaths, TarballError> {
        if let Some(cached) = self.load_cache::<Reporter>().await? {
            return Ok(cached);
        }
        self.fetch::<Reporter>().await
            .map(|result| CachedCasPaths {
                files: Arc::new(result.files_map),
                manifest: result.manifest,
                requires_build: Some(result.requires_build),
                bins: result.bins,
            })
    }

    pub(crate) async fn load_cache<Reporter: self::Reporter>(
        &self,
    ) -> Result<Option<CachedCasPaths>, TarballError> {
        let Some(cache_key) = self.cache_key() else {
            return Ok(None);
        };
        let progress_key = self.progress_reported
            .as_ref()
            .map(|reported| (reported, cache_key.as_str()));
        if let Some(prefetched) = self.store.prefetched_cas_paths
            && let Some(cas_paths) = prefetched.get(cache_key.as_str())
        {
            tracing::info!(
                target: "pnpm::download",
                package_url = ?self.package.url,
                package_id = ?self.package.id,
                "Reusing prefetched CAFS entry, skipping download",
            );
            emit_progress_found_in_store::<Reporter>(self.package.id, self.requester, progress_key);
            return Ok(Some(CachedCasPaths::files_only(Arc::clone(cas_paths))));
        }
        if let Some(cached) = load_cached_cas_paths::<Reporter>(
            self.store.index.clone(),
            &self.store.dir,
            cache_key.clone(),
            self.store.verify_integrity,
            self.store_projection.package_content_check(self.store.strict_pkg_content_check),
            Arc::clone(&self.store.verified_files_cache),
        )
        .await?
        {
            tracing::info!(target: "pnpm::download", package_url = ?self.package.url, package_id = ?self.package.id, "Reusing cached CAFS entry, skipping download");
            emit_progress_found_in_store::<Reporter>(self.package.id, self.requester, progress_key);
            return Ok(Some(cached));
        }
        Ok(self
            .load_legacy_cache::<Reporter>(progress_key)
            .await?
            .map(Arc::new)
            .map(CachedCasPaths::files_only))
    }

    pub(crate) async fn ingest_tarball_buffer(
        &self,
        buffer: Vec<u8>,
    ) -> Result<pnpm_fs::CasPaths, TarballError> {
        let ArchiveFormat::TarGz { unpacked_size, .. } = self.format else {
            unreachable!("tarball buffers require tarball ingestion")
        };
        let extracted = crate::download::extract_tarball_buffer(
            crate::download::BufferedArchive {
                buffer: buffer.into(),
                content_coding: crate::content_coding::ContentCoding::Identity,
                verification: ArchiveVerification::new(
                    self.package.integrity,
                    self.package.integrity_kind,
                ),
                unpacked_size,
                tar_limits: self.extraction_limits(),
            },
            self.package.url,
            &self.store.dir,
            self.ignore_file_pattern.clone(),
        )
        .await?;
        let (tarball, computed, pkg_files_idx) = self.finalize_fetched(extracted)?;
        if self.cache_key().is_some() {
            self.queue_computed_rows(&computed, pkg_files_idx).await;
        }
        Ok(tarball.files_map)
    }

    pub(crate) async fn ingest_zip_buffer(
        &self,
        buffer: Vec<u8>,
    ) -> Result<pnpm_fs::CasPaths, TarballError> {
        let ArchiveFormat::Zip { integrity, layout, max_bytes } = self.format else {
            unreachable!("ZIP buffers require ZIP ingestion")
        };
        crate::zip_archive::check_zip_size(buffer.len() as u64, max_bytes, self.package.url)?;
        let (mut paths, mut index) = crate::zip_archive::ZipExtraction {
            buffer,
            package_integrity: integrity.into_owned(),
            package_url: self.package.url.to_string(),
            layout: layout.into(),
            ignore_file_pattern: self.ignore_file_pattern.clone(),
            limits: self.extraction_limits(),
        }
        .run(&self.store.dir)
        .await?;
        self.project_files(&mut paths, &mut index)?;
        if let Some(index_key) = self.cache_key() {
            self.queue_index_row(index_key, index, None).await;
        }
        Ok(paths)
    }

    async fn load_legacy_cache<Reporter: self::Reporter>(
        &self,
        progress_key: Option<(&SharedReportedProgressKeys, &str)>,
    ) -> Result<Option<pnpm_fs::CasPaths>, TarballError> {
        if let (
            Some(package_integrity),
            ArchiveStoreProjection::Package { append_manifest: Some(_) },
        ) = (self.package.integrity, self.store_projection)
        {
            let cached = load_legacy_synthesized_cas_paths::<Reporter>(
                self.store.index.clone(),
                &self.store.dir,
                package_integrity,
                self.package.id,
                self.store.verify_integrity,
                Arc::clone(&self.store.verified_files_cache),
                self.store_projection,
            )
            .await?;
            if let Some(cas_paths) = cached {
                tracing::info!(target: "pnpm::download", package_url = ?self.package.url, package_id = ?self.package.id, "Reusing compatible legacy CAFS entry, skipping download");
                emit_progress_found_in_store::<Reporter>(
                    self.package.id,
                    self.requester,
                    progress_key,
                );
                return Ok(Some(cas_paths));
            }
        }
        Ok(None)
    }

    fn extraction_limits(&self) -> crate::TarLimits {
        self.store_projection.extraction_limits(self.fetching.tar_limits)
    }

    fn cache_key(&self) -> Option<String> {
        let integrity = self.package.integrity.map(CheckableIntegrity::integrity)?;
        Some(store_index_cache_key(integrity, self.package.id, self.store_projection))
    }

    /// Download and extract the archive, indexing it only when the
    /// resolution pins its integrity.
    pub(crate) async fn fetch<Reporter: self::Reporter>(
        &self,
    ) -> Result<FetchedTarball, TarballError> {
        let (tarball, computed, pkg_files_idx) = self.download::<Reporter>().await?;
        if self.cache_key().is_none() {
            tracing::debug!(
                target: "pnpm::download",
                package_url = ?self.package.url,
                package_id = ?self.package.id,
                "resolution carries no integrity; skipping index row for this archive",
            );
            return Ok(tarball);
        }
        self.queue_computed_rows(&computed, pkg_files_idx).await;
        Ok(tarball)
    }

    /// [`Self::fetch`], indexing an unpinned archive by its computed integrity.
    pub(crate) async fn fetch_indexing_computed<Reporter: self::Reporter>(
        &self,
    ) -> Result<FetchedTarball, TarballError> {
        let (tarball, computed, pkg_files_idx) = self.download::<Reporter>().await?;
        self.queue_computed_rows(&computed, pkg_files_idx).await;
        Ok(tarball)
    }

    async fn download<Reporter: self::Reporter>(
        &self,
    ) -> Result<(FetchedTarball, ArchiveIntegrity, PackageFilesIndex), TarballError> {
        let cache_key = self.cache_key();
        self.check_offline_availability()?;

        tracing::info!(target: "pnpm::download", package_url = ?self.package.url, "New cache");

        let extracted = self.fetch_archive::<Reporter>(
            self.progress_reported.as_ref().zip(cache_key.as_deref()),
        )
        .await?;
        self.finalize_fetched(extracted)
    }

    pub(crate) async fn ingest_local_tarball<Reporter: self::Reporter>(
        &self,
        path: &Path,
    ) -> Result<FetchedLocalTarball, TarballError> {
        let cache_key = self.cache_key();
        let progress_key = self.progress_reported.as_ref().zip(cache_key.as_deref());
        let (extracted, sha1_integrity) = fetch_local_tarball_with_sha1::<Reporter>(
            path,
            &ArchiveVerification::new(self.package.integrity, self.package.integrity_kind),
            self.package.unpacked_size,
            self.extraction_limits(),
            self.package.url,
            self.package.id,
            &self.store.dir,
            self.ignore_file_pattern.clone(),
        )
        .await?;
        emit_progress_fetched::<Reporter>(self.package.id, self.requester, progress_key);
        let (tarball, computed, pkg_files_idx) = self.finalize_fetched(extracted)?;
        self.queue_computed_rows(&computed, pkg_files_idx).await;
        Ok(FetchedLocalTarball { tarball, sha1_integrity })
    }

    fn finalize_fetched(
        &self,
        (computed, mut cas_paths, mut pkg_files_idx, bins): ExtractedFiles,
    ) -> Result<(FetchedTarball, ArchiveIntegrity, PackageFilesIndex), TarballError> {
        self.project_files(&mut cas_paths, &mut pkg_files_idx)?;

        let manifest = pkg_files_idx.manifest.clone();
        let requires_build = match self.format {
            ArchiveFormat::TarGz { .. } => pkg_files_idx.requires_build.expect(
                "fresh tarball extraction records build requirement",
            ),
            ArchiveFormat::Zip { .. } => pkg_files_idx.requires_build.unwrap_or(false),
        };
        let tarball = FetchedTarball {
            integrity: computed.resource.clone(),
            tar_integrity: computed.tar.clone(),
            files_map: cas_paths,
            manifest,
            requires_build,
            bins: bins
                .filter(|_| !self.synthesizes_manifest())
                .map(Arc::new),
        };
        Ok((tarball, computed, pkg_files_idx))
    }

    fn check_offline_availability(&self) -> Result<(), TarballError> {
        if self.fetching.offline && !self.format.is_local(self.package.url) {
            tracing::warn!(
                target: "pnpm::download",
                package_url = ?self.package.url,
                package_id = ?self.package.id,
                "offline mode: tarball missing from local store; refusing network fetch",
            );
            return Err(TarballError::NoOfflineTarball {
                package_id: self.package.id.to_string(),
                url: self.package.url.to_string(),
            });
        }
        Ok(())
    }

    async fn fetch_archive<Reporter: self::Reporter>(
        &self,
        progress_key: Option<(&SharedReportedProgressKeys, &str)>,
    ) -> Result<
        (
            ArchiveIntegrity,
            pnpm_fs::CasPaths,
            PackageFilesIndex,
            Option<BTreeMap<String, PackageBin>>,
        ),
        TarballError,
    > {
        match self.format {
            ArchiveFormat::TarGz {
                unpacked_size,
                file_count,
                revision_addressed,
            } => {
                let kind = if revision_addressed {
                    IntegrityKind::Tar
                } else {
                    self.package.integrity_kind
                };
                fetch_and_extract_archive_with_retry::<Reporter>(
                    self.fetching.http_client,
                    self.package.url,
                    &ArchiveVerification::new(self.package.integrity, kind).skipping_unpinned_tar(),
                    unpacked_size,
                    self.extraction_limits(),
                    download_priority(unpacked_size, file_count),
                    self.package.id,
                    self.requester,
                    &self.store.dir,
                    self.fetching.retry_opts,
                    self.fetching.auth_headers,
                    self.ignore_file_pattern.clone(),
                    progress_key,
                    revision_addressed,
                )
                .await
            }
            ArchiveFormat::Zip { integrity, layout, max_bytes } => {
                let (integrity, files, index) =
                    self.fetch_zip::<Reporter>(integrity, layout, max_bytes).await?;
                Ok((ArchiveIntegrity { resource: integrity, tar: None }, files, index, None))
            }
        }
    }

    async fn fetch_zip<Reporter: self::Reporter>(
        &self,
        integrity: CheckableIntegrity<'_>,
        layout: BufferedLayout<'_>,
        max_bytes: Option<usize>,
    ) -> Result<(Integrity, pnpm_fs::CasPaths, PackageFilesIndex), TarballError> {
        let (paths, index) = fetch_and_extract_zip_with_retry::<Reporter>(
            self.fetching.http_client,
            self.package.url,
            integrity,
            self.package.id,
            self.requester,
            &self.store.dir,
            self.fetching.retry_opts,
            self.fetching.auth_headers,
            layout,
            self.ignore_file_pattern.clone(),
            max_bytes,
            self.extraction_limits(),
        )
        .await?;
        Ok((integrity.integrity().clone(), paths, index))
    }

    /// Whether [`Self::project_files`] replaces the archive's manifest, so
    /// bins read from that manifest during extraction do not apply.
    fn synthesizes_manifest(&self) -> bool {
        matches!(
            self.store_projection,
            ArchiveStoreProjection::Package { append_manifest: Some(_) },
        )
    }

    fn project_files(
        &self,
        cas_paths: &mut pnpm_fs::CasPaths,
        pkg_files_idx: &mut PackageFilesIndex,
    ) -> Result<(), TarballError> {
        match self.store_projection {
            ArchiveStoreProjection::Package { append_manifest } => {
                if let Some(manifest) = append_manifest {
                    apply_append_manifest(
                        &self.store.dir,
                        manifest.bytes,
                        cas_paths,
                        pkg_files_idx,
                    )?;
                }
                apply_placeholder_manifest(&self.store.dir, cas_paths, pkg_files_idx)
            }
            ArchiveStoreProjection::RawArchive => Ok(()),
        }
    }

    /// File the row under the resource's integrity, the key every other
    /// install of this resource looks up, and make it reachable under the
    /// tar's integrity too when the two differ.
    fn queue_computed_rows(
        &self,
        integrity: &ArchiveIntegrity,
        mut pkg_files_idx: PackageFilesIndex,
    ) -> impl Future<Output = ()> + '_ {
        let index_key =
            self.store_projection.store_index_key(&integrity.resource.to_string(), self.package.id);
        let alias = integrity.tag_row(&mut pkg_files_idx, |tar| {
            self.store_projection.store_index_key(&tar.to_string(), self.package.id)
        });
        self.queue_index_row(index_key, pkg_files_idx, alias)
    }

    fn queue_index_row(
        &self,
        index_key: String,
        pkg_files_idx: PackageFilesIndex,
        alias: Option<String>,
    ) -> impl Future<Output = ()> + '_ {
        let fut = if let Some(writer) = &self.store.index_writer {
            Some(writer.queue_with_alias(index_key, pkg_files_idx, alias))
        } else {
            tracing::warn!(
                target: "pnpm::download",
                ?index_key,
                "no shared store-index writer; skipping index row for this archive",
            );
            None
        };
        async move {
            if let Some(fut) = fut {
                fut.await;
            }
        }
    }
}
