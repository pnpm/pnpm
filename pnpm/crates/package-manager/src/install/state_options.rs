use super::{
    ProjectMutation,
    WorkspaceInstallSelection,
};
use crate::RebuildOptions;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::{
    Config,
    NodeLinker,
};
use pnpm_lockfile::Lockfile;
use pnpm_modules_yaml::{
    IncludedDependencies,
    Modules,
};
use pnpm_package_manifest::PackageManifest;
use pnpm_resolving_resolver_base::ResolutionVerifier;
use pnpm_store_dir::VerifiedFileIntegrity;
use pnpm_workspace_state::WorkspaceState;
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

#[derive(Clone, Copy)]
pub(crate) struct CompletionMode<'a> {
    pub(crate) preview: Option<&'a std::sync::OnceLock<crate::InstallPreviewDiff>>,
    pub(crate) resolve_only: bool,
    pub(crate) dry_run: bool,
    pub(crate) peer_issues_sink_is_none: bool,
}

pub(crate) struct ApplyPriorState {
    pub(crate) lockfile: Option<Lockfile>,
    pub(crate) layout: Option<pnpm_modules_yaml::ModulesLayout>,
    pub(crate) metadata: Option<Modules>,
    pub(crate) is_inconsistent: bool,
    /// See [`RecordedWorkspace::moved`].
    pub(crate) tree_moved: bool,
    /// The workspace state the previous install left, read before this
    /// install removed it from disk.
    pub(crate) workspace_state: Option<Box<WorkspaceState>>,
    pub(crate) prune_direct_dependencies: bool,
}

impl ApplyPriorState {
    /// Whether the tree may differ from what its records say: it moved, or a
    /// later install stopped before it recorded the workspace state again.
    pub(crate) fn tree_is_unproven(&self) -> bool {
        self.tree_moved || (self.layout.is_some() && self.workspace_state.is_none())
    }
}

pub(crate) struct ApplyProjectSelection<'a> {
    pub(crate) importers: SelectedImporters<'a>,
    pub(crate) workspace_packages: Option<Arc<pnpm_resolving_resolver_base::WorkspacePackages>>,
    pub(crate) workspace_root: PathBuf,
    pub(crate) included: IncludedDependencies,
    pub(crate) node_linker: NodeLinker,
    pub(crate) filtered_install: bool,
    pub(crate) supported_architectures: Option<pnpm_package_is_installable::SupportedArchitectures>,
}

pub(crate) struct PendingProjectScripts<'a, 'selection> {
    pub(crate) mutation: ProjectMutation,
    pub(crate) manifest_dir: &'a Path,
    pub(crate) selection: Option<WorkspaceInstallSelection<'selection>>,
    pub(crate) rebuild: Option<RebuildOptions>,
    /// The root project's `preinstall` already ran ahead of resolution,
    /// so its run after linking starts at `install`.
    pub(crate) root_preinstall_ran: bool,
}

pub(crate) struct ApplyCompletionContext<'a> {
    pub(crate) prefix: String,
    pub(crate) workspace_manifest_dir: PathBuf,
    pub(crate) catalogs: Catalogs,
    pub(crate) catalog_context_present: bool,
    pub(crate) verified_file_integrity_baseline: VerifiedFileIntegrity,
    pub(crate) config: &'a Config,
    /// Whether the run may write the workspace state. See
    /// `InstallSaveOptions::workspace_state`.
    pub(crate) save_workspace_state: bool,
    /// Whether a person is at the terminal to answer for the run. See
    /// `RunMode::can_prompt`.
    pub(crate) can_prompt: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct LockfileWritePolicy {
    pub(crate) synthesized_from_current: bool,
    pub(crate) fast_updated: bool,
    pub(crate) save: bool,
}

pub(crate) struct ApplyResolutionState<'a> {
    pub(crate) existing_wanted: Option<&'a Lockfile>,
    pub(crate) loaded: Option<&'a Lockfile>,
    pub(crate) frozen: bool,
    pub(crate) trust_lockfile: bool,
    /// See `LoadedWorkspace::locked_registry_routes`.
    pub(crate) locked_registry_routes: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Clone, Copy)]
pub(crate) struct ModulesTreeContext<'a> {
    pub(crate) config: &'a Config,
    pub(crate) workspace_root: &'a Path,
    pub(crate) node_linker: NodeLinker,
    pub(crate) included: IncludedDependencies,
}

#[derive(Clone, Copy)]
pub(crate) struct PriorModulesState<'a> {
    pub(crate) layout: Option<&'a pnpm_modules_yaml::ModulesLayout>,
    pub(crate) metadata: Option<&'a Modules>,
    pub(crate) is_inconsistent: bool,
    pub(crate) filtered_install: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct CommittedLockfiles<'a> {
    pub(crate) materialized: Option<&'a Lockfile>,
    pub(crate) selected: Option<&'a Lockfile>,
    pub(crate) wanted: Option<&'a Lockfile>,
    /// `materialized` holds a graph `strictPeerDependencies` rejected; see
    /// [`pnpm_modules_yaml::Modules::rejected_by_strict_peers`].
    pub(crate) rejected: bool,
}

pub(crate) struct CommittedBuildState<'a> {
    pub(crate) ignored_builds: &'a [String],
    pub(crate) deferred_builds: Vec<String>,
    pub(crate) rebuild: Option<&'a RebuildOptions>,
}

#[derive(Clone, Copy)]
pub(crate) struct CommittedProjects<'a> {
    pub(crate) manifests: &'a [(PathBuf, &'a PackageManifest)],
    pub(crate) skipped: &'a crate::SkippedSnapshots,
    pub(crate) frozen: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct PeerIssueLockfiles<'a> {
    pub(crate) wanted: Option<&'a Lockfile>,
    pub(crate) fresh: Option<&'a Lockfile>,
    pub(crate) importer_ids: &'a HashSet<String>,
}

#[derive(Clone, Copy)]
pub(crate) struct ProjectScriptSelection<'a, 'selection> {
    pub(crate) mutation: ProjectMutation,
    pub(crate) manifest_dir: &'a Path,
    pub(crate) workspace: Option<&'a WorkspaceInstallSelection<'selection>>,
    pub(crate) rebuild: Option<&'a RebuildOptions>,
    pub(crate) include_dev: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct CompletionWorkspace<'a> {
    pub(crate) config: &'a Config,
    pub(crate) catalogs: Option<&'a Catalogs>,
    pub(crate) workspace_root: &'a Path,
    pub(crate) workspace_manifest_dir: &'a Path,
    pub(crate) project_manifests: &'a [(PathBuf, &'a PackageManifest)],
}

#[derive(Clone, Copy)]
pub(crate) struct SelectedLockfiles<'a> {
    pub(crate) fresh: Option<&'a Lockfile>,
    pub(crate) wanted: Option<&'a Lockfile>,
    pub(crate) current: Option<&'a Lockfile>,
}

#[derive(Clone, Copy)]
pub(crate) struct SelectedImporters<'a> {
    pub(crate) requested_ids: Option<&'a HashSet<String>>,
    pub(crate) real_ids: &'a HashSet<String>,
    /// The manifests after `packageExtensions` and `readPackage`, which the
    /// lockfile's importers are resolved from.
    pub(crate) manifests: &'a [(PathBuf, &'a PackageManifest)],
    pub(crate) declared_manifests: crate::DeclaredManifests<'a>,
    /// See [`crate::RepeatInstallManifests::workspace_projects`].
    pub(crate) workspace_projects: Option<&'a [(PathBuf, &'a PackageManifest)]>,
    pub(crate) ignore_manifest_check: bool,
}

pub(crate) struct LockfileVerificationInputs<'a, 'install> {
    pub(crate) verifiers: &'a [Arc<dyn ResolutionVerifier>],
    pub(crate) exotic_subdeps: &'a pnpm_lockfile_verification::ExoticSubdepsPolicy,
    pub(crate) source: Option<pnpm_lockfile_verification::LockfileCacheSource<'a>>,
    pub(crate) local_policy: pnpm_lockfile_verification::LocalResolutionPolicy,
    pub(crate) override_check: Option<crate::LockfileVerificationOverride<'install>>,
    pub(crate) trust_lockfile: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct InstallProjectMetadata<'a> {
    pub(crate) catalogs: &'a Catalogs,
    /// See [`SelectedImporters::manifests`].
    pub(crate) manifests: &'a [(PathBuf, &'a PackageManifest)],
    pub(crate) declared_manifests: crate::DeclaredManifests<'a>,
    /// See [`crate::RepeatInstallManifests::workspace_projects`].
    pub(crate) workspace_projects: Option<&'a [(PathBuf, &'a PackageManifest)]>,
    pub(crate) prefix: &'a str,
    pub(crate) workspace_packages: Option<&'a pnpm_resolving_resolver_base::WorkspacePackages>,
}

#[derive(Clone, Copy)]
pub(crate) struct RepeatInstallPolicy<'a> {
    pub(crate) frozen: bool,
    pub(crate) filtered: bool,
    pub(crate) disable_optimistic_check: bool,
    pub(crate) supported_architectures:
        Option<&'a pnpm_package_is_installable::SupportedArchitectures>,
    pub(crate) rebuild: Option<&'a RebuildOptions>,
    pub(crate) effective_node_version: Option<&'a str>,
}

#[derive(Clone, Copy)]
pub(crate) struct PreparedLockfiles<'a> {
    pub(crate) wanted: Option<&'a Lockfile>,
    pub(crate) current: Option<&'a Lockfile>,
    pub(crate) importer_ids: Option<&'a HashSet<String>>,
}

#[derive(Clone, Copy)]
pub(crate) struct PruneEligibility {
    pub(crate) resolve_only: bool,
    pub(crate) is_inconsistent: bool,
    pub(crate) filtered_install: bool,
}

/// What the last install recorded about the workspace, against the projects
/// the tree holds now.
#[derive(Clone, Copy)]
pub(crate) struct RecordedWorkspace<'a> {
    pub(crate) state: Option<&'a WorkspaceState>,
    /// A known or potentially moved tree, where moves are supported
    /// ([`crate::install::tree_may_move`]). No current project is one `state`
    /// records, or an existing tree has no readable state to prove its origin.
    /// Its bins may still name where it was.
    pub(crate) moved: bool,
    pub(crate) projects: &'a [(PathBuf, &'a PackageManifest)],
    /// The projects whose commands the importers link, per
    /// [`crate::RepeatInstallManifests::workspace_projects`].
    pub(crate) bin_projects: &'a [(PathBuf, &'a PackageManifest)],
}

impl RecordedWorkspace<'_> {
    pub(crate) fn changes(&self, config: &Config) -> PriorTreeChanges {
        PriorTreeChanges {
            moved: self.moved,
            side_effects_cache_key_changed:
                !crate::install_state::recorded_side_effects_cache_key_matches(self.state, config),
        }
    }
}

/// How the installed tree differs from the one this install produces, in
/// ways neither the lockfile nor `.modules.yaml` shows.
#[derive(Clone, Copy)]
pub(crate) struct PriorTreeChanges {
    /// See [`RecordedWorkspace::moved`].
    pub(crate) moved: bool,
    /// The linked builds were made under another `sideEffectsCache.key`.
    pub(crate) side_effects_cache_key_changed: bool,
}

/// Why a run materializes no `node_modules`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolveOnly {
    /// `--lockfile-only` or `--dry-run`: nothing is fetched either.
    LockfileOnly,
    /// `enableModulesDir: false`: the registry packages the host can install
    /// are fetched into the store.
    /// See `RunMode::fetches_into_store` in the run module.
    FetchIntoStore,
}
