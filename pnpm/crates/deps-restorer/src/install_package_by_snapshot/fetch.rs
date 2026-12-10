mod sources;

use super::{
    InstallPackageBySnapshot,
    InstallPackageBySnapshotError,
    InstalledPackage,
    runtime::binary_variant_for_host,
};
use crate::{
    CreateVirtualDirBySnapshot,
    create_virtual_store::requires_build_from_cas_paths,
};
use pnpm_config::{
    DeployedManifest,
    DeployedManifests,
    NodeLinker,
};
use pnpm_directory_fetcher::{
    CopyFiles,
    DirectoryFetchOutput,
    DirectoryFetcher,
    DirectoryFetcherError,
};
use pnpm_fs::lexical_normalize;
use pnpm_lockfile::{
    DirectoryResolution,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    SnapshotEntry,
    VariationsResolution,
};
use pnpm_package_manifest::{
    PackageBin,
    safe_read_package_json_from_dir,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    ProgressLog,
    ProgressMessage,
    Reporter,
};
use pnpm_tarball::{
    CachedCasPaths,
    IngestTarballToStore,
    MemCache,
    TarballError,
};
use std::{
    collections::BTreeMap,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// The per-call inputs of [`InstallPackageBySnapshot::tarball_cas_paths`],
/// alongside the install-scoped ones it reads off `self`.
/// What a custom fetcher made of the lockfile's resolution: a
/// replacement resolution when it declined or delegated, the files when
/// it fetched, neither when no fetcher is configured.
pub(super) struct CustomFetched {
    resolution: Option<LockfileResolution>,
    cas_paths: Option<Arc<pnpm_fs::CasPaths>>,
    extracted: ExtractedPackageMetadata,
    /// See [`crate::SlotImportSource::source_exists`].
    source_exists: bool,
}
pub(super) struct SnapshotFetch<'f> {
    pub(super) package_key: &'f PackageKey,
    package_id: &'f str,
    /// The effective resolution, which a custom fetcher's `delegate`
    /// may have replaced.
    resolution: &'f LockfileResolution,
    download: &'f IngestTarballToStore<'f>,
}
#[derive(Clone, Copy)]
pub(super) struct SlotLink<'s> {
    package_key: &'s PackageKey,
    snapshot: &'s SnapshotEntry,
    package_id: &'s str,
    requires_build: Option<bool>,
    source_is_mutable: bool,
    /// See [`crate::SlotImportSource::source_exists`].
    source_exists: bool,
}
pub(super) struct TarballFetch<'a, AllowBuild> {
    download: &'a IngestTarballToStore<'a>,
    /// The effective resolution, which a custom fetcher's `delegate`
    /// may have replaced.
    resolution: &'a LockfileResolution,
    package_key: &'a PackageKey,
    package_id: &'a str,
    allow_build: &'a AllowBuild,
}

#[derive(Debug, Default)]
pub(super) struct ExtractedPackageMetadata {
    pub manifest: Option<Arc<serde_json::Value>>,
    pub requires_build: Option<bool>,
    pub bins: Option<Arc<BTreeMap<String, PackageBin>>>,
}

/// A package's CAS paths, the metadata its archive carried, and whether
/// its source existed. See [`crate::SlotImportSource::source_exists`].
pub(super) type FetchedCasPaths = (Arc<pnpm_fs::CasPaths>, ExtractedPackageMetadata, bool);

/// A fetch whose source carries no archive metadata.
fn without_metadata(cas_paths: pnpm_fs::CasPaths, source_exists: bool) -> FetchedCasPaths {
    (Arc::new(cas_paths), ExtractedPackageMetadata::default(), source_exists)
}

impl ExtractedPackageMetadata {
    fn from_cached_cas_paths(cached: CachedCasPaths) -> (Arc<pnpm_fs::CasPaths>, Self) {
        (
            cached.files,
            Self {
                manifest: cached.manifest.map(Arc::new),
                requires_build: cached.requires_build,
                bins: cached.bins,
            },
        )
    }
}

/// Reuse an in-flight or completed background download through the
/// shared mem cache when one is given; otherwise fetch standalone.
///
/// Registry resolutions reuse background downloads. Commit-addressed git archives
/// reuse the raw extraction from manifest recovery and still run prepare and
/// packlist processing at installation. Other tarballs fetch standalone to
/// reconcile their store index entries.
pub(super) async fn download_tarball<Reporter: self::Reporter>(
    download: IngestTarballToStore<'_>,
    tarball_mem_cache: Option<&MemCache>,
    revision_addressed: bool,
) -> Result<(Arc<pnpm_fs::CasPaths>, ExtractedPackageMetadata), TarballError> {
    let Some(mem_cache) = tarball_mem_cache else {
        return download
            .run_cached_without_mem_cache::<Reporter>(revision_addressed)
            .await
            .map(ExtractedPackageMetadata::from_cached_cas_paths);
    };
    let cached =
        download.run_cached_with_mem_cache::<Reporter>(mem_cache, revision_addressed).await?;
    Ok((
        Arc::clone(&cached.files),
        ExtractedPackageMetadata {
            manifest: cached.manifest.clone().map(Arc::new),
            requires_build: cached.requires_build,
            bins: cached.bins.clone(),
        },
    ))
}
/// Returns the file map alongside whether the source directory existed to
/// walk. See [`crate::SlotImportSource::source_exists`] for why the caller
/// needs that distinction.
pub(super) fn fetch_directory_resolution(
    workspace_root: &Path,
    dir_resolution: &DirectoryResolution,
    files: CopyFiles,
) -> Result<(pnpm_fs::CasPaths, bool), InstallPackageBySnapshotError> {
    let output = walk_directory(directory_resolution_dir(workspace_root, dir_resolution), files)
        .map_err(InstallPackageBySnapshotError::DirectoryFetch)?;
    Ok((pnpm_fs::cas_paths_from_paths(output.files_map), output.exists))
}

fn directory_resolution_dir(
    workspace_root: &Path,
    dir_resolution: &DirectoryResolution,
) -> PathBuf {
    lexical_normalize(&workspace_root.join(&dir_resolution.directory))
}

/// Swap the fetched `package.json` of a workspace package that `pnpm deploy`
/// installs for its published form. With [`CopyFiles::PackageFiles`], the
/// files that the published `main`, `browser`, and `bin` name are added, as
/// the package files of the published manifest include them.
fn use_deployed_manifest<Reporter: self::Reporter>(
    deployed_manifests: &DeployedManifests,
    source_dir: &Path,
    files: CopyFiles,
    cas_paths: &mut pnpm_fs::CasPaths,
    requester: &str,
) -> Result<(), DirectoryFetcherError> {
    if !cas_paths.contains_key("package.json") {
        return Ok(());
    }
    let Some(deployed) = dunce::canonicalize(source_dir)
        .ok()
        .and_then(|source_dir| deployed_manifests.get(&source_dir))
    else {
        return Ok(());
    };
    match deployed {
        DeployedManifest::Published(manifest_path) => {
            if files == CopyFiles::PackageFiles {
                add_entry_files(
                    manifest_path,
                    &files.fetcher(source_dir.to_path_buf()),
                    cas_paths,
                )?;
            }
            cas_paths.insert(
                "package.json".to_string(),
                pnpm_fs::StoreFile::new(manifest_path.clone()),
            );
        }
        DeployedManifest::Unpublishable { reason } => {
            Reporter::emit(&LogEvent::Pnpm(PnpmLog {
                level: LogLevel::Warn,
                message: format!(
                    "Deploying {} with its package.json unchanged: {reason}",
                    source_dir.display(),
                ),
                prefix: requester.to_string(),
            }));
        }
    }
    Ok(())
}

/// Add the files that the manifest at `manifest_path` names in `main`,
/// `browser`, and `bin`. See [`DirectoryFetcher::missing_entry_files`].
fn add_entry_files(
    manifest_path: &Path,
    source: &DirectoryFetcher,
    cas_paths: &mut pnpm_fs::CasPaths,
) -> Result<(), DirectoryFetcherError> {
    let Some(manifest) = manifest_path
        .parent()
        .map(safe_read_package_json_from_dir)
        .transpose()
        .map_err(DirectoryFetcherError::ReadManifest)?
        .flatten()
    else {
        return Ok(());
    };
    let missing =
        source.missing_entry_files(&manifest, &[], |relative| cas_paths.contains_key(relative))?;
    cas_paths.extend(
        missing
            .into_iter()
            .map(|(relative, path)| (relative, pnpm_fs::StoreFile::new(path))),
    );
    Ok(())
}

/// The directory fetch every directory resolution goes through.
pub(crate) fn walk_directory(
    directory: PathBuf,
    files: CopyFiles,
) -> Result<DirectoryFetchOutput, DirectoryFetcherError> {
    files.fetcher(directory).run()
}
/// `pnpm:progress` `resolved` for a frozen-lockfile snapshot the
/// cold-batch path is about to fetch: one event per (resolved)
/// package, fired before the fetch attempt. In pacquet's
/// frozen-lockfile path the lockfile *is* the resolution, so each
/// snapshot is "already resolved" by the time we reach this site.
///
/// Pulled out of [`InstallPackageBySnapshot::run`] so the
/// event-construction code is unit-testable; the call site itself
/// only fires when a non-empty cold-batch lockfile install runs,
/// which the existing test suite doesn't cover.
pub(super) fn emit_progress_resolved<Reporter: self::Reporter>(
    package_id: String,
    requester: String,
) {
    Reporter::emit(&LogEvent::Progress(ProgressLog {
        level: LogLevel::Debug,
        message: ProgressMessage::Resolved { package_id, requester },
    }));
}

impl InstallPackageBySnapshot<'_> {
    /// Execute the subroutine. Returns the fetched package's CAS file
    /// index, the map relative-archive-path → absolute-store-path
    /// that downstream consumers use to either populate a
    /// virtual-store slot (isolated) or import into a hoisted
    /// `node_modules/<alias>/` directly (hoisted), together with
    /// whether that map points at mutable local source, which only
    /// this function can tell because a custom fetcher's `delegate`
    /// can replace the lockfile's resolution.
    ///
    /// Under [`NodeLinker::Isolated`] the slot has already been
    /// materialized by the time this returns (via
    /// [`CreateVirtualDirBySnapshot`]); the returned map is still
    /// useful to the caller for assembling the
    /// [`crate::CasPathsByPkgId`] index when a workspace mixes
    /// linkers in the future. Under [`NodeLinker::Hoisted`] no slot
    /// is created, the returned map is the only output the caller
    /// gets, and it's threaded into [`crate::link_hoisted_modules()`].
    pub async fn run<Reporter: self::Reporter>(
        &self,
        package_key: &PackageKey,
        metadata: &PackageMetadata,
        snapshot: &SnapshotEntry,
    ) -> Result<InstalledPackage, InstallPackageBySnapshotError> {
        // TODO: skip when already exists in store?
        let package_id = package_key.pkg_id();
        emit_progress_resolved::<Reporter>(package_id.clone(), self.ctx.requester.to_owned());

        let download = self.ingest(metadata, &package_id);
        let custom =
            self.custom_fetch::<Reporter>(package_key, metadata, &package_id, &download).await?;
        let resolution = custom.resolution.as_ref().unwrap_or(&metadata.resolution);
        // Derived from the effective resolution, not the lockfile's: a
        // custom fetcher's `delegate` can resolve to a directory, and
        // then the file map points at mutable source even though the
        // lockfile entry says otherwise.
        let source_is_mutable = matches!(resolution, LockfileResolution::Directory(_));
        let (cas_paths, extracted, source_exists) = match custom.cas_paths {
            Some(paths) => (paths, custom.extracted, custom.source_exists),
            None => {
                self.fetch_cas_paths::<Reporter>(SnapshotFetch {
                    package_key,
                    package_id: &package_id,
                    resolution,
                    download: &download,
                })
                .await?
            }
        };
        self.link_slot::<Reporter>(
            SlotLink {
                package_key,
                snapshot,
                package_id: &package_id,
                requires_build: extracted.requires_build,
                source_is_mutable,
                source_exists,
            },
            &cas_paths,
        )?;
        Ok(InstalledPackage {
            cas_paths,
            manifest: extracted.manifest,
            requires_build: extracted.requires_build,
            bins: extracted.bins,
            source_is_mutable,
            source_exists,
        })
    }

    fn ingest<'d>(
        &'d self,
        metadata: &'d PackageMetadata,
        package_id: &'d str,
    ) -> IngestTarballToStore<'d> {
        let mut download = self.empty_ingest(package_id);
        download.package.integrity_kind =
            metadata.resolution.integrity_target(self.ctx.config.lockfile_integrity_target).into();
        download.package.integrity = metadata.resolution.checkable_integrity();
        download
    }

    pub(super) fn empty_ingest<'d>(&'d self, package_id: &'d str) -> IngestTarballToStore<'d> {
        let config = self.ctx.config;
        IngestTarballToStore {
            fetching: pnpm_tarball::ArchiveFetchOptions {
                http_client: self.fetching.http_client,
                auth_headers: &config.auth_headers,
                retry_opts: config.retry_opts(),
                offline: config.offline,
                tar_limits: pnpm_tarball::TarLimits::new(config.max_tarball_unpacked_size),
            },
            package: pnpm_tarball::TarballPackage {
                integrity_kind: pnpm_tarball::IntegrityKind::Resource,
                integrity: None,
                unpacked_size: None,
                file_count: None,
                url: "",
                id: package_id,
            },
            store: pnpm_tarball::ArchiveStoreContext {
                dir: std::borrow::Cow::Borrowed(&config.store_dir),
                index: self.fetching.store_index.cloned(),
                index_writer: self.fetching.store_index_writer.cloned(),
                verify_integrity: config.verify_store_integrity,
                strict_pkg_content_check: config.strict_store_pkg_content_check,
                verified_files_cache: Arc::clone(self.fetching.verified_files_cache),
                prefetched_cas_paths: self.fetching.prefetched_cas_paths,
            },

            requester: self.ctx.requester,

            ignore_file_pattern: None,

            progress_reported: self.fetching.progress_reported.cloned(),
            store_projection: pnpm_tarball::ArchiveStoreProjection::Package {
                append_manifest: None,
            },
        }
    }

    /// Returns the fetched CAS paths alongside extracted package metadata and
    /// whether the source they came from existed. Always `true` except for a
    /// directory resolution; see [`crate::SlotImportSource::source_exists`].
    async fn fetch_cas_paths<Reporter: self::Reporter>(
        &self,
        fetch: SnapshotFetch<'_>,
    ) -> Result<FetchedCasPaths, InstallPackageBySnapshotError> {
        // Named local so both git fetchers can borrow it across their
        // `.await` without depending on temporary-lifetime extension.
        let allow_build = self.allow_build();
        match fetch.resolution {
            LockfileResolution::Tarball(_) | LockfileResolution::Registry(_) => self
                .fetch_snapshot_tarball::<Reporter>(&fetch, &allow_build)
                .await
                .map(|(cas_paths, extracted)| (cas_paths, extracted, true)),
            LockfileResolution::Directory(dir_resolution) => {
                self.fetch_directory::<Reporter>(dir_resolution)
            }
            // Runtime artifacts (Node.js / Bun / Deno). `Binary`
            // and `Variations` carry a `BinaryResolution` describing
            // the archive to fetch. `Variations` is the multi-
            // platform wrapper: pick the variant whose `targets`
            // includes the host triple, then route through the same
            // `BinaryResolution` extractor.
            LockfileResolution::Binary(binary) => {
                self.fetch_binary::<Reporter>(binary, fetch.package_key).await
                    .map(|cas_paths| without_metadata(cas_paths, true))
            }
            LockfileResolution::Variations(variations) => {
                self.fetch_host_variant::<Reporter>(variations, fetch.package_key).await
            }
            LockfileResolution::Crate(resolution) => {
                self.fetch_crate_tool(&fetch, resolution).await
            }
            LockfileResolution::Git(git_resolution) => self
                .fetch_git::<Reporter>(&fetch, git_resolution, &allow_build)
                .await
                .map(|cas_paths| without_metadata(cas_paths, true)),
            // A custom-typed resolution cannot be materialized without
            // a custom fetcher that claims it.
            LockfileResolution::Custom(custom) => {
                Err(InstallPackageBySnapshotError::UnsupportedResolutionType {
                    resolution_type: custom.resolution_type.to_string(),
                })
            }
        }
    }

    /// The files of an injected local directory, imported straight from
    /// the source without a store write. Under `pnpm deploy` the
    /// `package.json` is the published one, see
    /// [`pnpm_config::DeployedManifests`].
    fn fetch_directory<Reporter: self::Reporter>(
        &self,
        dir_resolution: &DirectoryResolution,
    ) -> Result<FetchedCasPaths, InstallPackageBySnapshotError> {
        let config = self.ctx.config;
        let files = CopyFiles::from_deploy_all_files(config.deploy_all_files);
        let (mut cas_paths, exists) =
            fetch_directory_resolution(self.ctx.workspace_root, dir_resolution, files)?;
        if let Some(deployed_manifests) = &config.deployed_manifests {
            use_deployed_manifest::<Reporter>(
                deployed_manifests,
                &directory_resolution_dir(self.ctx.workspace_root, dir_resolution),
                files,
                &mut cas_paths,
                self.ctx.requester,
            )
            .map_err(InstallPackageBySnapshotError::DirectoryFetch)?;
        }
        Ok(without_metadata(cas_paths, exists))
    }

    async fn fetch_host_variant<Reporter: self::Reporter>(
        &self,
        variations: &VariationsResolution,
        package_key: &PackageKey,
    ) -> Result<FetchedCasPaths, InstallPackageBySnapshotError> {
        let binary =
            binary_variant_for_host(variations, package_key, self.runtime_platform_selector)?;
        self.fetch_binary::<Reporter>(binary, package_key).await
            .map(|cas_paths| without_metadata(cas_paths, true))
    }

    async fn fetch_snapshot_tarball<Reporter: self::Reporter>(
        &self,
        fetch: &SnapshotFetch<'_>,
        allow_build: &(impl Fn(&str) -> Option<bool> + Send + Sync),
    ) -> Result<(Arc<pnpm_fs::CasPaths>, ExtractedPackageMetadata), InstallPackageBySnapshotError>
    {
        self.tarball_cas_paths::<Reporter>(TarballFetch {
            download: fetch.download,
            resolution: fetch.resolution,
            package_key: fetch.package_key,
            package_id: fetch.package_id,
            allow_build,
        })
        .await
    }

    fn allow_build(&self) -> impl Fn(&str) -> Option<bool> + Send + Sync {
        let policy = self.ctx.allow_build_policy;
        move |dep_path: &str| policy.check(dep_path)
    }

    /// Under hoisted, the virtual-store slot would be unused,
    /// [`crate::link_hoisted_modules()`] consumes the CAS paths
    /// directly to materialize project-tree `node_modules/`
    /// directories, so any slot written here would only waste disk.
    /// Hoisted skips both `linkAllModules` (slot symlinks) and
    /// `linkAllPkgs` (slot file imports), and runs `linkHoistedModules`
    /// over the CAS paths instead.
    fn link_slot<Reporter: self::Reporter>(
        &self,
        slot: SlotLink<'_>,
        cas_paths: &pnpm_fs::CasPaths,
    ) -> Result<(), InstallPackageBySnapshotError> {
        let config = self.ctx.config;
        if self.defer_link
            || !matches!(self.ctx.linker.kind, NodeLinker::Isolated | NodeLinker::Pnp)
        {
            return Ok(());
        }
        CreateVirtualDirBySnapshot {
            dependencies: crate::SnapshotDependencyLinks {
                package_key: slot.package_key,
                snapshot: slot.snapshot,
                skipped: self.skipped,
                include_optional: self.include_optional_dependencies,
                removed_aliases: &[],
                symlink: config.symlink,
            },
            import: crate::PackageImportOptions::from_config(
                config,
                self.ctx.caches.logged_methods,
                self.ctx.requester,
                self.ctx.caches.swap_lock,
            ),
            source: crate::SlotImportSource {
                is_mutable: slot.source_is_mutable,
                source_exists: slot.source_exists,
                force: false,
                awaits_build: false,
                needs_build: slot.requires_build.unwrap_or_else(|| {
                    requires_build_from_cas_paths(cas_paths)
                }) || crate::snapshot_has_patch(slot.package_key),
            },
            layout: self.ctx.linker.layout,
            cas_paths,

            package_id: slot.package_id,

            // The non-deferred slot link runs only on the fresh
            // single-package path (no previous install to diff
            // against), so there are never obsolete children here.

            // The fresh single-package path materializes one slot;
            // there is no per-install batch to amortize a cache
            // layout over.
            dir_clone_cache: None,
            #[cfg(test)]
            link_concurrency_probe: self.link_concurrency_probe,
        }
        .run::<Reporter>()
        .map_err(InstallPackageBySnapshotError::CreateVirtualDir)
    }
}
