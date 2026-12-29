use super::{
    InstallWithFreshLockfileResult,
    errors::InstallWithFreshLockfileError,
    seed_policy::UpdateSeedPolicy,
};
use crate::{
    HoistedDependencies,
    SkippedSnapshots,
};
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    SymlinkedLockfile,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    Reporter,
    Stage,
    StageLog,
};
use pnpm_resolving_resolver_base::ResolutionVerifier;
use std::{
    collections::{
        BTreeMap,
        HashSet,
    },
    path::Path,
    sync::Arc,
};

pub(super) async fn verify_repair_if_filtered<Reporter: pnpm_reporter::Reporter>(
    filtered_repair: Option<(&super::FreshInputs<'_>, &pnpm_catalogs_types::Catalogs)>,
    built_lockfile: &Lockfile,
    exotic_subdeps: pnpm_lockfile_verification::ExoticSubdepsPolicy,
    hook: Option<&dyn pnpm_hooks::PnpmfileHooks>,
) -> Result<(), InstallWithFreshLockfileError> {
    let Some((install, catalogs)) = filtered_repair else {
        return Ok(());
    };
    let (config, http_client) = (install.drivers.config, install.drivers.http_client);
    let overrides_root_dir = install.manifests.overrides_root_dir;
    let containment_root =
        overrides_root_dir.or(config.workspace_dir.as_deref()).unwrap_or(&config.dir);
    let base_policy = pnpm_deps_restorer::local_resolution_policy_for_workspace_with_catalogs(
        config,
        Some(catalogs),
        (overrides_root_dir, containment_root, config.lockfile_dir_for(&config.dir)),
        hook.is_some(),
    );
    let local_policy = pnpm_deps_restorer::enrich_local_policy_for_install(
        base_policy,
        built_lockfile,
        pnpm_deps_restorer::LocalPolicyEnrichDrivers {
            config: Some(config),
            http_client: Some(http_client),
            hook,
        },
    )
    .await
    .map_err(InstallWithFreshLockfileError::from)?;
    verify_merged_repair::<Reporter>(
        built_lockfile,
        install.resolution_verifiers,
        (exotic_subdeps, Some(local_policy)),
    )
    .await
}
/// The repair copy `pnpm install --fix-lockfile` resolves against, which
/// drops what the repair is meant to rebuild.
pub(super) fn fix_lockfile_copy(
    update_seed_policy: &UpdateSeedPolicy,
    wanted_lockfile: Option<&Lockfile>,
) -> Option<Lockfile> {
    if !matches!(update_seed_policy, UpdateSeedPolicy::FixLockfile) {
        return None;
    }
    wanted_lockfile
        .cloned()
        .map(|mut lockfile| {
            lockfile.prepare_for_fix();
            lockfile
        })
}
/// The resolved lockfile for materialization and virtual-store state,
/// whether or not written to `pnpm-lock.yaml`, and whether a verification
/// may be recorded against the on-disk wanted lockfile.
pub(super) struct PersistedLockfile {
    pub(super) lockfile: Option<Lockfile>,
    pub(super) saved_lockfile: crate::SavedLockfileRecord,
}
/// Save `pnpm-lock.yaml` after the build phase succeeds, so a partial install
/// can't leave a lockfile pointing at slots that never landed on disk.
/// `hooked` is `None` when the install saves no lockfile.
pub(super) fn persist_fresh_lockfile(
    built_lockfile: Lockfile,
    hooked: Option<&HookedLockfile>,
    config: &Config,
    lockfile_dir: &Path,
) -> Result<PersistedLockfile, InstallWithFreshLockfileError> {
    let Some(hooked) = hooked else {
        // Nothing was persisted to the wanted lockfile on disk, so there is no
        // `pnpm-lock.yaml` whose verification a later install could key off.
        return Ok(PersistedLockfile {
            lockfile: Some(built_lockfile),
            saved_lockfile: crate::SavedLockfileRecord::Unrecordable,
        });
    };
    let target = lockfile_dir.join(config.wanted_lockfile_name());
    let saved_lockfile = hooked.save(&built_lockfile, &target, config.symlinked_lockfile())?;
    Ok(PersistedLockfile { lockfile: Some(built_lockfile), saved_lockfile })
}
/// Importers whose linked workspace dependency declares
/// `peerDependencies`.
///
/// The lockfile walk that renders the report reads a linked project's
/// manifest and checks its peers against the *consuming* importer's
/// dependencies. Peer resolution has no counterpart for that check, a
/// `link:` node's own peers are the linked importer's business, so
/// these importers never reach
/// `peer_dependency_issues_by_importer` and have to join the report's
/// candidate set on their own. Only the direct consumer is needed: it
/// is the importer whose dependencies the check compares against.
///
/// Answered from the manifests the install already parsed, so a
/// workspace whose projects declare no peers costs one pass over the
/// declared dependencies and no I/O. Over-approximates, a
/// `workspace:` dependency the lockfile records as an injected
/// directory rather than a link still counts, as does a target this
/// cannot name, which only widens the walk.
pub(super) fn importers_consuming_linked_peers(
    importer_manifests: &BTreeMap<String, &PackageManifest>,
    lockfile_dir: &Path,
) -> HashSet<String> {
    fn project_name(manifest: &PackageManifest) -> Option<&str> {
        manifest.value().get("name")?.as_str()
    }
    let scan = LinkedPeerScan {
        importer_manifests,
        lockfile_dir,
        peer_declaring_ids: importer_manifests
            .iter()
            .filter(|(_, manifest)| manifest_declares_peers(manifest))
            .map(|(importer_id, _)| importer_id.as_str())
            .collect(),
        peer_declaring_names: importer_manifests
            .values()
            .filter(|manifest| manifest_declares_peers(manifest))
            .filter_map(|manifest| project_name(manifest))
            .collect(),
        project_names: importer_manifests
            .values()
            .filter_map(|manifest| project_name(manifest))
            .collect(),
    };

    let mut consumers = HashSet::new();
    for (importer_id, manifest) in importer_manifests {
        let importer_dir = lockfile_dir.join(importer_id);
        let groups = [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional];
        let consumes = manifest
            .dependencies(groups)
            .any(|(entry_key, bare_specifier)| {
                linked_target_may_declare_peers(&scan, &importer_dir, entry_key, bare_specifier)
            });
        if consumes {
            consumers.insert(importer_id.clone());
        }
    }
    consumers
}
/// The workspace projects a link target is matched against.
pub(super) struct LinkedPeerScan<'a> {
    importer_manifests: &'a BTreeMap<String, &'a PackageManifest>,
    lockfile_dir: &'a Path,
    peer_declaring_ids: HashSet<&'a str>,
    peer_declaring_names: HashSet<&'a str>,
    project_names: HashSet<&'a str>,
}
/// Whether one declared dependency links to a project that may declare peers.
///
/// A target whose peers are unknown here counts. The walk reads such a
/// manifest when it resolves inside the lockfile directory and skips one that
/// escapes; symlinks decide which, so both count.
pub(super) fn linked_target_may_declare_peers(
    scan: &LinkedPeerScan<'_>,
    importer_dir: &Path,
    entry_key: &str,
    bare_specifier: &str,
) -> bool {
    if let Some(spec) = pnpm_workspace_spec::WorkspaceSpec::parse(bare_specifier) {
        // `workspace:<name>@<range>` names the project it links
        // to; the bare form takes that name from the entry key.
        // The range picks among the projects sharing that name,
        // so any one of them declaring a peer counts, reaching
        // for the picked version would duplicate
        // `resolve_workspace_range` to narrow an answer that is
        // only ever "walk this importer too".
        let linked_name = spec.alias.as_deref().unwrap_or(entry_key);
        return scan.peer_declaring_names.contains(linked_name)
            || !scan.project_names.contains(linked_name);
    }
    // Only `file:` reads the name: it resolves to a package
    // when that names a tarball, and only its directory form
    // becomes the `link:` entry the walk inspects. A `link:`
    // is a directory whatever it is called.
    let Some(relative) = bare_specifier
        .strip_prefix("link:")
        .or_else(|| {
            bare_specifier
                .strip_prefix("file:")
                .filter(|_| !pnpm_local_spec::is_tarball_filename(bare_specifier))
        })
    else {
        return false;
    };
    let linked_id =
        pnpm_workspace::importer_id_from_root_dir(scan.lockfile_dir, &importer_dir.join(relative));
    scan.peer_declaring_ids.contains(linked_id.as_str())
        || !scan.importer_manifests.contains_key(&linked_id)
}
pub(super) struct LockfileOnlyOptions<'a> {
    pub write:
        crate::install_with_fresh_lockfile::resolution_inputs::LockfilePersistenceOptions<'a>,
    pub(super) built_lockfile: Lockfile,
    pub(super) unused_patch_prune: Option<crate::patch::UnusedPatchPrune>,
    pub(super) peer_issue_importer_ids: HashSet<String>,
    pub(super) requester: &'a str,
    pub(super) store_index_writer: Arc<pnpm_store_dir::StoreIndexWriter>,
    pub(super) writer_task: tokio::task::JoinHandle<Result<(), pnpm_store_dir::StoreIndexError>>,
}
pub(super) async fn verify_merged_repair<Reporter: self::Reporter>(
    lockfile: &Lockfile,
    resolution_verifiers: &[Arc<dyn ResolutionVerifier>],
    (exotic_subdeps, local_policy): (
        pnpm_lockfile_verification::ExoticSubdepsPolicy,
        Option<pnpm_lockfile_verification::LocalResolutionPolicy>,
    ),
) -> Result<(), InstallWithFreshLockfileError> {
    pnpm_lockfile_verification::verify_lockfile_resolutions::<Reporter>(
        lockfile,
        resolution_verifiers,
        &pnpm_lockfile_verification::VerifyLockfileResolutionsOptions {
            exotic_subdeps,
            local_policy,
            ..Default::default()
        },
    )
    .await
    .map_err(InstallWithFreshLockfileError::LockfileVerification)
}
/// Tail of the `--lockfile-only` path: persist the freshly-built
/// lockfile, close the store-index writer, and report the install done.
///
/// `--dry-run` builds the would-be lockfile so the caller can diff it,
/// but never persists it. A plain `--lockfile-only` writes it (unless
/// `lockfile: false`). Nothing was materialized, so no build phase ran
/// and nothing was ignored, deferred, or skipped.
pub(super) async fn finish_lockfile_only<Reporter: self::Reporter>(
    opts: LockfileOnlyOptions<'_>,
) -> Result<InstallWithFreshLockfileResult, InstallWithFreshLockfileError> {
    let writes_files =
        !opts.write.dry_run && opts.write.save && opts.write.check_sink.is_none();
    let (wanted_lockfile, saved_lockfile) = if opts.write.dry_run || !opts.write.save {
        (Some(opts.built_lockfile), crate::SavedLockfileRecord::Unrecordable)
    } else if opts.write.config.lockfile {
        let saved_lockfile =
            save_or_capture_wanted_lockfile(&opts.built_lockfile, opts.write).await?;
        (Some(opts.built_lockfile), saved_lockfile)
    } else {
        (None, crate::SavedLockfileRecord::Unrecordable)
    };
    if writes_files && let Some(prune) = opts.unused_patch_prune {
        prune.run::<Reporter>().map_err(InstallWithFreshLockfileError::PruneUnusedPatches)?;
    }

    // Close the writer cleanly even though no rows were written,
    // mirroring the materializing path: drop closes the channel, the
    // caller awaits the returned task after its own tail writes.
    drop(opts.store_index_writer);

    Reporter::emit(&LogEvent::Stage(StageLog {
        level: LogLevel::Debug,
        prefix: opts.requester.to_string(),
        stage: Stage::ImportingDone,
    }));
    Ok(InstallWithFreshLockfileResult {
        hoisted: pnpm_deps_restorer::InstalledHoistedState {
            dependencies: HoistedDependencies::new(),
            locations: BTreeMap::new(),
            injected_deps: BTreeMap::new(),
        },

        peer_issues: crate::ResolvedPeerIssues {
            importer_ids: opts.peer_issue_importer_ids,
            strict_failure: None,
        },
        wanted_lockfile,
        saved_lockfile,
        ignored_builds: Vec::new(),
        deferred_builds: Vec::new(),
        skipped: SkippedSnapshots::new(),
        store_index_teardown: opts.writer_task,
    })
}
/// Save the wanted lockfile, or hand it to the check sink when one is set.
async fn save_or_capture_wanted_lockfile(
    built_lockfile: &Lockfile,
    write: super::resolution_inputs::LockfilePersistenceOptions<'_>,
) -> Result<crate::SavedLockfileRecord, InstallWithFreshLockfileError> {
    let target = write.dir.join(write.config.wanted_lockfile_name());
    let Some(sink) = write.check_sink else {
        return save_wanted_lockfile(
            built_lockfile,
            &target,
            write.config.symlinked_lockfile(),
            write.hook,
            write.log,
        )
        .await;
    };
    capture_wanted_lockfile(built_lockfile, &target, (write.hook, write.log), sink).await?;
    Ok(crate::SavedLockfileRecord::Unrecordable)
}

pub(super) async fn save_wanted_lockfile(
    built_lockfile: &Lockfile,
    target: &Path,
    symlinked: SymlinkedLockfile<'_>,
    hook: Option<&Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    log: Option<pnpm_hooks::HookLogFn>,
) -> Result<crate::SavedLockfileRecord, InstallWithFreshLockfileError> {
    after_all_resolved(built_lockfile, hook, log).await?.save(built_lockfile, target, symlinked)
}

/// Hand the sink the text [`save_wanted_lockfile`] would have written.
async fn capture_wanted_lockfile(
    built_lockfile: &Lockfile,
    target: &Path,
    (hook, log): (Option<&Arc<dyn pnpm_hooks::PnpmfileHooks>>, Option<pnpm_hooks::HookLogFn>),
    sink: &crate::LockfileCheckSink,
) -> Result<(), InstallWithFreshLockfileError> {
    let text = after_all_resolved(built_lockfile, hook, log).await?
        .render_for_path(built_lockfile, target)
        .map_err(InstallWithFreshLockfileError::SaveWantedLockfile)?;
    *sink.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(text);
    Ok(())
}

/// The wanted lockfile once the pnpmfile's `afterAllResolved` hook has seen it.
pub(super) enum HookedLockfile {
    /// The pnpmfile has no `afterAllResolved` hook, so the typed lockfile
    /// stands as built.
    Unchanged,
    Replaced(serde_json::Value),
}

impl HookedLockfile {
    fn save(
        &self,
        built_lockfile: &Lockfile,
        target: &Path,
        symlinked: SymlinkedLockfile<'_>,
    ) -> Result<crate::SavedLockfileRecord, InstallWithFreshLockfileError> {
        match self {
            Self::Unchanged => built_lockfile
                .save_to_path_with_metadata(target, symlinked)
                .map(|metadata| crate::SavedLockfileRecord::of_saved_file(target, metadata)),
            Self::Replaced(value) => pnpm_lockfile::render_hook_lockfile(value)
                .and_then(|text| pnpm_lockfile::save_text_to_path(text, target, symlinked))
                .map(|()| crate::SavedLockfileRecord::Unrecordable),
        }
        .map_err(InstallWithFreshLockfileError::SaveWantedLockfile)
    }

    /// The text [`save_wanted_lockfile`] would write: the lockfile in the
    /// format its version names, through the same writer.
    fn render_for_path(
        &self,
        built_lockfile: &Lockfile,
        target: &Path,
    ) -> Result<String, pnpm_lockfile::SaveLockfileError> {
        let text = match self {
            Self::Unchanged => built_lockfile.to_yaml_string()?,
            Self::Replaced(value) => pnpm_lockfile::render_hook_lockfile(value)?,
        };
        pnpm_lockfile::render_text_for_path(text, target)
    }
}

pub(super) async fn after_all_resolved(
    built_lockfile: &Lockfile,
    hook: Option<&Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    log: Option<pnpm_hooks::HookLogFn>,
) -> Result<HookedLockfile, InstallWithFreshLockfileError> {
    let Some(hook) = hook else { return Ok(HookedLockfile::Unchanged) };
    if !hook.has_after_all_resolved().await.map_err(map_after_all_resolved_error)? {
        return Ok(HookedLockfile::Unchanged);
    }

    let value = serde_json::to_value(built_lockfile)
        .map_err(InstallWithFreshLockfileError::AfterAllResolvedSerialize)?;
    let ctx = pnpm_hooks::HookContext {
        log: log.unwrap_or_else(|| pnpm_hooks::HookContext::silent().log),
        dir: None,
    };
    let result = hook.after_all_resolved(value, ctx).await.map_err(map_after_all_resolved_error)?;

    // `Null` means the pnpmfile has no `afterAllResolved` hook.
    Ok(if result.is_null() { HookedLockfile::Unchanged } else { HookedLockfile::Replaced(result) })
}

fn map_after_all_resolved_error(err: pnpm_hooks::HookError) -> InstallWithFreshLockfileError {
    match err {
        pnpm_hooks::HookError::BadAfterAllResolvedReturn { .. } => {
            InstallWithFreshLockfileError::BadAfterAllResolvedReturn(err)
        }
        other => InstallWithFreshLockfileError::AfterAllResolvedHook(other),
    }
}

fn manifest_declares_peers(manifest: &PackageManifest) -> bool {
    manifest
        .value()
        .get("peerDependencies")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|peers| !peers.is_empty())
}

#[cfg(test)]
mod tests;
