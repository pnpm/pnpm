//! Reading what a tarball resolution does not describe on its own.
//!
//! A resolver hands back a [`ResolveResult`] whose resolution may carry
//! no integrity for the lockfile to record, no manifest for the
//! dependency walk to read the package's children from, or neither:
//! `manifest` is optional in the pnpmfile `resolvers` contract. Both
//! answers live in the archive's bytes, so one read settles both and
//! every edge that resolves to the same content shares it.

use super::PrefetchingResolver;
use pnpm_deps_restorer::{
    CustomFetcherSession,
    ResolvedTarballMetadata,
    local_file_tarball_install_url,
};
use pnpm_lockfile::{
    IntegrityTarget,
    LockfileResolution,
    is_git_hosted_tarball_url,
};
use pnpm_reporter::{
    Reporter,
    SilentReporter,
};
use pnpm_resolving_resolver_base::{
    ResolveError,
    ResolveResult,
};
use pnpm_tarball::{
    FetchTarballForResolution,
    IntegrityKind,
    alias_available_cache_entry,
    package_mem_cache_key,
};
use std::{
    path::Path,
    sync::Arc,
};

impl<Reporter: self::Reporter + 'static> PrefetchingResolver<Reporter> {
    /// Fill in whichever of a resolution's integrity and manifest the
    /// archive has to answer for, in one read. [`MissingTarballMetadata`]
    /// decides which of them those are, and which shapes are read at all.
    ///
    /// Returns whether the read settled the integrity, which then names the
    /// hash `lockfile.integrityTarget` asks for.
    pub(super) async fn populate_missing_tarball_metadata(
        &self,
        result: &mut ResolveResult,
        lockfile_dir: &Path,
    ) -> Result<bool, ResolveError> {
        let Some((missing, tarball)) =
            MissingTarballMetadata::of(result, self.ctx.policy.custom_session.is_some())
        else {
            return Ok(false);
        };
        let metadata = match self.read_archive_once(result, tarball, lockfile_dir).await {
            Ok(metadata) => metadata,
            Err(err)
                if is_missing_local_tarball(&err)
                    && tarball.is_some_and(|tarball| {
                        tarball.integrity.is_some() && tarball.tarball.starts_with("file:")
                    }) =>
            {
                return Ok(false);
            }
            Err(err) => return Err(err),
        };
        // A read that pinned the hash under a lockfile that pins tars learned
        // the tar's hash too.
        let pins_tar = tarball.is_some_and(|tarball| {
            self.read_integrity_kind(tarball) == IntegrityKind::ResourceOrTar
        });
        let missing =
            MissingTarballMetadata { integrity: missing.integrity || pins_tar, ..missing };
        self.record_archive_metadata(result, missing, metadata);
        Ok(missing.integrity && self.ctx.policy.custom_session.is_none())
    }

    /// Write back whichever halves the read was there to settle, leaving every
    /// other field of the resolution as the resolver wrote it.
    fn record_archive_metadata(
        &self,
        result: &mut ResolveResult,
        missing: MissingTarballMetadata,
        metadata: ResolvedTarballMetadata,
    ) {
        if self.ctx.policy.custom_session.is_some() {
            // A fetcher can select different content for the same URL, and
            // the manifest below was read out of whatever it chose. The read
            // settles which resolution the lockfile records for that content.
            result.resolution = metadata.resolution.clone();
        } else if missing.integrity
            && let LockfileResolution::Tarball(tarball) = &mut result.resolution
        {
            // An unpinned read is shared by URL alone, since the hash is what
            // it is there to learn; each edge keeps its other fields.
            tarball.integrity = metadata.resolution.integrity().cloned();
        }
        if missing.manifest
            && let Some(manifest) = metadata.manifest
        {
            result.package.manifest = Some(manifest);
        }
    }

    /// Read the archive once per distinct content and share the result
    /// with every other edge that resolves to it. Concurrent first-callers
    /// park on the same [`tokio::sync::OnceCell`] rather than both downloading.
    async fn read_archive_once(
        &self,
        result: &ResolveResult,
        tarball: Option<&pnpm_lockfile::TarballResolution>,
        lockfile_dir: &Path,
    ) -> Result<ResolvedTarballMetadata, ResolveError> {
        // A resolution that names no archive leaves the URL to the fetcher that
        // claims it, the way the install pass does for the same resolution.
        let package_url = tarball.map_or_else(String::new, |tarball| {
            local_file_tarball_install_url(tarball.tarball.as_str().into(), lockfile_dir)
                .into_owned()
        });
        // Scope credentials are selected from `name@version` when the
        // resolver knows it; direct URL tarballs fall back to URL identity,
        // and a resolution without one is named by the resolver's own id.
        let package_id = match result.package.name_ver.as_ref() {
            Some(name_ver) => format!("{}@{}", name_ver.name, name_ver.suffix),
            None if tarball.is_some() => package_url.clone(),
            None => result.id.as_str().to_owned(),
        };
        let cache_key = self.tarball_metadata_cache_key(result, tarball, &package_id)?;
        let cell = Arc::clone(&self.tarball_metadata_cache.entry(cache_key).or_default());
        cell.get_or_try_init(|| async {
            match (self.ctx.policy.custom_session.as_ref(), tarball) {
                (Some(session), _) => {
                    self.read_archive_by_custom_fetcher(
                        session,
                        result,
                        (&package_url, &package_id),
                        lockfile_dir,
                    )
                    .await
                }
                (None, Some(tarball)) => {
                    self.read_archive(tarball, &package_url, &package_id).await
                }
                // Only a fetcher hook can read an archive the resolution does
                // not name, and `MissingTarballMetadata::of` reports such a
                // resolution only when one is configured.
                (None, None) => Ok(ResolvedTarballMetadata {
                    resolution: result.resolution.clone(),
                    manifest: None,
                }),
            }
        })
        .await
        .cloned()
    }

    /// Custom fetchers can choose different content for the same URL for
    /// different packages. The native key carries the pinned hash as well
    /// as the URL, so a read that verifies is never served the bytes of
    /// one that could not, and the network policy the read runs under,
    /// since that is what the extraction it publishes is keyed by. An
    /// unpinned read names neither: the hash is what it is there to learn,
    /// and a revision cannot be recorded without one.
    ///
    /// Each key leads with its kind and separates its parts with a tab,
    /// which neither a URL, an integrity nor a package id can contain, so
    /// no key of one kind can spell a key of another.
    pub(super) fn tarball_metadata_cache_key(
        &self,
        result: &ResolveResult,
        tarball: Option<&pnpm_lockfile::TarballResolution>,
        package_id: &str,
    ) -> Result<String, ResolveError> {
        let Some(tarball) = tarball.filter(|_| self.ctx.policy.custom_session.is_none()) else {
            return Ok(format!(
                "custom\t{package_id}\t{}",
                serde_json::to_string(&result.resolution)?,
            ));
        };
        Ok(if tarball.path.is_some() {
            format!("subdirectory\t{}", serde_json::to_string(tarball)?)
        } else {
            match tarball.integrity.as_ref() {
                Some(integrity) => {
                    let policy = if tarball.revision.is_some() { "revision" } else { "direct" };
                    format!("pinned\t{policy}\t{integrity}\t{}", tarball.tarball)
                }
                None => format!("unpinned\t{}", tarball.tarball),
            }
        })
    }

    /// Read a tarball through the pnpmfile's custom fetcher, which may
    /// select different content for the same URL.
    async fn read_archive_by_custom_fetcher(
        &self,
        session: &CustomFetcherSession,
        result: &ResolveResult,
        package: (&str, &str),
        lockfile_dir: &Path,
    ) -> Result<ResolvedTarballMetadata, ResolveError> {
        let (package_url, package_id) = package;
        let download = self.ctx.tarball_download(
            package_url,
            package_id,
            (None, pnpm_tarball::IntegrityKind::Resource),
            None,
            None,
        );
        let pkg = match &result.package.name_ver {
            Some(name_ver) => serde_json::json!({
                "name": name_ver.name.to_string(), "version": name_ver.suffix.to_string(),
            }),
            None => serde_json::json!({}),
        };
        let opts = serde_json::json!({
            "pkg": pkg,
            "lockfileDir": lockfile_dir,
            "readManifest": true,
            "filesIndexFile": pnpm_store_dir::pick_store_index_key(
                None, false, package_id, !self.ctx.policy.ignore_scripts,
            ),
        });
        session
            .resolve_tarball_metadata::<Reporter>(
                download,
                &result.resolution,
                opts,
                &self.ctx.config,
            )
            .await
            .map_err(|error| Box::new(error) as ResolveError)
    }

    /// Read a tarball by fetching it into the store, and share the
    /// extraction with the install pass through the mem cache.
    pub(super) async fn read_archive(
        &self,
        tarball: &pnpm_lockfile::TarballResolution,
        package_url: &str,
        package_id: &str,
    ) -> Result<ResolvedTarballMetadata, ResolveError> {
        let revision_addressed = tarball.revision.is_some();
        // A pinned resolution names the archive before the fetch, so claim the
        // download now. A concurrent edge whose own resolution needs no read
        // would otherwise reach `maybe_kickoff_download` while this fetch is in
        // flight and spend a second request on the same archive, which a
        // revision's one-GET protocol does not allow.
        let claim = self.claim_download_until_settled(
            package_url,
            tarball.integrity.as_ref(),
            revision_addressed,
        );
        let fetch = FetchTarballForResolution {
            http_client: &self.ctx.fetching.http_client,
            store: self.ctx.store.resolution_store(),
            package: pnpm_tarball::TarballPackage {
                integrity_kind: self.read_integrity_kind(tarball),
                // A resolution that already pins a hash is only read here
                // for its manifest, and an unchecked archive would put
                // attacker content in charge of the dependency walk.
                integrity: tarball.integrity
                    .as_ref()
                    .and_then(pnpm_checkable_integrity::CheckableIntegrity::new),
                unpacked_size: None,
                file_count: None,
                url: package_url,
                id: package_id,
            },
            auth_headers: &self.ctx.fetching.auth_headers,
            retry_opts: self.ctx.fetching.retry_opts,
            tar_limits: self.ctx.fetching.tar_limits,
            manifest_subdir: tarball.path.as_deref(),
            revision_addressed,
        };
        let resolved = claim
            .settle(fetch.run::<SilentReporter>(Some(&self.ctx.mem_cache)).await)
            .map_err(|err| Box::new(err) as ResolveError)?;
        // The read published its extraction under the hash the resolution
        // below records, so the install pass finds it there instead of
        // downloading the archive a second time. Claiming that identity keeps
        // the prefetch path off it too; for an unpinned archive this is the
        // first point at which the hash that names it is known.
        self.claim_download(package_url, &resolved.integrity, revision_addressed);
        let resolution = self.record_archive_integrity(
            tarball,
            package_url,
            resolved.integrity,
            revision_addressed,
        );
        Ok::<_, ResolveError>(ResolvedTarballMetadata {
            resolution: LockfileResolution::Tarball(resolution),
            manifest: resolved.manifest.map(Arc::new),
        })
    }

    fn record_archive_integrity(
        &self,
        tarball: &pnpm_lockfile::TarballResolution,
        package_url: &str,
        integrity: ssri::Integrity,
        revision_addressed: bool,
    ) -> pnpm_lockfile::TarballResolution {
        let mut resolution = tarball.clone();
        if !is_git_hosted_tarball_url(&tarball.tarball) {
            resolution.integrity = Some(integrity);
        } else if tarball.integrity.is_none() {
            self.share_commit_addressed_archive(package_url, &integrity, revision_addressed);
        }
        resolution
    }
    /// What a read of `tarball` checks and yields. A hash the read learns
    /// names what the lockfile pins. A pinned hash may name either the
    /// resource or the tar of a lockfile that pins tars.
    fn read_integrity_kind(&self, tarball: &pnpm_lockfile::TarballResolution) -> IntegrityKind {
        let resolution = LockfileResolution::Tarball(tarball.clone());
        match resolution.integrity_target(self.ctx.config.lockfile_integrity_target) {
            IntegrityTarget::Tar
                if tarball.integrity.is_some() && tarball.revision.is_none() =>
            {
                IntegrityKind::ResourceOrTar
            }
            target => target.into(),
        }
    }

    pub(super) fn share_commit_addressed_archive(
        &self,
        url: &str,
        integrity: &ssri::Integrity,
        revision_addressed: bool,
    ) {
        alias_available_cache_entry(
            &self.ctx.mem_cache,
            &package_mem_cache_key(url, Some(integrity), revision_addressed),
            package_mem_cache_key(url, None, revision_addressed),
        );
    }
}

/// Which halves of a tarball resolution the resolver left for the
/// archive itself to supply.
#[derive(Clone, Copy)]
struct MissingTarballMetadata {
    integrity: bool,
    manifest: bool,
}

impl MissingTarballMetadata {
    /// Skip complete resolutions; commit-addressed archives need no new integrity.
    ///
    /// A custom resolution names no archive, so its manifest is only
    /// readable through the fetcher that claims it, and its integrity is that
    /// fetcher's to define rather than the archive's to yield.
    fn of(
        result: &ResolveResult,
        custom_fetchers: bool,
    ) -> Option<(Self, Option<&pnpm_lockfile::TarballResolution>)> {
        let LockfileResolution::Tarball(tarball) = &result.resolution else {
            let recoverable = custom_fetchers
                && matches!(result.resolution, LockfileResolution::Custom(_))
                && result.package.manifest.is_none();
            return recoverable.then_some((
                MissingTarballMetadata { integrity: false, manifest: true },
                None,
            ));
        };
        // git-hosted tarballs are anchored by their commit SHA, not an integrity. Detect
        // them by URL, NOT by the `git_hosted` flag: the flag is tamper-prone lockfile
        // input, so trusting it would let a forged `git_hosted: true` on an arbitrary URL
        // skip the integrity computation. A real git-hosted archive (codeload/gitlab/
        // bitbucket) always has a matching URL.
        let missing = MissingTarballMetadata {
            integrity: tarball.integrity.is_none()
                && !is_git_hosted_tarball_url(&tarball.tarball)
                && (!tarball.tarball.starts_with("file:")
                    || result.package.manifest.is_none()),
            manifest: result.package.manifest.is_none(),
        };
        (missing.integrity || missing.manifest).then_some((missing, Some(tarball)))
    }
}

fn is_missing_local_tarball(err: &ResolveError) -> bool {
    if let Some(tarball_err) = err.downcast_ref::<pnpm_tarball::TarballError>() {
        matches!(
            tarball_err,
            pnpm_tarball::TarballError::ReadLocalTarball { source, .. }
                if source.kind() == std::io::ErrorKind::NotFound,
        )
    } else {
        false
    }
}
