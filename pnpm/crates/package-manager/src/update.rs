pub use selectors::{
    ParsedSelector,
    parse_update_param,
    reject_versioned_selectors,
};

pub(crate) use latest::is_workspace_local_path_specifier;

mod install;
use install::{
    UnsavedManifests,
    UpdateSeed,
    hook_selected_manifests,
    nothing_to_update,
    run_prepared_selected_update,
    run_prepared_update,
};

mod hook;
use hook::{
    ReadPackageHook,
    apply_read_package_hook_to_update_manifest,
    update_read_package_hook,
};

mod prepare;
use prepare::{
    prepare_manifest,
    prepare_selected_manifests,
    selection::selection_matches_ignored_direct,
};

mod workspace;
use workspace::{
    WorkspaceLinkTarget,
    workspace_specifier,
};

mod latest;

use latest::{
    LatestResolverChain,
    LatestRewriteCtx,
    emit_range_flag_ignored,
    latest_specifier,
    latest_version_for_spec,
    tag_version,
};

mod catalogs;
use catalogs::CatalogCtx;

mod overrides;
use overrides::{
    override_governed,
    warn_pinned_override,
};

mod rewrite;
use rewrite::{
    MatchedRewriteInputs,
    record_matched_direct_update,
    tag_rewrite,
};

mod seed_policy;

mod latest_subtree;

mod selectors;
use selectors::{
    parse_selectors,
    reject_versions_of_indirect_update_specs,
};

use crate::{
    CatalogVersionMismatchError,
    CommandLockfile,
    InstallError,
    ProjectMutation,
    ResolvedPackages,
    WorkspaceInstallSelection,
    catalog_cleanup::WriteWorkspaceCatalogsError,
    package_manifest_prefix,
    selected_project_indices,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_catalogs_config::InvalidCatalogsConfigurationError;
use pnpm_config::Config;
use pnpm_network::ThrottledClient;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
    PackageManifestError,
};
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::Reporter;
use pnpm_resolving_deps_resolver::UpdateTargets;
use pnpm_resolving_resolver_base::WorkspacePackages;
use pnpm_tarball::MemCache;
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// Everything `pnpm update` (alias `up` / `upgrade`) does.
///
/// Runs on pacquet's always-fresh-resolve install path. Its behavior:
///
/// * **Compatible bump** (no `--latest`): the matched names have their
///   lockfile pins withheld from the preferred-versions seed
///   ([`UpdateSeedPolicy`](crate::UpdateSeedPolicy)) so the resolver re-picks the highest version
///   satisfying the manifest range, and each matched *direct* dependency's
///   declared range is moved onto the version the install settled on
///   ([`crate::ManifestSpecBumps`]).
/// * **`--latest`**: each matched *direct* dependency's `latest` tag is
///   fetched and written into `package.json` before resolving, since the
///   tag reaches past the declared range. The follow-up install then
///   resolves the new range.
/// * **`--tag <tag>`**: the same rewrite, except the dependency moves to
///   the version behind the given dist-tag, exactly what a `<name>@<tag>`
///   selector asks for, applied to every matched dependency.
/// * **`--workspace`** ([`UpdateSelection::workspace_packages`]): each matched
///   direct dependency that a workspace project publishes is re-pointed
///   at the local copy through the `workspace:` protocol, with
///   `saveWorkspaceProtocol` deciding whether the linked version is
///   written out or only its range operator.
///
/// A compatible bump and `--latest` write the same way: the operator the
/// dependency already pinned wins over the configured default, a dist-tag or
/// a non-registry protocol is left alone, and a `catalog:` reference moves
/// the catalog entry rather than the manifest entry.
///
/// A dependency a bare-name override governs answers to the override, not its
/// declaration: the declaration never moves, and an update that names the
/// dependency moves the override with it (keeping the override's own range
/// shape) or reports an override it cannot move
/// ([pnpm/pnpm#8701](https://github.com/pnpm/pnpm/issues/8701)). Under
/// `--latest` or `--tag`, a range-scoped override leaves the declaration to
/// move past its range, where the override stops matching.
///
/// Selector handling:
/// bare-name selectors (`foo`, `@scope/bar-*`) with `depth > 0` and neither
/// `--latest` nor `--tag` match every package of that name **at any depth**
/// (the match is applied against the lockfile's package names); selectors
/// carrying a version (`foo@2`) or any selector under `--latest` / `--tag`
/// match only direct dependencies, and the version (or the fetched tag
/// version) is written into the manifest before resolving.
#[must_use]
pub struct Update<'a> {
    pub manifest: &'a mut PackageManifest,
    pub options: UpdateOptions<'a>,
    pub resources: UpdateResources,
}

/// Error type of [`Update`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum UpdateError {
    /// A path named by the `pnpmfile` setting is not on disk. pnpm reports the
    /// same code and message from `requireHooks`.
    #[diagnostic(code(ERR_PNPM_PNPMFILE_NOT_FOUND))]
    MissingPnpmfile(#[error(not(source))] pnpm_hooks::finder::MissingPnpmfileError),
    /// `--latest` was combined with a versioned selector (`foo@2`).
    #[display("Specs are not allowed to be used with --latest ({_0})")]
    #[diagnostic(code(ERR_PNPM_LATEST_WITH_SPEC))]
    LatestWithSpec(#[error(not(source))] String),

    /// `--tag` was combined with a versioned selector (`foo@2`): the
    /// selector's version and the flag's tag ask for two different targets.
    #[display("Specs are not allowed to be used with --tag ({_0})")]
    #[diagnostic(code(ERR_PNPM_TAG_WITH_SPEC))]
    TagWithSpec(#[error(not(source))] String),

    /// Package selectors were given with `--depth 0` but none matched a
    /// direct dependency.
    #[display("None of the specified packages were found in the dependencies.")]
    #[diagnostic(code(ERR_PNPM_NO_PACKAGE_IN_DEPENDENCIES))]
    NoPackageInDependencies,

    /// A versioned selector named a package no selected project declares
    /// directly, so there is nowhere to record the requested version.
    #[display("{message}")]
    #[diagnostic(code(ERR_PNPM_UPDATE_VERSION_ON_INDIRECT_DEP), help("{hint}"))]
    UpdateVersionOnIndirectDep {
        #[error(not(source))]
        message: String,
        hint: String,
    },

    /// A `--workspace` selector named a dependency that no workspace
    /// project publishes.
    #[display(r#""{_0}" not found in the workspace"#)]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_PACKAGE_NOT_FOUND))]
    WorkspacePackageNotFound(#[error(not(source))] String),

    /// A resolver failed while computing the specifier `--latest` should
    /// write for a direct dependency.
    #[display("Failed to resolve the latest version of {name}: {error}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_UPDATE_RESOLVE_LATEST))]
    ResolveLatest {
        name: String,
        #[error(source)]
        error: pnpm_resolving_resolver_base::ResolveError,
    },

    /// A resolver failed while resolving the dist tag an explicit
    /// `<name>@<tag>` update selector named.
    #[display("Failed to resolve {name}@{tag}: {error}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_UPDATE_RESOLVE_TAG))]
    ResolveTag {
        name: String,
        tag: String,
        #[error(source)]
        error: pnpm_resolving_resolver_base::ResolveError,
    },

    /// A `named-registries` alias is misconfigured.
    #[diagnostic(transparent)]
    InvalidNamedRegistry(#[error(source)] pnpm_resolving_npm_resolver::MergeNamedRegistriesError),

    /// `minimumReleaseAgeExclude` contained an invalid rule.
    #[display("Invalid value in minimumReleaseAgeExclude: {_0}")]
    #[diagnostic(code(ERR_PNPM_INVALID_MINIMUM_RELEASE_AGE_EXCLUDE))]
    MinimumReleaseAgeExclude(#[error(source)] pnpm_config::version_policy::VersionPolicyError),

    /// Locating the workspace root (to read `pnpm-workspace.yaml`'s
    /// catalogs) failed while applying `catalogMode`.
    #[diagnostic(transparent)]
    FindWorkspaceDir(#[error(source)] pnpm_workspace::FindWorkspaceDirError),

    /// Reading `pnpm-workspace.yaml` failed while applying `catalogMode`.
    #[diagnostic(transparent)]
    ReadWorkspaceManifest(#[error(source)] pnpm_workspace::ReadWorkspaceManifestError),

    /// `pnpm-workspace.yaml`'s catalog sections are misconfigured.
    #[diagnostic(transparent)]
    InvalidCatalogsConfiguration(#[error(source)] InvalidCatalogsConfigurationError),

    /// `catalogMode: strict` and an updated version disagreed with the
    /// catalog entry for that package.
    #[diagnostic(transparent)]
    CatalogVersionMismatch(#[error(source)] CatalogVersionMismatchError),

    /// Writing the auto-cataloged entries back to `pnpm-workspace.yaml`
    /// failed.
    #[diagnostic(transparent)]
    WriteWorkspaceManifest(#[error(source)] WriteWorkspaceCatalogsError),

    /// Writing a moved override back to `pnpm-workspace.yaml` failed.
    #[diagnostic(transparent)]
    WriteOverrides(#[error(source)] pnpm_workspace_manifest_writer::UpdateWorkspaceManifestError),

    #[display("Failed to update the manifest: {_0}")]
    UpdateManifest(#[error(source)] PackageManifestError),

    #[display("Failed to save the manifest file: {_0}")]
    SaveManifest(#[error(source)] PackageManifestError),

    #[diagnostic(transparent)]
    Install(#[error(source)] InstallError),
}

/// pnpm's mutation for an update: a full install of the projects it was
/// pointed at when the user named nothing, and `installSome` once the
/// update targets specific dependencies; either by selector or through
/// `--latest` / `--tag`, which expand to every direct dependency's spec.
///
/// `--workspace` does not enter into it: pnpm picks the mutation from the
/// selectors the user passed, so a selector-less workspace-link update
/// stays a full install.
fn update_mutation(packages: &[String], latest: bool) -> ProjectMutation {
    if packages.is_empty() && !latest {
        ProjectMutation::InstallSelected
    } else {
        ProjectMutation::InstallSome
    }
}

impl Update<'_> {
    pub async fn run<Reporter: self::Reporter + 'static>(self) -> Result<(), UpdateError> {
        let Self {
            options: update,
            resources: owned,
            manifest,
        } = self;
        begin::<Reporter>(update, &owned);
        let site = UpdateSite::find::<Reporter>(update, manifest)?;
        let unsaved = site.hook_update_manifest(update, manifest).await?;
        if !update.version.reaches_past_declared_range() && update.selection.depth > 0 {
            reject_versions_of_indirect_update_specs::<Reporter>(
                &parse_selectors(update.selection.packages),
                &[manifest],
                &owned.include_direct,
                &package_manifest_prefix(manifest),
            )?;
        }
        let mut latest_chain = None;
        let importer_id =
            pnpm_workspace::importer_id_from_root_dir(&site.workspace_root, manifest_dir(manifest));
        let Some(prepared) = prepare_manifest::<Reporter>(
            manifest,
            &importer_id,
            update,
            &owned,
            None,
            &mut latest_chain,
        )
        .await?
        else {
            if selection_matches_ignored_direct(manifest, update, &owned) {
                return Ok(());
            }
            return nothing_to_update(
                update.selection.depth,
                update.selection.packages,
                update.version.reaches_past_declared_range(),
            );
        };
        run_prepared_update::<Reporter>(update, owned, manifest, site, unsaved, prepared).await
    }

    pub async fn run_selected<Reporter: self::Reporter + 'static>(
        self,
        selected: SelectedProjects<'_>,
    ) -> Result<(), UpdateError> {
        let Self {
            options: update,
            resources: owned,
            manifest,
        } = self;
        begin::<Reporter>(update, &owned);
        let selected_indices = selected_project_indices(
            selected.projects,
            selected.ordered_dirs,
            selected.selected_dirs,
        );
        if selected_indices.is_empty() {
            return Ok(());
        }
        let site = UpdateSite::find::<Reporter>(update, manifest)?;
        let unsaved =
            site.hook_selected_manifests(update, selected.projects, manifest, &selected_indices)
                .await?;
        let prepared = prepare_selected_manifests::<Reporter>(
            selected.projects,
            &selected_indices,
            &site.workspace_root,
            update,
            &owned,
        )
        .await?;
        if !prepared.has_work() {
            return Ok(());
        }
        run_prepared_selected_update::<Reporter>(
            update, owned, manifest, selected, site, unsaved, prepared,
        )
        .await
    }
}

/// The update's borrowed and `Copy` inputs, as one value every step reads.
#[derive(Clone, Copy)]
pub struct UpdateOptions<'a> {
    pub resolved_packages: &'a ResolvedPackages,
    pub http_client: &'a ThrottledClient,
    pub config: &'static Config,
    /// The wanted lockfile, as the command reads it and as the
    /// install it runs needs it.
    pub lockfile: CommandLockfile<'a>,
    /// `--lockfile-only`: re-resolve and rewrite `pnpm-lock.yaml` without
    /// materializing `node_modules`. Forwarded to the install.
    pub lockfile_only: bool,
    pub selection: UpdateSelection<'a>,
    pub version: UpdateVersionOptions<'a>,
}

#[derive(Clone, Copy)]
pub struct UpdateSelection<'a> {
    /// Package selectors from the CLI (`foo`, `@scope/bar-*`, `foo@2`).
    /// Empty means "update every direct dependency in the included
    /// groups", matching `pnpm update` with no arguments.
    pub packages: &'a [String],
    /// `--depth`: how deep into the dependency graph the update reaches.
    /// A node below the ceiling keeps its locked resolution even when its
    /// name is a target, so `0` updates direct dependencies only.
    /// `usize::MAX` stands in for the `Infinity` default.
    pub depth: usize,
    /// `--workspace`: what the workspace projects publish, as built by
    /// [`crate::build_workspace_packages_map`]. `Some` turns the update
    /// into a workspace-link update, the matched direct dependencies
    /// are re-pointed at the workspace copies through the `workspace:`
    /// protocol instead of the registry. `None` is a plain update.
    pub workspace_packages: Option<&'a WorkspacePackages>,
    /// `--interactive`: whether the update was invoked interactively.
    pub interactive: bool,
    /// Narrows an update without selectors to the locked versions these
    /// targets cover, so every other dependency keeps its locked version, as
    /// pnpm's `updateMatching` does. `None` leaves the choice to
    /// [`Self::packages`].
    pub targets: Option<&'a UpdateTargets>,
}

#[derive(Clone, Copy)]
pub struct UpdateVersionOptions<'a> {
    /// `--latest` / `-L`: ignore the manifest range and bump matched
    /// direct dependencies to their `latest` dist-tag, rewriting
    /// `package.json`.
    pub latest: bool,
    /// `--tag <tag>`: like `--latest`, but each matched direct dependency
    /// moves to the version behind the given dist-tag rather than `latest`.
    pub tag: Option<&'a str>,
    /// `--patches`: refresh registry revisions while retaining every locked
    /// package version and leaving manifest specifiers unchanged.
    pub patches: bool,
    /// The range operator written when a manifest specifier is rewritten,
    /// from `--save-exact` and the `saveExact` / `savePrefix` settings. Only
    /// applies to dependencies whose current specifier has no recoverable
    /// pin; an existing `^`/`~`/exact range is preserved over this default.
    pub range_spec_style: RangeSpecStyle,
    /// `--save` (default) / `--no-save`. When `false`, `package.json` on
    /// disk is left untouched, so its specifiers stay authoritative:
    /// `pnpm-lock.yaml` still updates, but only within the ranges the
    /// manifest keeps, since the importer entry has to keep satisfying the
    /// specifier it records. A requested version those ranges exclude is
    /// skipped, and `--latest` / `--tag` degrade to a compatible bump.
    pub save: bool,
}

impl UpdateVersionOptions<'_> {
    /// Whether the update reaches past the ranges the manifest declares:
    /// `--latest` or `--tag` rewrite the manifest to a version the declared
    /// range may exclude, so selector handling, seeding, and the `--no-save`
    /// degradation all follow the same shape for both.
    #[must_use]
    pub fn reaches_past_declared_range(&self) -> bool {
        self.latest || self.tag.is_some()
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "fields mirror `pnpm update`'s `--prod`, `--dev`, `--optional` and `--no-optional`"
)]
pub struct UpdateExplicitGroups {
    pub prod: bool,
    pub dev: bool,
    pub optional: bool,
    pub no_optional: bool,
}

/// The update's owned inputs, consumed by the install it runs.
pub struct UpdateResources {
    /// Override how the install handles release-age exclusions for this update.
    pub policy_excludes: Option<crate::PolicyExcludes>,
    pub tarball_mem_cache: Arc<MemCache>,
    pub http_client_arc: Arc<ThrottledClient>,
    /// Dependency groups the update considers when choosing which direct
    /// dependencies to match, derived from
    /// `--prod` / `--dev` / `--no-optional`.
    pub include_direct: Vec<DependencyGroup>,
    /// Explicit dependency group flags passed on the CLI.
    pub explicit_groups: UpdateExplicitGroups,
    /// CLI-merged `supportedArchitectures`, forwarded to the install.
    pub supported_architectures: Option<pnpm_package_is_installable::SupportedArchitectures>,
    /// Sink notified for each resolved tarball package, and the source of
    /// the optional resolver-time [`PackageVersionGuard`]. `None` for a
    /// plain `pnpm update`; `pnpm audit --fix update` installs one
    /// whose guard rejects vulnerable versions so the resolver falls back
    /// to a safe one.
    ///
    /// [`PackageVersionGuard`]: pnpm_resolving_resolver_base::PackageVersionGuard
    pub resolution_observer: Option<Arc<dyn crate::ResolutionObserver>>,
}

/// The projects a recursive update runs over, and the selection that
/// narrows the install to them.
pub struct SelectedProjects<'s> {
    pub projects: &'s mut [pnpm_workspace::Project],
    pub project_dependencies: &'s indexmap::IndexMap<PathBuf, Vec<PathBuf>>,
    pub ordered_dirs: &'s [PathBuf],
    pub selected_dirs: &'s HashSet<PathBuf>,
    pub install_dirs: &'s HashSet<PathBuf>,
    pub active_manifest_is_standin: bool,
}

impl SelectedProjects<'_> {
    pub(crate) fn selection(&self) -> WorkspaceInstallSelection<'_> {
        WorkspaceInstallSelection {
            all_projects: self.projects,
            project_dependencies: self.project_dependencies,
            ordered_dirs: self.ordered_dirs,
            selected_dirs: self.selected_dirs,
            edited_dirs: None,
            install: crate::InstallTargets {
                dirs: self.install_dirs,
                direct_dependency_filter: None,
            },
            active_manifest_is_standin: self.active_manifest_is_standin,
            workspace_cycles: crate::PrecomputedWorkspaceCycles::Unknown,
        }
    }
}

/// Route the clients' warnings through the reporter.
fn begin<Reporter: self::Reporter>(update: UpdateOptions<'_>, owned: &UpdateResources) {
    update.http_client.set_warning_handler(pnpm_reporter::emit_global_warning::<Reporter>);
    owned.http_client_arc.set_warning_handler(pnpm_reporter::emit_global_warning::<Reporter>);
}

fn manifest_dir(manifest: &PackageManifest) -> &Path {
    manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir")
}

/// Where the update runs: the lockfile root, and the pnpmfile's
/// read-package hook when `--no-save` must show the resolver the manifests
/// as the hook rewrites them.
struct UpdateSite {
    workspace_root: PathBuf,
    read_package_hook: Option<ReadPackageHook>,
}

impl UpdateSite {
    fn find<Reporter: self::Reporter>(
        update: UpdateOptions<'_>,
        manifest: &PackageManifest,
    ) -> Result<Self, UpdateError> {
        let workspace_root =
            crate::install::lockfile_root_dir(update.config, manifest_dir(manifest))
                .map_err(UpdateError::FindWorkspaceDir)?;
        let read_package_hook = (!update.version.save && !update.config.ignore_pnpmfile)
            .then(|| update_read_package_hook::<Reporter>(&workspace_root, update.config))
            .transpose()?
            .flatten();
        Ok(Self { workspace_root, read_package_hook })
    }

    /// Where the workspace manifest's catalogs are written: the directory the
    /// preparation found them in, else the lockfile root.
    fn catalogs_dir<'d>(&'d self, prepared: Option<&'d Path>) -> &'d Path {
        prepared.unwrap_or(&self.workspace_root)
    }

    async fn hook_update_manifest(
        &self,
        update: UpdateOptions<'_>,
        manifest: &mut PackageManifest,
    ) -> Result<UnsavedManifests, UpdateError> {
        let mut hooked_paths = HashSet::new();
        if let Some((hook, log)) = self.read_package_hook.as_ref() {
            apply_read_package_hook_to_update_manifest(manifest, hook, log).await?;
            hooked_paths.insert(manifest.path().to_path_buf());
        }
        Ok(UnsavedManifests {
            hooked_paths,
            lockfile_specifiers: (!update.version.save).then(|| {
                vec![(manifest_dir(manifest).to_path_buf(), manifest.clone())]
            }),
        })
    }

    async fn hook_selected_manifests(
        &self,
        update: UpdateOptions<'_>,
        projects: &mut [pnpm_workspace::Project],
        manifest: &mut PackageManifest,
        selected_indices: &[usize],
    ) -> Result<UnsavedManifests, UpdateError> {
        let mut hooked_paths = HashSet::new();
        if let Some((hook, log)) = self.read_package_hook.as_ref() {
            hook_selected_manifests(projects, manifest, hook, log, &mut hooked_paths).await?;
        }
        Ok(UnsavedManifests {
            hooked_paths,
            lockfile_specifiers: (!update.version.save).then(|| {
                selected_indices
                    .iter()
                    .map(|&index| {
                        (projects[index].root_dir.clone(), projects[index].manifest.clone())
                    })
                    .collect()
            }),
        })
    }
}

#[cfg(test)]
mod tests;
