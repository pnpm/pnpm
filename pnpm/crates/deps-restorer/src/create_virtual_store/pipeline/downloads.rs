//! The cold half of the pipeline: downloading the snapshots the store
//! lacks, with the remote side-effects resolution alongside.

use super::{
    super::{
        CasIndexes,
        ConcurrentCheck,
        CreateVirtualStore,
        CreateVirtualStoreError,
        partition,
        run_checked,
    },
    ColdInputs,
};
use crate::{
    InstallPackageBySnapshot,
    create_virtual_store::{
        RemoteSideEffectsQuarantineBySnapshot,
        cold::{
            ColdBatch,
            ColdBatchState,
            run_cold_batch,
            unlink_fetch_failed_children,
        },
    },
    install_package_by_snapshot::runtime_platform_selector,
    shared_side_effects::{
        PreparedSharedSideEffects,
        ResolvedSharedSideEffects,
        resolve_prepared_side_effects,
    },
};
use futures_util::FutureExt;
use pnpm_lockfile::{
    PackageKey,
    PlatformSelector,
};
use pnpm_reporter::Reporter;
use std::collections::HashSet;

impl<'a> CreateVirtualStore<'a> {
    /// Snapshots that did not prefetch fall through to the tokio +
    /// download path. An optional snapshot whose fetch fails is dropped
    /// rather than aborting the install; the returned set holds those
    /// keys for the caller to fold into its [`crate::SkippedSnapshots`],
    /// so downstream walkers (`build_graph`, `link_bins`, hoist) treat
    /// the snapshot as absent. Under the hoisted linker no slot is
    /// written and each download's CAS index is the only output, folded
    /// into [`CasIndexes::by_pkg_id`]; the isolated linker's slot import
    /// has already happened by the time the download future returns.
    pub(super) async fn download_and_apply_side_effects<Reporter: self::Reporter>(
        &self,
        inputs: ColdInputs<'_, 'a>,
        (partition, indexes): (&mut partition::Partition<'a>, &mut CasIndexes),
        check: &mut Option<ConcurrentCheck<'_>>,
    ) -> Result<HashSet<PackageKey>, CreateVirtualStoreError> {
        let side_effects_ctx = self.side_effects_context(&inputs);
        if !crate::shared_side_effects::cold_shared_packages_have_known_requires_build(
            &partition.cold,
            inputs.links.shared_packages.as_ref(),
            &partition.requires_build_by_snapshot,
        ) {
            let fetch_failed =
                self.download_cold::<Reporter>(inputs, partition, indexes, check).await?;
            let apply = partition.apply_side_effects(side_effects_ctx, &indexes.shared_base);
            run_checked(check, apply.map(Ok)).await?;
            return Ok(fetch_failed);
        }
        let prepare = partition.prepare_side_effects(side_effects_ctx, &indexes.shared_base);
        let prepared = run_checked(check, prepare.map(Ok)).await?;
        let mut resolve_task =
            spawn_side_effects_resolution(prepared, &partition.side_effects.quarantine);
        let fetch_failed = self
            .download_cold::<Reporter>(inputs, partition, indexes, check)
            .await
            .inspect_err(|_| resolve_task.abort())?;
        let resolved = run_checked(check, (&mut resolve_task).map(joined_resolution))
            .await
            .inspect_err(|_| resolve_task.abort())?;
        let finish =
            partition.finish_side_effects(resolved, side_effects_ctx, &indexes.shared_base);
        run_checked(check, finish.map(Ok)).await?;
        Ok(fetch_failed)
    }

    fn side_effects_context<'i>(
        &'i self,
        inputs: &ColdInputs<'_, 'a>,
    ) -> partition::PartitionSideEffectsContext<'i> {
        partition::PartitionSideEffectsContext {
            config: self.ctx.config,
            wanted: inputs.wanted,
            allow_build_policy: self.ctx.allow_build_policy,
            store_index_writer: self.fetching.store_index_writer,
            importers: self.importers,
            supported_architectures: self.selection.supported_architectures,
        }
    }

    async fn download_cold<Reporter: self::Reporter>(
        &self,
        inputs: ColdInputs<'_, 'a>,
        partition: &mut partition::Partition<'a>,
        indexes: &mut CasIndexes,
        check: &mut Option<ConcurrentCheck<'_>>,
    ) -> Result<HashSet<PackageKey>, CreateVirtualStoreError> {
        let runtime_platform_selector =
            runtime_platform_selector(self.selection.supported_architectures);
        let installer = self.cold_installer(&inputs, &runtime_platform_selector);
        run_checked(
            check,
            Box::pin(self.fetch_tool_variants::<Reporter>(&installer, inputs.wanted)),
        )
        .await?;
        let mut fetch_failed = HashSet::new();
        let mut cold_cas_paths = Vec::new();
        run_cold_batch::<Reporter>(
            ColdBatch {
                cold: &partition.cold,
                installer,
                reuse: self.slot_reuse(inputs.wanted.packages, inputs.links),
                slot_builds: inputs.slot_builds,
                removed_aliases_by_key: &inputs.links.removed_aliases_by_key,
                link_template: &inputs.links.template,
                shared_packages: inputs.links.shared_packages.as_ref(),
            },
            &mut ColdBatchState {
                fetch_failed: &mut fetch_failed,
                package_manifests: &mut partition.package_manifests,
                package_bins: &mut partition.package_bins,
                requires_build_by_snapshot: &mut partition.requires_build_by_snapshot,
                shared_base_cas_paths: &mut indexes.shared_base,
            },
            &mut cold_cas_paths,
            check,
        )
        .await?;
        indexes.add_cold(cold_cas_paths);
        unlink_fetch_failed_children(self.ctx, inputs.wanted.snapshots, &fetch_failed)?;
        Ok(fetch_failed)
    }

    pub(super) fn fetches_only_foreign_tools(&self) -> bool {
        self.ctx.config.virtual_store_only
            && self.selection.supported_architectures.is_some_and(|supported| {
                supported.policy().is_some_and(|policy| policy.fetch.is_some())
                    && !supported
                        .host_platforms()
                        .iter()
                        .map(pnpm_config::Config::platform_selector)
                        .any(|target| {
                            target == crate::install_package_by_snapshot::host_platform_selector()
                        })
            })
    }

    async fn fetch_tool_variants<Reporter: self::Reporter>(
        &self,
        installer: &InstallPackageBySnapshot<'_>,
        wanted: super::super::WantedEntries<'_>,
    ) -> Result<(), CreateVirtualStoreError> {
        let Some(supported) = self.selection.supported_architectures else { return Ok(()) };
        let targets: Vec<_> = supported
            .host_platforms()
            .iter()
            .map(pnpm_config::Config::platform_selector)
            .collect();
        let materialized =
            (!self.fetches_only_foreign_tools()).then_some(installer.runtime_platform_selector);
        let foreign: Vec<_> = targets
            .iter()
            .filter(|target| Some(*target) != materialized)
            .collect();
        if foreign.is_empty() {
            return Ok(());
        }
        let [kept, host_skipped] =
            tool_variant_downloads(wanted, self.selection.skipped, (materialized, &foreign));
        let kept = futures_util::future::try_join_all(
            kept.into_iter()
                .map(|(key, binary)| installer.fetch_binary::<Reporter>(binary, key)),
        );
        let host_skipped = fetch_host_skipped_variants::<Reporter>(installer, host_skipped);
        futures_util::future::try_join(kept, host_skipped).await
            .map_err(CreateVirtualStoreError::InstallPackageBySnapshot)?;
        Ok(())
    }

    // Defer slot links to the cold link thread, outside the cooperative download tasks.
    fn cold_installer<'i>(
        &'i self,
        inputs: &'i ColdInputs<'_, 'a>,
        runtime_platform_selector: &'i PlatformSelector,
    ) -> InstallPackageBySnapshot<'i> {
        InstallPackageBySnapshot {
            fetching: crate::SnapshotFetchContext {
                http_client: self.fetching.http_client,
                store_index: inputs.store.index,
                store_index_writer: Some(self.fetching.store_index_writer),
                prefetched_cas_paths: Some(&inputs.prefetched.cas_paths),
                tarball_mem_cache: self.fetching.tarball_mem_cache,
                progress_reported: Some(self.fetching.progress_reported),
                verified_files_cache: inputs.store.verified_files_cache,
                custom_fetcher_session: self.fetching.custom_fetcher_session,
            },
            ctx: self.ctx,

            skipped: self.selection.skipped,
            include_optional_dependencies: self.selection.include_optional,
            runtime_platform_selector,

            // The slot link is deferred to the link thread of
            // `run_cold_batch` so it doesn't block this cooperative
            // task.
            defer_link: true,
            #[cfg(test)]
            link_concurrency_probe: self.link_concurrency_probe,
        }
    }
}

/// Fetch the archives of tools the install skips because the host cannot
/// install them, reporting each failure instead of failing the install.
async fn fetch_host_skipped_variants<Reporter: self::Reporter>(
    installer: &InstallPackageBySnapshot<'_>,
    downloads: Vec<ToolDownload<'_>>,
) -> Result<(), crate::InstallPackageBySnapshotError> {
    let prefix = installer.ctx.requester;
    let fetches = downloads
        .into_iter()
        .map(|(key, binary)| async move {
            if let Err(error) = installer.fetch_binary::<Reporter>(binary, key).await {
                super::super::cold::report_optional_fetch_failure::<Reporter>(key, &error, prefix);
            }
        });
    futures_util::future::join_all(fetches).await;
    Ok(())
}

/// A tool archive to fetch, with the tool it belongs to.
type ToolDownload<'w> = (&'w PackageKey, &'w pnpm_lockfile::BinaryResolution);

/// The foreign archives of the registry tools in `wanted`: those of the tools
/// the install keeps, then those of the tools it skips because the host
/// cannot install them. A tool the host cannot install still has archives for
/// the platforms `supportedArchitectures` lists, and failing to fetch them
/// leaves it out, as the install already does.
fn tool_variant_downloads<'w>(
    wanted: super::super::WantedEntries<'w>,
    skipped: &crate::SkippedSnapshots,
    (materialized, foreign): (Option<&PlatformSelector>, &[&PlatformSelector]),
) -> [Vec<ToolDownload<'w>>; 2] {
    let mut kept = Vec::new();
    let mut host_skipped = Vec::new();
    for key in wanted.snapshots
        .keys()
        .filter(|key| key.suffix.registry_tool().is_some())
    {
        let Some(install) = tool_install(skipped, key) else { continue };
        let Some(metadata) = wanted.packages.get(&key.without_peer()) else { continue };
        let pnpm_lockfile::LockfileResolution::Variations(variants) = &metadata.resolution else {
            continue;
        };
        let downloads = match install {
            ToolInstall::Kept => &mut kept,
            ToolInstall::HostSkipped => &mut host_skipped,
        };
        downloads.extend(
            foreign_binaries(variants, materialized, foreign)
                .into_iter()
                .map(|binary| (key, binary)),
        );
    }
    [kept, host_skipped]
}

/// What the install does with a registry tool whose foreign archives it
/// fetches.
enum ToolInstall {
    Kept,
    /// Skipped because the host cannot install it.
    HostSkipped,
}

/// What the install does with the tool `key`, or `None` when it skips the
/// tool for another reason, such as `--no-optional`, and fetches none of its
/// archives.
fn tool_install(skipped: &crate::SkippedSnapshots, key: &PackageKey) -> Option<ToolInstall> {
    if !skipped.contains(key) {
        return Some(ToolInstall::Kept);
    }
    (skipped.contains_installability(key) && !skipped.contains_optional_excluded(key)).then_some(
        ToolInstall::HostSkipped,
    )
}

fn foreign_binaries<'a>(
    variants: &'a pnpm_lockfile::VariationsResolution,
    host: Option<&PlatformSelector>,
    targets: &[&PlatformSelector],
) -> Vec<&'a pnpm_lockfile::BinaryResolution> {
    let host =
        host.and_then(|host| pnpm_lockfile::select_platform_variant(&variants.variants, host));
    let mut binaries = Vec::new();
    for target in targets {
        let Some(variant) = pnpm_lockfile::select_platform_variant(&variants.variants, target)
        else {
            continue;
        };
        if host == Some(variant) {
            continue;
        }
        if let pnpm_lockfile::LockfileResolution::Binary(binary) = &variant.resolution
            && !binaries.contains(&binary)
        {
            binaries.push(binary);
        }
    }
    binaries
}

/// The resolution task is never cancelled, so a join error is its panic.
#[expect(
    clippy::unnecessary_wraps,
    reason = "maps the resolution task into the `Result` future `run_checked` takes"
)]
fn joined_resolution(
    joined: Result<Option<ResolvedSharedSideEffects>, tokio::task::JoinError>,
) -> Result<Option<ResolvedSharedSideEffects>, CreateVirtualStoreError> {
    Ok(joined.unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic())))
}

/// Spawned rather than joined with the downloads: the cold drain blocks
/// its task while the link thread runs (see `run_cold_batch`), so a
/// sibling future in that task would only run once the downloads end.
fn spawn_side_effects_resolution(
    prepared: Option<PreparedSharedSideEffects>,
    quarantine: &RemoteSideEffectsQuarantineBySnapshot,
) -> tokio::task::JoinHandle<Option<ResolvedSharedSideEffects>> {
    let quarantine = quarantine.clone();
    tokio::spawn(async move { resolve_prepared_side_effects(prepared, &quarantine).await })
}
