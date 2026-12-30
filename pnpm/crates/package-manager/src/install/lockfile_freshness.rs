pub(super) mod directory_deps;
pub(super) mod error;
pub(super) mod manifest;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) use directory_deps::{
    NestedDirectoryPackage,
    OutsidePublishers,
    ProjectManifestsByDir,
    RecordedPeerChildren,
    dependency_manifests_by_dir,
    is_declared_local_directory,
    project_manifests_by_dir,
    spec_target_and_range,
};
pub(crate) use directory_manifests::{
    DirectoryManifests,
    hooked_importer_directory_manifests,
};
pub(crate) use error::FreshnessCheckError;
pub(super) use manifest::manifest_has_effective_dependencies;
pub(crate) use manifest::{
    ImporterSatisfactionCheck,
    OptionalDependencyExclusions,
    WorkspaceProjects,
    check_importer_satisfies,
};
pub(crate) use settings::{
    CheckLockfileSettingsDriftOptions,
    check_lockfile_settings_drift,
    parse_config_overrides,
};

mod directory_manifests;
mod normalized_manifests;

use rayon::prelude::*;

use super::{
    build_project_manifests_list,
    configured_or_discovered_workspace_dir,
};
use normalized_manifests::override_normalized_manifests;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    StalenessReason,
};
use pnpm_package_manifest::PackageManifest;
use std::{
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// Inputs for [`wanted_lockfile_satisfies_workspace`].
pub struct WantedLockfileSatisfactionCheck<'a> {
    pub config: &'a Config,
    /// The active project's manifest; the workspace and its sibling
    /// projects are rediscovered from it exactly the way
    /// [`super::Install::run`] does, so the two agree on the importer
    /// set they compare against the lockfile.
    pub manifest: &'a PackageManifest,
    pub catalogs: &'a Catalogs,
    pub lockfile: &'a Lockfile,
    pub ignore_manifest_check: bool,
}

/// Whether an unfiltered install could materialize `node_modules` from
/// `lockfile` as-is, the same settings-drift and per-importer
/// specifier gates the explicit `--frozen-lockfile` dispatch runs, so a
/// `true` verdict guarantees a subsequent frozen [`super::Install`] run
/// over the same lockfile passes its freshness check instead of
/// erroring.
///
/// Built for the pnpr client, which uses the verdict to skip the
/// server resolve exchange when there is nothing to resolve
/// ([pnpm/pnpm#13904](https://github.com/pnpm/pnpm/issues/13904)).
/// Conservative on every input it cannot cheaply reason about, an
/// empty lockfile, config dependencies, a workspace pnpmfile (whose
/// hooks could rewrite manifests or force a re-resolve), or a failed
/// workspace discovery all report `false`, sending the caller down its
/// full (resolving) path.
pub async fn wanted_lockfile_satisfies_workspace(
    check: &WantedLockfileSatisfactionCheck<'_>,
) -> bool {
    if check.lockfile.is_empty() {
        return false;
    }
    if check.config.config_dependencies
        .as_ref()
        .is_some_and(|deps| !deps.is_empty())
    {
        return false;
    }
    let Some(manifest_dir) = check.manifest.path().parent() else {
        return false;
    };
    let Ok(workspace_dir_opt) = configured_or_discovered_workspace_dir(check.config, manifest_dir)
    else {
        return false;
    };
    let workspace_root = workspace_dir_opt.clone().unwrap_or_else(|| manifest_dir.to_path_buf());
    // The importer ids below name projects relative to the directory the
    // check.lockfile sits in, which `lockfileDir` can move away from the
    // workspace root, deriving them from the workspace instead would
    // classify every importer the check.lockfile records as missing.
    let lockfile_root =
        super::lockfile_root_for(check.config, workspace_dir_opt.as_deref(), manifest_dir);
    if !check.config.ignore_pnpmfile
        && !pnpm_hooks::finder::find_pnpmfiles(
            &workspace_root,
            crate::pnpmfile_selection(check.config),
        )
        .is_empty()
    {
        return false;
    }
    workspace_manifests_satisfy(check, &workspace_root, &lockfile_root).await
}

async fn workspace_manifests_satisfy(
    check: &WantedLockfileSatisfactionCheck<'_>,
    workspace_root: &Path,
    lockfile_root: &Path,
) -> bool {
    let Ok(workspace_manifest) = pnpm_workspace::read_workspace_manifest(workspace_root) else {
        return false;
    };
    let Ok(workspace_projects) =
        super::load_workspace_projects(workspace_root, workspace_manifest.as_ref(), check.config)
    else {
        return false;
    };
    let project_manifests =
        build_project_manifests_list(check.manifest, workspace_projects.as_deref());
    let workspace_packages = workspace_packages_for_freshness(check, workspace_projects.as_deref());
    let manifest_freshness_inputs = manifest_freshness_inputs(lockfile_root, &project_manifests);
    check_lockfile_freshness(
        check.lockfile,
        &LockfileFreshnessInputs {
            lockfile_dir: lockfile_root,
            manifests: &manifest_freshness_inputs,
            workspace_packages: workspace_packages.as_ref(),
            // Projects read from disk carry no dependency manifests.
            dependency_manifests: DependencyManifestSources {
                declared: &project_manifests,
                injected: None,
                workspace_projects: None,
            },
            config: check.config,
            catalogs: check.catalogs,
            pnpmfile_hook: None,
            scope: FreshnessScope {
                ignore_manifest_check: check.ignore_manifest_check,
                allow_missing_dependency_free_importers: true,
                prune_stale_importers: true,
                ..FreshnessScope::default()
            },
        },
    )
    .await
    .is_ok()
}

/// Importer IDs paired with their manifests, the form
/// [`check_lockfile_freshness`] matches lockfile importers against.
fn manifest_freshness_inputs<'manifest>(
    lockfile_root: &Path,
    project_manifests: &[(PathBuf, &'manifest PackageManifest)],
) -> Vec<(String, &'manifest PackageManifest)> {
    project_manifests
        .iter()
        .map(|(project_dir, project_manifest)| {
            (
                pnpm_workspace::importer_id_from_root_dir(lockfile_root, project_dir),
                *project_manifest,
            )
        })
        .collect()
}

fn workspace_packages_for_freshness(
    check: &WantedLockfileSatisfactionCheck<'_>,
    workspace_projects: Option<&[pnpm_workspace::Project]>,
) -> Option<pnpm_resolving_resolver_base::WorkspacePackages> {
    (check.config.exclude_links_from_lockfile
        && check.config.link_workspace_packages.enabled_at_depth(0))
    .then(|| super::build_workspace_packages_map(workspace_projects))
    .flatten()
}

#[derive(Clone, Copy)]
pub(crate) struct DependencyManifestSources<'a, 'manifest> {
    /// Project manifests before importer hooks, for the resolver's dependency hook chain.
    pub(crate) declared: &'a [(PathBuf, &'manifest PackageManifest)],
    /// Dependency views supplied by callers, indexed by [`dependency_manifests_by_dir`].
    pub(crate) injected: Option<&'a ProjectManifestsByDir<'manifest>>,
    /// Every workspace project, when `declared` holds fewer because each
    /// project has its own lockfile.
    pub(crate) workspace_projects: Option<&'a [(PathBuf, &'manifest PackageManifest)]>,
}

pub(crate) struct LockfileFreshnessInputs<'a, 'manifest> {
    pub(crate) lockfile_dir: &'a Path,
    pub(crate) manifests: &'a [(String, &'manifest PackageManifest)],
    pub(crate) workspace_packages: Option<&'a pnpm_resolving_resolver_base::WorkspacePackages>,
    pub(crate) dependency_manifests: DependencyManifestSources<'a, 'manifest>,
    pub(crate) config: &'a Config,
    pub(crate) catalogs: &'a Catalogs,
    pub(crate) pnpmfile_hook: Option<&'a Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    pub(crate) scope: FreshnessScope<'a>,
}

impl LockfileFreshnessInputs<'_, '_> {
    /// The registries the checks read lockfile keys through. A frozen
    /// install keeps the lockfile as recorded, so its plain keys read as
    /// resolved through the current routes; any other install reads them
    /// through the routes they were locked under.
    fn registry_context(&self) -> pnpm_lockfile::RegistryContext {
        let locked = self.scope.locked_registries
            .filter(|_| !self.scope.frozen_lockfile)
            .map(|routes| {
                routes
                    .iter()
                    .map(|(route, url)| (route.clone(), url.clone()))
                    .collect()
            });
        self.config.registry_context().with_locked_registries(locked)
    }
}

pub(super) struct FastUpdateLockfileOptions<'a, 'manifest> {
    pub(super) lockfile: Option<&'a Lockfile>,
    pub(super) project_manifests: &'a [(PathBuf, &'manifest PackageManifest)],
    pub(super) freshness: LockfileFreshnessInputs<'a, 'manifest>,
}

/// Rewrite the loaded lockfile in place of a full resolution for the
/// drift the lockfile itself proves is safe to absorb; see
/// [`crate::fast_update_compose::try_compose_fast_updates`] for the
/// handlers and their composition order. The candidate only replaces
/// the loaded lockfile once it passes every freshness gate, so a
/// handler that rewrites too much falls back to the resolver instead
/// of committing.
pub(super) async fn try_fast_update_lockfile<Reporter: pnpm_reporter::Reporter>(
    opts: FastUpdateLockfileOptions<'_, '_>,
) -> Option<Lockfile> {
    let lockfile = opts.lockfile?;
    // Hashed once for the whole attempt: the drift check, the unused-patch
    // guard inside the pipeline, and the report below all need the same
    // snapshot, and reading the patch files is the only I/O any of them do.
    // `Err` is a patch file that cannot be read or hashed, which the
    // resolver reports, not the same as having none configured.
    let Ok(patch_hashes) = crate::lockfile_patched_deps::lockfile_patched_dependency_hashes(
        opts.freshness.config,
        lockfile,
    ) else {
        return None;
    };
    let candidate = compose_fast_update_candidate(&opts, lockfile, patch_hashes.as_ref())?;
    check_lockfile_freshness(&candidate, &opts.freshness).await.ok()?;
    // Only the committed candidate is worth reporting on: a rewrite the
    // freshness gates reject is followed by the resolution, which reports it
    // itself.
    if (opts.freshness.config.shares_one_lockfile()
        || opts.freshness.config.workspace_dir.is_none())
        && let Some(unused) = crate::fast_update_patched_dependencies::unused_patches(
            &candidate,
            patch_hashes.as_ref(),
            opts.freshness.config.effective_unused_patch_policy(),
            &opts.freshness.config.unused_patch_policies,
        )
    {
        report_unused_fast_update_patches::<Reporter>(&unused);
    }
    Some(candidate)
}

fn compose_fast_update_candidate(
    opts: &FastUpdateLockfileOptions<'_, '_>,
    lockfile: &Lockfile,
    patch_hashes: Option<&std::collections::BTreeMap<String, String>>,
) -> Option<Lockfile> {
    // The lockfile records an overridden dependency by its override, so the
    // drift is read from the manifests the way the freshness check reads them.
    // Compared as declared, every overridden dependency would read as drift
    // the compose cannot absorb.
    let parsed_overrides =
        parse_config_overrides(opts.freshness.config, opts.freshness.catalogs).ok()?;
    let overrider = parsed_overrides
        .as_deref()
        .map(|parsed| settings::freshness_overrider(&opts.freshness, parsed));
    let normalized = override_normalized_manifests(opts.freshness.manifests, overrider.as_deref());
    let manifests: Vec<_> = normalized
        .iter()
        .map(|(importer_id, manifest)| (importer_id.clone(), manifest.as_ref()))
        .collect();
    let mut candidate = crate::fast_update_compose::try_compose_fast_updates(
        lockfile,
        &manifests,
        opts.project_manifests,
        opts.freshness.config,
        patch_hashes,
        opts.freshness.scope.prune_stale_importers,
    )?;
    crate::lockfile_patched_deps::filter_unused_config_dep_patches(
        opts.freshness.config,
        &mut candidate,
    );
    Some(candidate)
}

fn report_unused_fast_update_patches<Reporter: pnpm_reporter::Reporter>(
    unused: &impl std::fmt::Display,
) {
    Reporter::emit(&pnpm_reporter::LogEvent::Global(pnpm_reporter::GlobalLog {
        level: pnpm_reporter::LogLevel::Warn,
        message: unused.to_string(),
    }));
}

/// Which importers a freshness check may reason about, and how
/// strictly. See [`check_lockfile_freshness`] for what each one admits.
#[derive(Default, Clone, Copy)]
#[expect(clippy::struct_excessive_bools, reason = "the checks a freshness scope admits or skips")]
pub(crate) struct FreshnessScope<'a> {
    pub(crate) fetch_only: bool,
    /// Skip the per-importer specifier gate entirely.
    pub(crate) ignore_manifest_check: bool,
    /// See [`crate::InstallLockfilePolicy::ignore_settings_check`].
    pub(crate) ignore_settings_check: bool,
    /// Treat a project with no importer entry and no dependencies as
    /// satisfied rather than missing.
    pub(crate) allow_missing_dependency_free_importers: bool,
    /// The explicit `--frozen-lockfile` install, which never resolves. It
    /// keeps what the lockfile records and the check cannot verify; a
    /// resolving install resolves it again:
    /// - an optional dependency the lockfile lacks, when
    ///   [`ImporterSatisfactionCheck::lockfile_may_omit_optional_dependencies`];
    /// - a local directory dependency's child whose spec is not a range,
    ///   such as a tag or a git or tarball spec, since the lockfile does not
    ///   record the spec it resolved.
    pub(crate) frozen_lockfile: bool,
    /// Treat an importer no project claims as staleness. Only an
    /// unfiltered workspace install may, since only it sees the
    /// complete project list.
    pub(crate) prune_stale_importers: bool,
    /// Check only the lockfile's patches of the settings it records. See
    /// [`pnpm_deps_restorer::RebuildOptions::check_lockfile_patches_only`].
    pub(crate) patches_only: bool,
    /// See `LoadedWorkspace::locked_registry_routes`. Read by every check
    /// but a frozen one (see [`LockfileFreshnessInputs::registry_context`]).
    pub(crate) locked_registries: Option<&'a std::collections::BTreeMap<String, String>>,
}

/// The first importer the lockfile records that no project claims.
pub(super) fn removed_importer_id<'a>(
    lockfile: &'a Lockfile,
    manifest_freshness_inputs: &[(String, &PackageManifest)],
) -> Option<&'a str> {
    unclaimed_importer_id(lockfile, manifest_freshness_inputs, |_| true)
}

fn unclaimed_importer_id<'a>(
    lockfile: &'a Lockfile,
    manifest_freshness_inputs: &[(String, &PackageManifest)],
    mut matches: impl FnMut(&str) -> bool,
) -> Option<&'a str> {
    let manifest_ids: std::collections::HashSet<&str> = manifest_freshness_inputs
        .iter()
        .map(|(id, _)| id.as_str())
        .collect();
    lockfile.importers
        .keys()
        .map(String::as_str)
        .filter(|importer_id| !manifest_ids.contains(importer_id))
        .find(|importer_id| matches(importer_id))
}

/// Fail on an importer no project claims whose directory exists but holds no
/// project manifest, since that project cannot be installed. A frozen install
/// skips a project left out of the workspace patterns, which keeps its
/// manifest, and one whose directory is absent or empty, as in a Docker build
/// context that excludes it or an uninitialized git submodule.
pub(super) fn check_importer_manifests_exist(
    lockfile: &Lockfile,
    inputs: &LockfileFreshnessInputs<'_, '_>,
) -> Result<(), FreshnessCheckError> {
    if inputs.scope.ignore_manifest_check {
        return Ok(());
    }
    let missing = unclaimed_importer_id(lockfile, inputs.manifests, |importer_id| {
        let project_dir = inputs.lockfile_dir.join(importer_id);
        let has_manifest = pnpm_package_manifest::PROJECT_MANIFEST_BASENAMES
            .iter()
            .any(|basename| project_dir.join(basename).exists());
        !has_manifest
            && match project_dir.read_dir() {
                Ok(mut entries) => entries.next().is_some(),
                Err(error) => error.kind() != std::io::ErrorKind::NotFound,
            }
    });
    match missing {
        Some(importer_id) => {
            Err(FreshnessCheckError::Stale(StalenessReason::ImporterWithoutManifest {
                importer_id: importer_id.to_string(),
            }))
        }
        None => Ok(()),
    }
}

/// Run every gate the frozen-lockfile dispatch consults before
/// committing to materializing `node_modules` from `lockfile`:
/// `pnpm.overrides` parsing, the settings-drift check
/// ([`pnpm_lockfile::check_lockfile_settings`]), and the
/// per-importer manifest specifier check
/// ([`pnpm_lockfile::satisfies_package_manifest`]).
///
/// Shared between dispatch states 1 and 2 so the explicit
/// `--frozen-lockfile` flag and the implicit `preferFrozenLockfile:
/// true` fast path agree on what "lockfile is up to date" means.
///
/// `ignore_manifest_check` skips the per-importer specifier gate.
/// The pnpm CLI passes it when delegating materialization through
/// `configDependencies`: pnpm has just resolved the tree and written
/// the lockfile, but hasn't yet written the post-mutation
/// `package.json` to disk, so the freshness check would always fire
/// on `pnpm up` / `add` / `remove`. Settings drift (`overrides`,
/// `ignoredOptionalDependencies`) still runs.
///
/// `pnpmfile_hook` is the pnpmfile an install of this project would
/// load, whose checksum the settings gate compares against
/// `lockfile.pnpmfileChecksum` (see
/// [`pnpm_hooks::current_pnpmfile_checksum`]), unless `ignorePnpmfile`
/// leaves it uncompared (see [`super::pnpmfile_checksum_check`]).
pub(super) async fn check_lockfile_freshness(
    lockfile: &Lockfile,
    inputs: &LockfileFreshnessInputs<'_, '_>,
) -> Result<(), FreshnessCheckError> {
    let parsed_overrides_opt = settings::check_settings(lockfile, inputs).await?;

    // A frozen install keeps the keys the lockfile records; a rebuild only
    // builds them. Any other install writes the current keys, so it resolves
    // when the recorded ones are not those, or came from a registry their
    // scope no longer routes to.
    if !inputs.scope.frozen_lockfile && !inputs.scope.patches_only {
        let registries = inputs.registry_context();
        pnpm_lockfile::check_lockfile_registry_keys(lockfile, &registries)
            .map_err(FreshnessCheckError::Stale)?;
        pnpm_lockfile::check_lockfile_registry_routes(lockfile, &registries)
            .map_err(FreshnessCheckError::Stale)?;
    }

    if inputs.scope.ignore_manifest_check {
        return Ok(());
    }

    // An importer whose project is gone leaves the recorded graph wider
    // than the workspace, and it is a root in every reachability walk, so
    // it also keeps that project's dependencies alive. Only an unfiltered
    // install sees the whole project list, so only it may conclude this.
    if inputs.scope.prune_stale_importers
        && let Some(importer_id) = removed_importer_id(lockfile, inputs.manifests)
    {
        return Err(FreshnessCheckError::Stale(StalenessReason::RemovedImporter {
            importer_id: importer_id.to_string(),
        }));
    }

    let versions_overrider =
        parsed_overrides_opt.as_deref().map(|parsed| settings::freshness_overrider(inputs, parsed));
    let nested_packages = directory_manifests::nested_directory_packages(lockfile, inputs);
    let nested = directory_manifests::checked_nested(&nested_packages, inputs);
    let directory_manifests = directory_manifests::hooked_directory_manifests(
        lockfile,
        inputs,
        (versions_overrider.as_ref(), &nested),
    )
    .await?;
    check_importer_freshness(
        lockfile,
        inputs,
        (versions_overrider.as_deref(), &directory_manifests),
        &nested,
    )
}

// Parallel checks settle before the serial fold reports the first error in importer order.
fn check_importer_freshness(
    lockfile: &Lockfile,
    inputs: &LockfileFreshnessInputs<'_, '_>,
    (overrider, directory_manifests): (Option<&crate::VersionsOverrider>, &DirectoryManifests),
    nested: &directory_deps::NestedByImporter<'_>,
) -> Result<(), FreshnessCheckError> {
    let ignored_optional_matcher = ignored_optional_matcher(inputs.config);
    let mut project_manifests = project_manifests_by_dir(
        inputs.manifests.iter().map(|(_, manifest)| *manifest),
        inputs.dependency_manifests.injected,
    );
    project_manifests.extend(directory_manifests::injected_project_manifests(
        lockfile,
        inputs,
        directory_manifests,
    ));
    let registries = inputs.registry_context();
    let workspace = WorkspaceProjects {
        peer_children: &RecordedPeerChildren::default(),
        packages: inputs.workspace_packages,
        outside_publishers: &OutsidePublishers::index(
            &inputs.dependency_manifests,
            inputs.lockfile_dir,
        ),
        manifests_by_dir: &project_manifests,
        directory_manifests,
        catalogs: inputs.catalogs,
        canonical_paths: &pnpm_fs::CanonicalPaths::default(),
        registries: &registries,
    };
    // Each importer's check reads only shared references, so a
    // workspace-scale importer list fans out across the rayon pool; the
    // serial fold keeps the first error in importer order.
    let results: Vec<Result<(), FreshnessCheckError>> = inputs.manifests
        .par_iter()
        .map(|(importer_id, manifest)| {
            check_single_importer(
                lockfile,
                inputs,
                overrider,
                (&ignored_optional_matcher, workspace),
                (importer_id, manifest),
                nested.of(importer_id),
            )
        })
        .collect();
    results.into_iter().collect()
}

fn check_single_importer(
    lockfile: &Lockfile,
    inputs: &LockfileFreshnessInputs<'_, '_>,
    overrider: Option<&crate::VersionsOverrider>,
    (ignored_optional_matcher, workspace): (&pnpm_matcher::Matcher, WorkspaceProjects<'_>),
    (importer_id, manifest): (&str, &PackageManifest),
    nested: &[&NestedDirectoryPackage],
) -> Result<(), FreshnessCheckError> {
    if inputs.scope.allow_missing_dependency_free_importers
        && !lockfile.importers.contains_key(importer_id)
        && !manifest_has_effective_dependencies(manifest, ignored_optional_matcher)
    {
        return Ok(());
    }
    let check = ImporterSatisfactionCheck {
        lockfile,
        lockfile_dir: inputs.lockfile_dir,
        manifest,
        importer_id,
        config: inputs.config,
        workspace,
        optional_exclusions: OptionalDependencyExclusions {
            ignored: ignored_optional_matcher,
            frozen_lockfile: inputs.scope.frozen_lockfile,
        },
        overrider,
    };
    check_importer_satisfies(&check)?;
    for package in nested {
        directory_deps::check_nested_directory_package(&check, package)?;
    }
    Ok(())
}

pub(crate) fn ignored_optional_matcher(config: &Config) -> pnpm_matcher::Matcher {
    pnpm_matcher::create_matcher(
        config.ignored_optional_dependencies.as_deref().unwrap_or_default(),
    )
}

mod settings;
