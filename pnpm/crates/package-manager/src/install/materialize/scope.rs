use super::super::{
    InstallError,
    errors::map_frozen_lockfile_error,
    verify_lockfile_eagerly,
};
use crate::RebuildOptions;
use pnpm_lockfile::Lockfile;
use pnpm_lockfile_verification::{
    ExoticSubdepsPolicy,
    record_lockfile_verified_by_content,
};
use pnpm_package_manifest::PackageManifest;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};
use pnpm_resolving_resolver_base::ResolutionVerifier;
use std::{
    collections::{
        BTreeMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// See [`pnpm_deps_restorer::PriorMaterialization::present_builds`]. A
/// moved `allowBuilds` is read from the previous `.modules.yaml`, and is
/// never one on a first install.
pub(super) fn present_builds_since(
    modules: &super::MaterializationModules<'_>,
    config: &pnpm_config::Config,
) -> pnpm_deps_restorer::PresentBuilds {
    let allow_builds_moved = modules.modules_manifest.is_some_and(|manifest| {
        super::super::modules_state::has_newly_allowed_ignored_builds(manifest, config)
            || super::super::modules_state::recorded_allow_builds_differ(manifest, config)
    });
    // An install that runs no builds keeps a build it could not replace;
    // the state it records leaves the change to the next one.
    if modules.prior_changes.side_effects_cache_key_changed && !config.ignore_scripts {
        pnpm_deps_restorer::PresentBuilds::Replaced
    } else if allow_builds_moved {
        pnpm_deps_restorer::PresentBuilds::Rebuilt
    } else {
        pnpm_deps_restorer::PresentBuilds::Kept
    }
}
/// The snapshots the previous install's `.modules.yaml` recorded as
/// skipped, an optional dependency this host cannot use among them. Empty
/// on a first install. A lockfile entry says what an install resolved, not
/// what it put on disk, so this is what separates the two for the previous
/// install the way [`pnpm_deps_restorer::SkippedSnapshots`] does for this one.
pub(super) fn previously_skipped(
    modules_manifest: Option<&pnpm_modules_yaml::ModulesLayout>,
) -> pnpm_deps_restorer::SkippedSnapshots {
    modules_manifest.map_or_else(pnpm_deps_restorer::SkippedSnapshots::default, |modules| {
        pnpm_deps_restorer::SkippedSnapshots::from_strings(&modules.skipped)
    })
}
/// The `name@version` keys the previous install's `.modules.yaml` recorded
/// as not built, its `ignoredBuilds` and `pendingBuilds`. Empty on a first
/// install.
pub(super) fn prior_unbuilt_builds(
    modules_manifest: Option<&pnpm_modules_yaml::ModulesLayout>,
) -> pnpm_deps_restorer::UnbuiltBuilds {
    let mut unbuilt = pnpm_deps_restorer::UnbuiltBuilds::new();
    if let Some(modules) = modules_manifest {
        unbuilt.extend(modules.pending_builds.iter().cloned());
        unbuilt.extend(
            modules.ignored_builds
                .iter()
                .flatten()
                .map(pnpm_modules_yaml::DepPath::as_str)
                .map(str::to_string),
        );
    }
    unbuilt
}
/// The project manifests whose importer the frozen install anchors on.
pub(super) fn anchored_project_manifests<'a>(
    project_manifests: &[(PathBuf, &'a PackageManifest)],
    workspace_root: &Path,
    project_anchor_ids: &HashSet<String>,
) -> Vec<(PathBuf, &'a PackageManifest)> {
    project_manifests
        .iter()
        .filter(|(project_dir, _)| {
            project_anchor_ids.contains(&pnpm_workspace::importer_id_from_root_dir(
                workspace_root,
                project_dir,
            ))
        })
        .cloned()
        .collect()
}
pub(super) fn importer_manifests_by_id<'a>(
    project_manifests: &[(PathBuf, &'a PackageManifest)],
    workspace_root: &Path,
) -> BTreeMap<String, &'a PackageManifest> {
    project_manifests
        .iter()
        .map(|(project_dir, manifest)| {
            (pnpm_workspace::importer_id_from_root_dir(workspace_root, project_dir), *manifest)
        })
        .collect()
}
pub(super) fn lockfile_specifier_manifests_by_id(
    project_manifests: Vec<(PathBuf, PackageManifest)>,
    workspace_root: &Path,
) -> BTreeMap<String, PackageManifest> {
    project_manifests
        .into_iter()
        .map(|(project_dir, manifest)| {
            (pnpm_workspace::importer_id_from_root_dir(workspace_root, &project_dir), manifest)
        })
        .collect()
}
// Persist the freshly resolved lockfile by content hash; the next install
// refreshes the per-path stat shortcut from its read-time `LockfileStat`.
pub(super) fn record_fresh_lockfile_verified(
    result: &crate::InstallWithFreshLockfileResult,
    cache_dir: &Path,
    resolution_verifiers: &[Arc<dyn ResolutionVerifier>],
    exotic_subdeps: &ExoticSubdepsPolicy,
) {
    let Some(lockfile) = result.wanted_lockfile.as_ref() else { return };
    match &result.saved_lockfile {
        crate::SavedLockfileRecord::Unrecordable => {}
        crate::SavedLockfileRecord::ByContent => record_lockfile_verified_by_content(
            Some(cache_dir),
            lockfile,
            resolution_verifiers,
            exotic_subdeps,
        ),
        crate::SavedLockfileRecord::AtPath { path, stat } => {
            pnpm_lockfile_verification::record_lockfile_verified_with_stat(
                Some(cache_dir),
                path,
                stat.clone(),
                lockfile,
                resolution_verifiers,
                exotic_subdeps,
            );
        }
    }
}
/// Only a lockfile saved as resolved, which no `afterAllResolved` hook
/// rewrote, is the output the next deduplicating resolution reproduces.
pub(super) fn record_auto_dedupe_baseline(
    result: &crate::InstallWithFreshLockfileResult,
    baseline: Option<&super::super::auto_dedupe_baseline::AutoDedupeBaseline>,
) {
    if result.saved_lockfile.is_recordable()
        && let Some(baseline) = baseline
        && let Some(lockfile) = result.wanted_lockfile.as_ref()
    {
        baseline.record(lockfile);
    }
}
/// A filtered install verifies the whole lockfile up front. Pass the
/// completed verdict to the fetch phase so it can commit the verifiers'
/// evidence after a successful fetch without running them twice.
pub(super) async fn settle_frozen_verification<'install, Reporter: self::Reporter>(
    requested_importer_ids: Option<&HashSet<String>>,
    verification_override: Option<crate::LockfileVerificationOverride<'install>>,
    lockfile: &Lockfile,
    resolution_verifiers: &[Arc<dyn ResolutionVerifier>],
    policies: (ExoticSubdepsPolicy, pnpm_lockfile_verification::LocalResolutionPolicy),
    paths: (Option<pnpm_lockfile_verification::LockfileCacheSource<'_>>, &Path),
) -> Result<Option<crate::LockfileVerificationOverride<'install>>, InstallError> {
    if requested_importer_ids.is_none() {
        return Ok(verification_override);
    }
    match verification_override {
        Some(verification_override) => {
            verification_override.await.map_err(map_frozen_lockfile_error)?;
        }
        None => {
            verify_lockfile_eagerly::<Reporter>(lockfile, resolution_verifiers, policies, paths)
                .await?;
        }
    }
    Ok(Some(Box::pin(std::future::ready(Ok(())))))
}
/// The importers whose own project manifests the frozen install anchors on.
pub(super) fn frozen_project_anchor_ids(
    requested_importer_ids: Option<&HashSet<String>>,
    real_importer_ids: &HashSet<String>,
    materialization: &crate::MaterializationClosure,
) -> HashSet<String> {
    match requested_importer_ids {
        Some(_) => materialization.importer_ids.clone(),
        None => real_importer_ids.clone(),
    }
}
/// The importers a frozen install materializes first. Manifest-independent
/// installs use the entire lockfile. See [`crate::selected_materialization_ids`]
/// for `hoisted_prior`.
pub(in crate::install) fn initial_materialization_ids(
    lockfile: &Lockfile,
    requested_importer_ids: Option<&HashSet<String>>,
    real_importer_ids: Option<&HashSet<String>>,
    hoisted_prior: Option<&Lockfile>,
) -> HashSet<String> {
    match requested_importer_ids {
        Some(selected) => crate::selected_materialization_ids(
            lockfile,
            selected,
            real_importer_ids,
            hoisted_prior,
        ),
        _ => lockfile.importers
            .keys()
            .cloned()
            .collect(),
    }
}
/// The headless installer announces itself whenever it is entered (also
/// on a cold `node_modules` and on subset (`--filter`) installs) not only
/// when nothing needs to be materialized.
///
/// `importing_only` uses the `ignorePackageManifest` wording instead;
/// `pnpm fetch` is the one caller combining `ignore_manifest_check` with a
/// non-full install, and the flag alone can't identify it because `install
/// --ignore-manifest-check` is a user-facing way to skip the frozen freshness
/// gate on a full install. An empty lockfile and an explicit `pnpm rebuild`
/// (not an install) both stay silent.
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "the prefix is copied only when the install announces itself, and the caller borrows it"
    )
)]
pub(super) fn announce_headless_install<Reporter: self::Reporter>(
    lockfile: &Lockfile,
    rebuild: Option<&RebuildOptions>,
    importing_only: bool,
    prefix: &str,
) {
    if rebuild.is_some() || lockfile.is_empty() {
        return;
    }
    let message = if importing_only {
        "Importing packages to virtual store"
    } else {
        "Lockfile is up to date, resolution step is skipped"
    };
    Reporter::emit(&LogEvent::Pnpm(PnpmLog {
        level: LogLevel::Info,
        message: message.to_string(),
        prefix: prefix.to_string(),
    }));
}
