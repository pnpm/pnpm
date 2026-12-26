use std::{
    collections::HashSet,
    path::Path,
};

use super::{
    super::{
        InstallError,
        errors::map_frozen_lockfile_error,
    },
    settled::Settled,
};

async fn detect_host(
    settled: &Settled<'_, '_>,
    lockfile: &pnpm_lockfile::Lockfile,
) -> Option<pnpm_deps_restorer::InstallabilityHost> {
    let needs_check = !settled.install.context.config.installs_incompatible_packages()
        && match (lockfile.snapshots.as_ref(), lockfile.packages.as_ref()) {
            (Some(snaps), Some(pkgs)) if !snaps.is_empty() => {
                pnpm_deps_restorer::any_installability_constraint(snaps, pkgs)
            }
            _ => false,
        };
    pnpm_deps_restorer::materialization_plan::detect_installability_host(
        needs_check,
        settled.install.context.config.effective_engine_strict(),
        settled.mode.effective_node_version.clone(),
        settled.owned.projects.supported_architectures.as_ref(),
    )
    .await
}

fn read_skipped_seed(modules_dir: &Path) -> pnpm_deps_restorer::SkippedSnapshots {
    pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(modules_dir)
        .ok()
        .flatten()
        .map(|modules| pnpm_deps_restorer::SkippedSnapshots::from_strings(modules.skipped.iter()))
        .unwrap_or_default()
}

/// `lockfile` is the graph walked, which a dependency selector may have
/// narrowed. `wanted` is the lockfile peer-satisfaction edges are classified
/// from, as the materialization classifies them.
async fn compute_frozen_skip_set(
    settled: &Settled<'_, '_>,
    (wanted, lockfile): (&pnpm_lockfile::Lockfile, &pnpm_lockfile::Lockfile),
    importer_ids: &HashSet<String>,
) -> Result<(pnpm_deps_restorer::SkippedSnapshots, crate::GroupSelection), InstallError> {
    let host = pnpm_deps_restorer::materialization_plan::with_locked_runtime_node(
        detect_host(settled, lockfile).await.as_ref(),
        settled.install.context.config,
        &lockfile.importers,
    );
    let groups = walked_groups(*settled, wanted);
    let seed = if settled.install.context.config.force {
        pnpm_deps_restorer::SkippedSnapshots::default()
    } else {
        read_skipped_seed(&settled.install.context.config.modules_dir)
    };
    let workspace = &settled.projects.workspace;
    pnpm_deps_restorer::materialization_plan::compute_skip_set::<pnpm_reporter::SilentReporter>(
        pnpm_deps_restorer::materialization_plan::SkipSetInputs {
            closure: pnpm_deps_restorer::SkipSetClosure {
                lockfile,
                root: &workspace.dirs.workspace_root,
                importer_ids,
                groups: &groups,
            },
            entries: pnpm_lockfile::LockfileEntries {
                packages: lockfile.packages.as_ref(),
                snapshots: lockfile.snapshots.as_ref(),
            },
            requester: &workspace.prefix,
            importers: &lockfile.importers,
            installability_host: host.as_ref(),
            seed,
            requested: pnpm_deps_restorer::materialization_plan::RequestedSkips {
                exclude_optional: !groups.included.optional_dependencies,
                skip_runtimes: settled.install.execution.skip_runtimes,
                ignore_local_packages: settled.install.execution.mutation
                    == crate::ProjectMutation::Fetch,
            },
        },
    )
    .map(|skipped| (skipped, groups))
    .map_err(pnpm_deps_restorer::InstallFrozenLockfileError::Installability)
    .map_err(map_frozen_lockfile_error)
}

/// Whether the frozen path the freshness check chose survives the project's
/// local tarballs. A tarball replaced in place keeps its specifier, so the
/// freshness check cannot see it. `--frozen-lockfile` fails on such a
/// tarball, and any other install leaves the frozen path so that a fresh
/// resolve re-reads the tarball and records its new version and integrity.
///
/// A `direct_dependency_filter` narrows the lockfile first, so a tarball the
/// install leaves out is not checked.
pub(super) async fn local_tarballs_keep_frozen_path(
    settled: Settled<'_, '_>,
    direct_dependency_filter: Option<&crate::DirectDependencyFilter>,
) -> Result<bool, InstallError> {
    if !settled.install.lockfile_policy.frozen {
        return Ok(!local_tarballs_changed(settled).await);
    }
    if !settled.mode.lockfile_only {
        verify_frozen_tarballs(settled, direct_dependency_filter).await?;
    }
    Ok(true)
}

async fn verify_frozen_tarballs(
    settled: Settled<'_, '_>,
    direct_dependency_filter: Option<&crate::DirectDependencyFilter>,
) -> Result<(), InstallError> {
    let wanted =
        settled.lockfiles.wanted.get().expect("frozen dispatch verified lockfile is present");
    if !has_local_tarball(wanted) {
        return Ok(());
    }
    let importer_ids = installed_importer_ids(settled, wanted);
    // Walking every group of retained hoisted projects needs the selected
    // closure too, or it reaches the selected projects' excluded groups.
    let selected = (direct_dependency_filter.is_some() || retains_prior_hoisted_projects(settled))
        .then(|| selected_closure(settled, direct_dependency_filter, wanted, &importer_ids))
        .transpose()?;
    let lockfile = selected.as_ref().unwrap_or(wanted);
    let (skipped, groups) =
        compute_frozen_skip_set(&settled, (wanted, lockfile), &importer_ids).await?;

    let targets = crate::install_state::frozen_local_tarballs_to_verify(
        &crate::install_state::FrozenLocalTarballCheck {
            workspace_root: &settled.projects.workspace.dirs.workspace_root,
            importer_ids: &importer_ids,
            groups: &groups,
            lockfile,
            skipped: &skipped,
        },
    );

    verify_integrity(targets, lockfile.integrity_target().into()).await
}

/// The part of `wanted` the install materializes, narrowed by `filter` when
/// one is given, so the installability scan and the tarball check cover only
/// that. Peer edges are classified from the whole `wanted`, as the
/// materialization classifies them.
fn selected_closure(
    settled: Settled<'_, '_>,
    filter: Option<&crate::DirectDependencyFilter>,
    wanted: &pnpm_lockfile::Lockfile,
    importer_ids: &HashSet<String>,
) -> Result<pnpm_lockfile::Lockfile, InstallError> {
    let workspace_root = &settled.projects.workspace.dirs.workspace_root;
    let narrowed = filter
        .map(|filter| filter.narrow(wanted, workspace_root))
        .transpose()
        .map_err(InstallError::UnmatchedDependencySelector)?;
    let source = narrowed.as_ref().unwrap_or(wanted);
    let groups = crate::GroupSelection::classify(
        wanted,
        settled.mode.included,
        settled.install.context.config.peer_edge_options(),
    );
    let skipped = crate::SkippedSnapshots::new();
    let importers = &settled.projects.scope.importers;
    let closure = match importers.requested_importer_ids.as_ref() {
        // The materialization keeps the groups a prior hoisted install
        // gave the projects it leaves unselected, and so does this check.
        Some(selected) => crate::selected_materialization_closure(
            source,
            workspace_root,
            selected,
            Some(&importers.real_importer_ids),
            hoisted_prior(settled),
            &groups,
            &skipped,
        ),
        None => {
            crate::materialization_closure(source, workspace_root, importer_ids, &groups, &skipped)
        }
    };
    Ok(closure.lockfile)
}

/// Whether a local tarball a project reaches was replaced since the
/// lockfile recorded it. An install not told to keep the lockfile frozen
/// then has to re-resolve it instead of reusing the lockfile. A project can
/// reach one through a workspace project it injects, whose dependencies its
/// own lockfile records.
async fn local_tarballs_changed(settled: Settled<'_, '_>) -> bool {
    let Some(lockfile) = settled.lockfiles.wanted.get() else { return false };
    if !has_local_tarball(lockfile) {
        return false;
    }
    match settled.owned.resolution.local_filesystem_policy {
        pnpm_resolving_local_resolver::LocalFilesystemPolicy::HostFilesystem(_) => {}
        pnpm_resolving_local_resolver::LocalFilesystemPolicy::WorkspaceOnly => return true,
    }
    let workspace_root = settled.projects.workspace.dirs.workspace_root.clone();
    let kind = lockfile.integrity_target().into();
    let groups = crate::GroupSelection::classify(
        lockfile,
        settled.mode.included,
        settled.install.context.config.peer_edge_options(),
    );
    let resolutions: Vec<_> = crate::collect_reachable(
        lockfile,
        &workspace_root,
        &installed_importer_ids(settled, lockfile),
        &groups,
        |_| false,
    )
    .snapshot_keys
    .iter()
    .map(pnpm_lockfile::PackageKey::without_peer)
    .filter_map(|key| lockfile.packages.as_ref()?.get(&key))
    .filter(|metadata| is_local_file_tarball(&metadata.resolution))
    .map(|metadata| metadata.resolution.clone())
    .collect();
    if resolutions.is_empty() {
        return false;
    }
    tokio::task::spawn_blocking(move || {
        use rayon::prelude::*;
        resolutions
            .par_iter()
            .any(|resolution| local_tarball_changed(&workspace_root, resolution, kind))
    })
    .await
    .expect("detect changed local tarballs task panicked")
}

/// Whether the local tarball `resolution` points at no longer holds the
/// recorded bytes. A tarball that cannot be read counts as changed and is
/// left to the resolver.
fn local_tarball_changed(
    workspace_root: &Path,
    resolution: &pnpm_lockfile::LockfileResolution,
    kind: pnpm_tarball::IntegrityKind,
) -> bool {
    let pnpm_lockfile::LockfileResolution::Tarball(resolution) = resolution else { return false };
    let Some(path) =
        pnpm_resolving_local_resolver::local_tarball_path(&resolution.tarball, workspace_root)
    else {
        return true;
    };
    resolution.integrity
        .as_ref()
        .and_then(pnpm_checkable_integrity::CheckableIntegrity::new)
        .is_none_or(|integrity| {
            pnpm_tarball::verify_local_file_integrity(&path, integrity, kind).is_err()
        })
}

fn installed_importer_ids(
    settled: Settled<'_, '_>,
    lockfile: &pnpm_lockfile::Lockfile,
) -> HashSet<String> {
    let requested = settled.projects.scope.importers.requested_importer_ids
        .as_ref()
        .or_else(|| {
            (!settled.install.lockfile_policy.ignore_manifest_check).then_some(
                &settled.projects.scope.importers.real_importer_ids,
            )
        });
    crate::install::materialize::initial_materialization_ids(
        lockfile,
        requested,
        Some(&settled.projects.scope.importers.real_importer_ids),
        hoisted_prior(settled),
    )
}

/// The groups the check walks. As the materialization does, a filtered
/// install that keeps a prior hoisted install's projects walks every group of
/// them.
fn walked_groups(
    settled: Settled<'_, '_>,
    wanted: &pnpm_lockfile::Lockfile,
) -> crate::GroupSelection {
    if retains_prior_hoisted_projects(settled) {
        return crate::GroupSelection::all();
    }
    crate::GroupSelection::classify(
        wanted,
        settled.mode.included,
        settled.install.context.config.peer_edge_options(),
    )
}

/// Whether a filtered install keeps the projects a prior hoisted install
/// materialized beside the ones it selects.
fn retains_prior_hoisted_projects(settled: Settled<'_, '_>) -> bool {
    settled.projects.scope.importers.requested_importer_ids.is_some()
        && hoisted_prior(settled).is_some()
}

/// The current lockfile of a hoisted install, whose unselected projects a
/// filtered install keeps.
fn hoisted_prior<'r>(settled: Settled<'r, '_>) -> Option<&'r pnpm_lockfile::Lockfile> {
    settled.loaded.current
        .as_ref()
        .filter(|_| settled.install.execution.node_linker == pnpm_config::NodeLinker::Hoisted)
}

/// Whether any package resolves to a tarball on the local filesystem, the
/// only kind [`verify_frozen_tarballs`] checks.
fn has_local_tarball(lockfile: &pnpm_lockfile::Lockfile) -> bool {
    lockfile.packages
        .iter()
        .flat_map(|packages| packages.values())
        .any(|package| is_local_file_tarball(&package.resolution))
}

/// A `file:` tarball. Remote tarball URLs end in `.tgz` too.
fn is_local_file_tarball(resolution: &pnpm_lockfile::LockfileResolution) -> bool {
    matches!(
        resolution,
        pnpm_lockfile::LockfileResolution::Tarball(resolution)
            if resolution.tarball.starts_with("file:")
                && pnpm_local_spec::is_tarball_filename(&resolution.tarball),
    )
}

async fn verify_integrity(
    targets: Vec<(std::path::PathBuf, pnpm_checkable_integrity::OwnedCheckableIntegrity)>,
    kind: pnpm_tarball::IntegrityKind,
) -> Result<(), InstallError> {
    if targets.is_empty() {
        return Ok(());
    }
    tokio::task::spawn_blocking(move || {
        use rayon::prelude::*;
        targets
            .into_par_iter()
            .try_for_each(|(path, integrity)| {
                pnpm_tarball::verify_local_file_integrity(&path, integrity.as_checkable(), kind)
            })
    })
    .await
    .expect("verify frozen local tarballs task panicked")
    .map_err(InstallError::LocalTarballIntegrity)
}
