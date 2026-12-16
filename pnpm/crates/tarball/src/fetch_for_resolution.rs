//! Download a remote tarball during resolution and share the extraction
//! through the in-memory cache.

use crate::{
    ArchiveIntegrity,
    CacheClaimGuard,
    CacheHeaders,
    CacheSlotClaim,
    CacheValue,
    CachedTarball,
    MemCache,
    RetryOpts,
    TarballError,
    TarballPackage,
    apply_placeholder_manifest,
    archive_integrity::{
        ArchiveVerification,
        IntegrityKind,
    },
    cas_manifest::{
        read_resolution_manifest,
        read_root_resolution_manifest,
        subdir_manifest_path,
    },
    claim_cache_entry,
    download::{
        AttemptedFetch,
        fetch_and_extract_conditional,
    },
    package_mem_cache_key,
    wait_for_cached_tarball,
};
use pnpm_checkable_integrity::CheckableIntegrity;
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
    UNPRIORITIZED,
};
use pnpm_package_manifest::PackageBin;
use pnpm_reporter::Reporter;
use pnpm_store_dir::{
    PackageFilesIndex,
    StoreDir,
    StoreIndexWriter,
    store_index_key,
};
use ssri::Integrity;
use std::{
    collections::BTreeMap,
    sync::Arc,
};
use tokio::sync::RwLock;

/// Outcome of [`FetchTarballForResolution::run`]: the sha512 integrity
/// computed from the downloaded tarball and the bundled manifest read
/// from its `package.json`. The extracted CAFS paths are not returned;
/// they are stashed in the shared [`MemCache`] under the archive's
/// computed integrity so the install pass, which records that same hash
/// in the lockfile, reuses them without re-downloading.
#[derive(Debug)]
pub struct ResolvedTarball {
    /// The integrity [`TarballPackage::integrity_kind`] resolves to: the pinned
    /// one, or the computed one when nothing was pinned.
    pub integrity: Integrity,
    /// The tar's integrity, when the archive decodes in full. `None` also
    /// when the archive came from the in-memory cache, which keeps no hash.
    pub tar_integrity: Option<Integrity>,
    /// `None` when the archive ships no `package.json` where
    /// [`FetchTarballForResolution::manifest_subdir`] points. An empty
    /// object when it ships one that keeps no bundled field, so the
    /// resolver reports the missing name.
    pub manifest: Option<serde_json::Value>,
    /// Caching headers of the response that produced this archive. Empty
    /// when the bytes came from the in-memory cache rather than the network.
    pub cache_headers: CacheHeaders,
    /// The URL the archive was served from, after redirects.
    pub final_url: String,
}

/// A resolve-time fetch that may be satisfied by `304 Not Modified`.
pub enum TarballResolutionFetch {
    Resolved(ResolvedTarball),
    NotModified(NotModifiedResponse),
}

/// A `304 Not Modified` answer to a conditional archive request.
#[derive(Debug)]
pub struct NotModifiedResponse {
    pub cache_headers: CacheHeaders,
    /// The URL that answered, after redirects.
    pub final_url: String,
}

/// Download a remote tarball during *resolution*, settle its sha512
/// integrity (computed from the bytes, or checked against the one the
/// caller pins), extract it to the store, and read its bundled manifest.
///
/// Remote (non-registry) https-tarball direct dependencies carry no
/// name/version/integrity at resolve time; those live in the tarball's
/// `package.json`, learned only after the fetch. pacquet builds the
/// lockfile before the install pass, so the `TarballResolver` must
/// fetch here to fill `manifest` + `integrity` into its
/// `ResolveResult`.
pub struct FetchTarballForResolution<'a> {
    pub http_client: &'a ThrottledClient,
    pub store: ResolutionStore<'a>,
    /// The archive to read and what is already known about it.
    ///
    /// `id` is used for scoped auth lookup and for the store-index row
    /// this fetch writes; it must be the `pkg_id` the install pass
    /// derives from the lockfile entry (the bare URL for a remote
    /// tarball) or the two passes file the same content under two rows.
    ///
    /// `integrity` is `None` when this fetch is what discovers the hash,
    /// and `Some` when the resolution already pins one and the fetch
    /// only reads the bundled manifest. Leaving a pinned hash out would
    /// let a tampered archive drive the dependency walk.
    pub package: TarballPackage<'a>,
    pub auth_headers: &'a AuthHeaders,
    pub retry_opts: RetryOpts,
    /// See [`crate::ArchiveFetchOptions::tar_limits`].
    pub tar_limits: crate::TarLimits,
    /// Directory *within* the archive holding the package, for a
    /// git-hosted dep that points at one directory of a repo
    /// (`#path:/packages/foo`). The archive spans the whole repo, so
    /// the root `package.json` describes the repo, not the package,
    /// read the manifest from here instead. `None` reads the root.
    ///
    /// Matches the resolution's `path` field verbatim, leading slash
    /// and all.
    ///
    /// Setting this suppresses the store-index row: the extracted
    /// index describes the archive, not the named subpackage, so
    /// there is no row to write that the key would honestly describe.
    pub manifest_subdir: Option<&'a str>,
    /// Whether the resolution pins a registry revision, whose protocol
    /// allows exactly one GET and rejects redirects. This read is that
    /// GET, so it publishes under the revision-addressed cache identity
    /// the install pass looks the archive up by, and the install spends
    /// no second one.
    pub revision_addressed: bool,
}

/// The store a resolution-time read extracts into.
pub struct ResolutionStore<'a> {
    pub dir: &'a StoreDir,
    /// Receives the store-index row of the archive, when there is one to write.
    pub index_writer: Option<Arc<StoreIndexWriter>>,
}

struct ExtractedTarball {
    integrity: ArchiveIntegrity,
    files: Arc<pnpm_fs::CasPaths>,
    /// Manifest the caller asked for: the archive root, or a subdirectory.
    manifest: Option<serde_json::Value>,
    /// Archive-root bundled subset. The mem-cache slot is keyed by the
    /// archive, so waiters always see this rather than a subdirectory.
    root_manifest: Option<serde_json::Value>,
    bins: Option<Arc<BTreeMap<String, PackageBin>>>,
}

struct ExtractedWithValidators {
    body: ExtractedTarball,
    cache_headers: CacheHeaders,
    final_url: String,
}

impl ExtractedWithValidators {
    fn into_resolved(self, kind: IntegrityKind) -> Result<ResolvedTarball, TarballError> {
        let integrity = self.body.integrity
            .of(kind)
            .cloned()
            .ok_or_else(|| TarballError::IncompleteTar {
                url: self.final_url.clone(),
                reason: "the gzip stream does not decode in full".to_string(),
            })?;
        Ok(ResolvedTarball {
            integrity,
            tar_integrity: self.body.integrity.tar,
            manifest: self.body.manifest,
            cache_headers: self.cache_headers,
            final_url: self.final_url,
        })
    }
}

enum FetchedBody {
    Extracted(Box<ExtractedWithValidators>),
    NotModified(NotModifiedResponse),
}

impl FetchTarballForResolution<'_> {
    pub async fn run<Reporter: self::Reporter>(
        self,
        mem_cache: Option<&MemCache>,
    ) -> Result<ResolvedTarball, TarballError> {
        let url = self.package.url.to_string();
        match self.run_with_cache::<Reporter>(mem_cache, None).await? {
            TarballResolutionFetch::Resolved(resolved) => Ok(resolved),
            TarballResolutionFetch::NotModified(_) => {
                Err(TarballError::HttpStatus(crate::HttpStatusError { url, status: 304 }))
            }
        }
    }

    /// `if_none_match` asks the origin to answer `304` when the stored
    /// representation is still current. Callers then keep the integrity
    /// they already recorded for that validator.
    pub async fn run_with_cache<Reporter: self::Reporter>(
        self,
        mem_cache: Option<&MemCache>,
        if_none_match: Option<&str>,
    ) -> Result<TarballResolutionFetch, TarballError> {
        match (mem_cache, self.package.integrity, if_none_match) {
            (Some(mem_cache), Some(_), None) => {
                self.run_pinned::<Reporter>(mem_cache).await.map(TarballResolutionFetch::Resolved)
            }
            (mem_cache, _, _) => self.fetch_and_publish::<Reporter>(mem_cache, if_none_match).await,
        }
    }

    /// A pinned read names the archive before the fetch, so it claims
    /// the same slot the install-pass ingest uses. Winning the claim
    /// fetches; losing it parks on the in-flight extraction and reads
    /// the bundled manifest from the settled slot.
    async fn run_pinned<Reporter: self::Reporter>(
        self,
        mem_cache: &MemCache,
    ) -> Result<ResolvedTarball, TarballError> {
        let mem_cache_key = package_mem_cache_key(
            self.package.url,
            self.package.integrity.map(CheckableIntegrity::integrity),
            self.revision_addressed,
        );
        loop {
            match claim_cache_entry(mem_cache, &mem_cache_key) {
                // A settled slot holds no hash, so it cannot say whether the pin
                // names the resource or the tar.
                CacheSlotClaim::Existing(cache_lock)
                    if self.kind() == IntegrityKind::ResourceOrTar =>
                {
                    drop(cache_lock);
                    let url = self.package.url.to_string();
                    return match self.fetch_and_publish::<Reporter>(Some(mem_cache), None).await? {
                        TarballResolutionFetch::Resolved(resolved) => Ok(resolved),
                        TarballResolutionFetch::NotModified(_) => {
                            Err(TarballError::HttpStatus(crate::HttpStatusError {
                                url,
                                status: 304,
                            }))
                        }
                    };
                }
                CacheSlotClaim::Existing(cache_lock) => {
                    if let Some(resolved) =
                        self.take_cached(mem_cache, &mem_cache_key, &cache_lock).await?
                    {
                        return Ok(resolved);
                    }
                }
                CacheSlotClaim::Claimed(claim) => {
                    return self.fetch_as_owner::<Reporter>(claim).await;
                }
            }
        }
    }

    async fn take_cached(
        &self,
        mem_cache: &MemCache,
        mem_cache_key: &str,
        cache_lock: &Arc<RwLock<CacheValue>>,
    ) -> Result<Option<ResolvedTarball>, TarballError> {
        let Some(cached) =
            wait_for_cached_tarball(mem_cache, mem_cache_key, cache_lock, self.package.url).await?
        else {
            return Ok(None);
        };
        let integrity = self.package.integrity
            .map(|integrity| integrity.integrity().clone())
            .expect("a pinned read claims a hashed cache identity");
        let manifest = self.resolution_manifest(&cached.files, cached.manifest.as_ref()).await?;
        Ok(Some(ResolvedTarball {
            integrity,
            tar_integrity: None,
            manifest,
            cache_headers: CacheHeaders::default(),
            final_url: self.package.url.to_owned(),
        }))
    }

    /// See [`ResolvedTarball::manifest`]. `root_manifest` is the
    /// archive-root bundled subset extraction recorded, if any.
    async fn resolution_manifest(
        &self,
        files: &pnpm_fs::CasPaths,
        root_manifest: Option<&serde_json::Value>,
    ) -> Result<Option<serde_json::Value>, TarballError> {
        match (self.manifest_subdir, root_manifest) {
            (Some(subdir), _) => {
                read_resolution_manifest(files, &subdir_manifest_path(subdir)).await
            }
            (None, Some(manifest)) => Ok(Some(manifest.clone())),
            (None, None) => read_root_resolution_manifest(files).await,
        }
    }

    async fn fetch_as_owner<Reporter: self::Reporter>(
        self,
        claim: CacheClaimGuard<'_>,
    ) -> Result<ResolvedTarball, TarballError> {
        match self.fetch_extracted::<Reporter>(None).await {
            Ok(FetchedBody::Extracted(extracted)) => {
                let cached = CachedTarball {
                    files: Arc::clone(&extracted.body.files),
                    manifest: extracted.body.root_manifest.clone(),
                    requires_build: None,
                    bins: extracted.body.bins.clone(),
                };
                match extracted.into_resolved(self.kind()) {
                    Ok(resolved) => {
                        claim.publish_available(cached).await;
                        Ok(resolved)
                    }
                    Err(err) => {
                        claim.publish_failed(&err).await;
                        Err(err)
                    }
                }
            }
            Ok(FetchedBody::NotModified(_)) => {
                let err = TarballError::HttpStatus(crate::HttpStatusError {
                    url: self.package.url.to_string(),
                    status: 304,
                });
                claim.publish_failed(&err).await;
                Err(err)
            }
            Err(err) => {
                claim.publish_failed(&err).await;
                Err(err)
            }
        }
    }

    async fn fetch_and_publish<Reporter: self::Reporter>(
        self,
        mem_cache: Option<&MemCache>,
        if_none_match: Option<&str>,
    ) -> Result<TarballResolutionFetch, TarballError> {
        let prepared = match mem_cache {
            Some(cache) if if_none_match.is_none() && self.can_reuse_add_archive() => {
                cache.take_add_archive(self.package.url).await
            }
            _ => None,
        };
        let fetched = match prepared {
            Some(archive) => {
                self.check_add_archive_access()?;
                FetchedBody::Extracted(Box::new(self.process_extracted(*archive).await?))
            }
            None => self.fetch_extracted::<Reporter>(if_none_match).await?,
        };
        match fetched {
            FetchedBody::NotModified(response) => Ok(TarballResolutionFetch::NotModified(response)),
            FetchedBody::Extracted(extracted) => {
                if let Some(mem_cache) = mem_cache {
                    insert_available_if_vacant(
                        mem_cache,
                        package_mem_cache_key(
                            self.package.url,
                            extracted.body.integrity.of(self.kind()),
                            self.revision_addressed,
                        ),
                        CachedTarball {
                            files: Arc::clone(&extracted.body.files),
                            manifest: extracted.body.root_manifest.clone(),
                            requires_build: None,
                            bins: extracted.body.bins.clone(),
                        },
                    );
                }
                extracted.into_resolved(self.kind()).map(TarballResolutionFetch::Resolved)
            }
        }
    }

    fn can_reuse_add_archive(&self) -> bool {
        self.package.integrity.is_none()
            && !self.revision_addressed
            && self.manifest_subdir.is_none()
            && self.package.id == self.package.url
    }

    fn kind(&self) -> IntegrityKind {
        if self.revision_addressed { IntegrityKind::Tar } else { self.package.integrity_kind }
    }

    /// Read the manifest needed to name a remote add selector. The install takes
    /// the extraction and writes its index row using the install's writer.
    pub async fn prepare_add(
        &self,
        cache: &MemCache,
    ) -> Result<Option<serde_json::Value>, TarballError> {
        self.check_add_archive_access()?;
        let archives = cache.add_archives.get_or_init(Default::default);
        let slot = Arc::clone(
            archives
                .entry(self.package.url.to_owned())
                .or_default()
                .value(),
        );
        let mut prepared = slot.lock().await;
        if let Some(entry) = prepared.as_ref() {
            return Ok(entry.index.manifest.clone());
        }
        match self.fetch_archive::<pnpm_reporter::SilentReporter>(None).await? {
            AttemptedFetch::Extracted(archive) => {
                let entry = prepared.insert(archive);
                Ok(entry.index.manifest.clone())
            }
            AttemptedFetch::NotModified(_) => {
                Err(TarballError::HttpStatus(crate::HttpStatusError {
                    url: self.package.url.to_owned(),
                    status: 304,
                }))
            }
        }
    }

    fn check_add_archive_access(&self) -> Result<(), TarballError> {
        if !self.auth_headers.allows_fetch(self.package.url) {
            return Err(TarballError::OffAllowlist {
                url: pnpm_network::redact_url_credentials(self.package.url),
            });
        }
        self.auth_headers.record_route(self.package.url, Some(self.package.id));
        Ok(())
    }

    async fn fetch_archive<Reporter: self::Reporter>(
        &self,
        if_none_match: Option<&str>,
    ) -> Result<AttemptedFetch, TarballError> {
        fetch_and_extract_conditional::<Reporter>(
            self.http_client,
            self.package.url,
            &ArchiveVerification::new(self.package.integrity, self.kind()),
            self.package.unpacked_size,
            self.tar_limits,
            UNPRIORITIZED,
            self.package.id,
            self.package.url,
            self.store.dir,
            self.retry_opts,
            self.auth_headers,
            None,
            None,
            self.revision_addressed,
            if_none_match,
        )
        .await
    }

    /// Resolve-time tarball fetches compute integrity from bytes and
    /// gate the dependency walk, so they use the same priority class as
    /// packument requests instead of queuing behind sized downloads.
    async fn fetch_extracted<Reporter: self::Reporter>(
        &self,
        if_none_match: Option<&str>,
    ) -> Result<FetchedBody, TarballError> {
        let fetched = self.fetch_archive::<Reporter>(if_none_match).await?;
        match fetched {
            AttemptedFetch::NotModified(meta) => {
                Ok(FetchedBody::NotModified(NotModifiedResponse {
                    cache_headers: meta.cache_headers,
                    final_url: meta.final_url,
                }))
            }
            AttemptedFetch::Extracted(extracted) => {
                self.process_extracted(*extracted).await
                    .map(Box::new)
                    .map(FetchedBody::Extracted)
            }
        }
    }

    async fn process_extracted(
        &self,
        extracted: crate::download::ExtractedArchive,
    ) -> Result<ExtractedWithValidators, TarballError> {
        let mut cas_paths = extracted.files;
        let mut pkg_files_idx = extracted.index;
        let integrity = extracted.integrity;
        apply_placeholder_manifest(self.store.dir, &mut cas_paths, &mut pkg_files_idx)?;
        let root_manifest = pkg_files_idx.manifest.clone();
        let manifest = self.resolution_manifest(&cas_paths, root_manifest.as_ref()).await?;
        self.record_store_index_row(&integrity, pkg_files_idx).await;
        Ok(ExtractedWithValidators {
            body: ExtractedTarball {
                integrity,
                files: Arc::new(cas_paths),
                manifest,
                root_manifest,
                bins: extracted.bins.map(Arc::new),
            },
            cache_headers: extracted.meta.cache_headers,
            final_url: extracted.meta.final_url,
        })
    }

    /// File this extraction under the caller's `package_id`, the same
    /// `pkg_id` the install pass derives from the lockfile entry. Deriving
    /// a `name@version` from the bundled manifest instead would file a
    /// remote tarball under a key nothing ever reads, leaving the install
    /// pass to write a second row for the same content.
    ///
    /// A subdirectory package gets no row. Its key would name the
    /// subpackage while `pkg_files_idx` describes the whole archive
    /// (the repo's manifest and every repo file) and a row whose
    /// key and payload disagree is worse than none: consumers that
    /// trust `PackageFilesIndex.manifest` / `files` to match the key
    /// (bin linking, file materialization) would read the repo.
    fn record_store_index_row(
        &self,
        integrity: &ArchiveIntegrity,
        mut pkg_files_idx: PackageFilesIndex,
    ) -> impl Future<Output = ()> + '_ {
        let index_key = self.manifest_subdir
            .is_none()
            .then(|| store_index_key(&integrity.resource.to_string(), self.package.id));
        let fut = match (index_key, &self.store.index_writer) {
            (None, _) => None,
            (Some(index_key), None) => {
                tracing::warn!(
                    target: "pnpm::download",
                    ?index_key,
                    "no shared store-index writer; skipping index row for this resolve-time tarball",
                );
                None
            }
            (Some(index_key), Some(writer)) => {
                let alias = integrity.tag_row(&mut pkg_files_idx, |tar| {
                    store_index_key(&tar.to_string(), self.package.id)
                });
                Some(writer.queue_with_alias(index_key, pkg_files_idx, alias))
            }
        };
        async move {
            if let Some(fut) = fut {
                fut.await;
            }
        }
    }
}

fn insert_available_if_vacant(mem_cache: &MemCache, key: String, cached: CachedTarball) {
    if let dashmap::mapref::entry::Entry::Vacant(entry) = mem_cache.entry(key) {
        entry.insert(Arc::new(RwLock::new(CacheValue::Available(Arc::new(cached)))));
    }
}
