use crate::{
    BuildVerifiersError,
    InstallFrozenLockfileError,
    InstallWithFreshLockfileError,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_catalogs_config::InvalidCatalogsConfigurationError;
use pnpm_catalogs_resolver::CatalogResolutionError;
use pnpm_cmd_shim::LinkBinsError;
use pnpm_executor::LifecycleScriptError;
use pnpm_lockfile::{
    LoadLockfileError,
    SaveLockfileError,
    StalenessReason,
};
use pnpm_lockfile_verification::VerifyError;
use pnpm_modules_yaml::{
    ReadModulesError,
    WriteModulesError,
};
use std::path::PathBuf;

pub(super) fn map_frozen_lockfile_error(error: InstallFrozenLockfileError) -> InstallError {
    match error {
        InstallFrozenLockfileError::LockfileVerification(verify_error) => {
            InstallError::LockfileVerification(verify_error)
        }
        #[cfg(not(feature = "runtime-provisioning"))]
        InstallFrozenLockfileError::RuntimeProvisioningUnavailable { alias } => {
            InstallError::RuntimeProvisioningUnavailable { alias }
        }
        other => InstallError::FrozenLockfile(Box::new(other)),
    }
}
pub(super) fn map_fresh_lockfile_error(error: InstallWithFreshLockfileError) -> InstallError {
    match error {
        InstallWithFreshLockfileError::LockfileVerification(verify_error) => {
            InstallError::LockfileVerification(verify_error)
        }
        InstallWithFreshLockfileError::StrictPeerDependencies(error) => *error,
        other => InstallError::WithFreshLockfile(Box::new(other)),
    }
}
/// Error type of [`Install`](crate::Install).
#[derive(Debug, Display, Error, Diagnostic)]
pub enum InstallError {
    #[diagnostic(code(ERR_PNPM_SECURITY_SCANNER))]
    SecurityScanner(#[error(not(source))] String),

    #[diagnostic(transparent)]
    RegisterProject(#[error(source)] pnpm_store_dir::RegisterProjectError),

    #[display(
        "Failed to create the modules directory at {dir:?} to register it in the store: {error}"
    )]
    #[diagnostic(code(ERR_PNPM_CREATE_MODULES_DIR))]
    CreateModulesDirForRegistry {
        dir: std::path::PathBuf,
        #[error(source)]
        error: std::io::Error,
    },

    #[display("Failed to create the store loader directory at {dir:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_CREATE_STORE_LOADER_DIR))]
    CreateStoreLoaderDir {
        dir: std::path::PathBuf,
        #[error(source)]
        error: std::io::Error,
    },

    #[diagnostic(transparent)]
    StoreLock(#[error(source)] pnpm_store_dir::StoreLockError),

    #[diagnostic(transparent)]
    SideEffectsCacheKey(#[error(source)] pnpm_deps_restorer::SideEffectsCacheKeyError),

    /// A path named by the `pnpmfile` setting is not on disk. pnpm reports the
    /// same code and message from `requireHooks`.
    #[diagnostic(code(ERR_PNPM_PNPMFILE_NOT_FOUND))]
    MissingPnpmfile(#[error(not(source))] pnpm_hooks::finder::MissingPnpmfileError),
    #[display(
        "Headless installation requires a pnpm-lock.yaml file, but none was found. Run `pnpm install` without --frozen-lockfile to create one."
    )]
    #[diagnostic(code(ERR_PNPM_NO_LOCKFILE))]
    NoLockfile,

    /// A frozen install may neither pick a side of a Git conflict nor install
    /// a merge the lockfile does not record.
    #[display(
        "Cannot perform a frozen installation because the lockfile in {} has merge conflicts",
        lockfile_dir.display()
    )]
    #[diagnostic(
        code(ERR_PNPM_LOCKFILE_MERGE_CONFLICT),
        help(
            r#"Run "pnpm install --no-frozen-lockfile" to merge the conflicts, then review and commit pnpm-lock.yaml"#
        )
    )]
    LockfileMergeConflict { lockfile_dir: std::path::PathBuf },

    #[display(
        "Cannot update {dependency} for missing project {project}. The lockfile does not record the project's name and version or the dependency's original range before overrides. Check out {project} or run the install in a full checkout."
    )]
    #[diagnostic(code(ERR_PNPM_MISSING_PROJECT_OVERRIDE))]
    MissingProjectOverride { project: String, dependency: String },

    /// The command stops at the first failure, and the install of another
    /// workspace project, such as one this project depends on, failed before
    /// this one linked. The command reports that failure, which is recorded
    /// before this one.
    #[display("The install stopped at another workspace project's failure")]
    WorkspaceDependencyFailed,

    /// A `packageExtensions` selector the freshness gates could not parse.
    /// The resolver reports the same error; this reaches it first because
    /// the gates apply the extensions before deciding whether to resolve.
    #[diagnostic(transparent)]
    InvalidPackageExtensionSelector(#[error(source)] crate::InvalidPackageExtensionSelector),

    // The errors below mirror pnpm's `validateModules`: a
    // non-plain-install mutation refuses to touch a modules directory
    // whose recorded layout disagrees with the current config.
    #[display(
        r#"This modules directory was created using a different hoist-pattern value. Run "pnpm install" to recreate the modules directory."#
    )]
    #[diagnostic(code(ERR_PNPM_HOIST_PATTERN_DIFF))]
    HoistPatternDiff,

    #[display(
        r#"This modules directory was created using a different public-hoist-pattern value. Run "pnpm install" to recreate the modules directory."#
    )]
    #[diagnostic(code(ERR_PNPM_PUBLIC_HOIST_PATTERN_DIFF))]
    PublicHoistPatternDiff,

    #[display(
        r#"This modules directory was created using a different virtual-store-dir-max-length value. Run "pnpm install" to recreate the modules directory."#
    )]
    #[diagnostic(code(ERR_PNPM_VIRTUAL_STORE_DIR_MAX_LENGTH_DIFF))]
    VirtualStoreDirMaxLengthDiff,

    /// pnpm-only: upstream keeps such a tree on a mutation and leaves the
    /// previous linker's packages behind.
    #[display(
        r#"This modules directory was created using a different node-linker value. Run "pnpm install" to recreate the modules directory."#
    )]
    #[diagnostic(code(ERR_PNPM_NODE_LINKER_DIFF))]
    NodeLinkerDiff,

    #[display(
        "The current version of pnpm is not compatible with the available node_modules structure"
    )]
    #[diagnostic(
        code(ERR_PNPM_MODULES_BREAKING_CHANGE),
        help("node_modules path: {modules_dir}\n\nRun pnpm install to recreate node_modules.")
    )]
    ModulesBreakingChange {
        #[error(not(source))]
        modules_dir: String,
    },

    #[display("Unexpected store location")]
    #[diagnostic(
        code(ERR_PNPM_UNEXPECTED_STORE),
        help(
            "The dependencies at \"{modules_dir}\" are currently linked from the store at \"{expected_store_path}\".\n\npnpm now wants to use the store at \"{actual_store_path}\" to link dependencies.\n\nIf you want to use the new store location, reinstall your dependencies with \"pnpm install\".\n\nYou may change the global store location by running \"pnpm config set store-dir <dir> --global\".\n(This error may happen if the node_modules was installed with a different major version of pnpm)"
        )
    )]
    UnexpectedStore { expected_store_path: String, actual_store_path: String, modules_dir: String },

    #[display("Unexpected virtual store location")]
    #[diagnostic(
        code(ERR_PNPM_UNEXPECTED_VIRTUAL_STORE),
        help(
            "The dependencies at \"{modules_dir}\" are currently symlinked from the virtual store directory at \"{expected}\".\n\npnpm now wants to use the virtual store at \"{actual}\" to link dependencies from the store.\n\nIf you want to use the new virtual store location, reinstall your dependencies with \"pnpm install\".\n\nYou may change the virtual store location by changing the value of the virtual-store-dir config."
        )
    )]
    UnexpectedVirtualStore { expected: String, actual: String, modules_dir: String },

    #[diagnostic(transparent)]
    WithFreshLockfile(#[error(source)] Box<InstallWithFreshLockfileError>),

    #[diagnostic(transparent)]
    LinkManifestLinkDeps(#[error(source)] crate::LinkManifestLinkDepsError),

    /// pnpm's `ERR_PNPM_IGNORED_BUILDS`: with `strictDepBuilds` on (the
    /// default), an install that blocked any dependency build script
    /// fails so the user explicitly approves the builds. The package
    /// list is the sorted set of `name@version` keys whose scripts were
    /// ignored; the `help` hint matches pnpm's.
    #[display("Ignored build scripts: {}", package_names.join(", "))]
    #[diagnostic(
        code(ERR_PNPM_IGNORED_BUILDS),
        help(
            r#"Run "pnpm approve-builds" to pick which dependencies should be allowed to run scripts."#
        )
    )]
    IgnoredBuilds {
        #[error(not(source))]
        package_names: Vec<String>,
    },

    /// `enableModulesDir: false` fetches the lockfile's packages into the
    /// store, and an entry could not be staged or a download failed.
    #[diagnostic(transparent)]
    StoreFetch(#[error(source)] Box<crate::StoreFetchError>),

    /// `enableModulesDir: false` waited for the tarballs the resolver
    /// prefetched, and some of those downloads failed.
    #[display("Fetching {} package(s) into the store failed: {}", tarballs.len(), tarballs.join(", "))]
    #[diagnostic(code(ERR_PNPM_STORE_FETCH_FAILED))]
    StoreFetchFailed {
        #[error(not(source))]
        tarballs: Vec<String>,
    },

    /// pnpm's `ERR_PNPM_PEER_DEP_ISSUES`: with `strictPeerDependencies`
    /// on, an install whose resolution left unmet peers behind links
    /// `node_modules` and then fails, the same way `IgnoredBuilds` does.
    /// It saves no `pnpm-lock.yaml` and drops the workspace state, so the
    /// next install resolves again. `rendered` carries the block deferred
    /// to the CLI; `None` means the selected reporter has already handled
    /// it.
    #[display("Unmet peer dependencies")]
    #[diagnostic(code(ERR_PNPM_PEER_DEP_ISSUES))]
    PeerDependencyIssues {
        #[error(not(source))]
        rendered: Option<String>,
    },

    /// A custom resolver hook failed (loading the pnpmfile's resolvers
    /// or running `shouldRefreshResolution`) while deciding whether the
    /// frozen-path optimization may run. A throwing hook aborts the
    /// install.
    #[diagnostic(code(ERR_PNPM_PNPMFILE_FAIL))]
    CustomResolverForceResolve(#[error(not(source))] pnpm_hooks::HookError),

    /// The pnpmfile's `readPackage` hook threw while transforming a
    /// workspace project's own manifest.
    #[diagnostic(code(ERR_PNPM_PNPMFILE_FAIL))]
    ReadPackageHook(#[error(not(source))] pnpm_hooks::HookError),

    #[diagnostic(code(ERR_PNPM_BAD_READ_PACKAGE_HOOK_RESULT))]
    BadReadPackageHookResult(#[error(not(source))] pnpm_hooks::HookError),

    #[diagnostic(code(ERR_PNPM_PNPMFILE_FAIL))]
    PreResolutionHook(#[error(not(source))] pnpm_hooks::HookError),

    #[display("Failed to serialize a lockfile for the preResolution hook: {_0}")]
    #[diagnostic(code(ERR_PNPM_PRE_RESOLUTION_SERIALIZE))]
    PreResolutionSerialize(#[error(source)] serde_json::Error),

    /// The `preResolution` hook changed a lockfile object into something
    /// that is not a lockfile.
    #[display(
        "The preResolution hook left {field} in a shape that is not a valid lockfile: {error}"
    )]
    #[diagnostic(code(ERR_PNPM_BAD_PRE_RESOLUTION_HOOK_RESULT))]
    BadPreResolutionHookResult {
        field: &'static str,
        #[error(source)]
        error: serde_json::Error,
    },

    #[diagnostic(transparent)]
    FrozenLockfile(#[error(source)] Box<InstallFrozenLockfileError>),

    #[cfg(not(feature = "runtime-provisioning"))]
    #[display("Runtime provisioning is not enabled in this build for {alias}")]
    #[diagnostic(code(ERR_PNPM_RUNTIME_PROVISIONING_UNAVAILABLE))]
    RuntimeProvisioningUnavailable {
        #[error(not(source))]
        alias: String,
    },

    #[diagnostic(transparent)]
    LocalTarballIntegrity(#[error(source)] pnpm_tarball::TarballError),

    /// A pre-resolution lifecycle hook (`pnpm:devPreinstall` or root
    /// `preinstall`) failed before resolution and materialization began.
    #[diagnostic(transparent)]
    PreResolutionLifecycleScript(#[error(source)] LifecycleScriptError),

    /// A workspace project's own lifecycle script
    /// (preinstall/install/postinstall/preprepare/prepare/postprepare)
    /// exited non-zero. Unlike a dependency build failure (which
    /// `BuildModules` can swallow for optional deps) a project script
    /// failure always fails the install, matching pnpm.
    #[diagnostic(transparent)]
    ProjectLifecycleScript(#[error(source)] LifecycleScriptError),

    #[diagnostic(transparent)]
    ProjectBinLink(#[error(source)] LinkBinsError),

    #[diagnostic(transparent)]
    SyncInjectedDeps(#[error(source)] pnpm_injected_deps_syncer::SyncInjectedDepsError),

    #[display("Failed to create the workspace lifecycle scheduler: {_0}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_LIFECYCLE_THREAD_POOL))]
    ProjectLifecycleThreadPool(#[error(source)] std::io::Error),

    #[display("Unable to determine lifecycle order for workspace projects: {projects}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_LIFECYCLE_ORDER))]
    ProjectLifecycleOrder { projects: String },

    #[diagnostic(transparent)]
    WriteModules(#[error(source)] WriteModulesError),

    #[diagnostic(transparent)]
    AgentSkills(#[error(source)] crate::AgentSkillsError),

    #[diagnostic(transparent)]
    ResyncAgentSkills(#[error(source)] crate::ResyncAgentSkillsError),

    /// A filtered install rewrites `.modules.yaml` from the selected
    /// projects' state merged over the previous file's. Without the
    /// previous contents the rewrite would drop every unselected
    /// project's `pendingBuilds` / `ignoredBuilds` / `injectedDeps`, so an
    /// unreadable file fails the install instead of silently pruning it.
    #[diagnostic(transparent)]
    ReadModules(#[error(source)] ReadModulesError),

    /// Surfaces a `pnpm-lock.yaml` read or parse failure from the
    /// deferred load that runs once the repeat-install fast path has
    /// passed on the install (see [`MaybeLazyLockfile`](pnpm_lockfile::MaybeLazyLockfile)).
    #[diagnostic(transparent)]
    LoadWantedLockfile(#[error(source)] LoadLockfileError),

    /// Surfaces a failure to persist the current lockfile so the next
    /// install can diff against it. A best-effort warn would let
    /// silent disk-full or permission issues compound across installs;
    /// fail the install instead.
    #[diagnostic(transparent)]
    SaveCurrentLockfile(#[error(source)] SaveLockfileError),

    /// Surfaces a failure to persist `pnpm-lock.yaml` after the
    /// `cache+node_modules` shortcut regenerated it from the
    /// materialized snapshot at `<install_state_dir>/lock.yaml`.
    #[diagnostic(transparent)]
    SaveWantedLockfile(#[error(source)] SaveLockfileError),

    /// Surfaces a failure to delete the per-branch lockfiles an install
    /// under `mergeGitBranchLockfiles` has just folded into
    /// `pnpm-lock.yaml`. Leaving them behind would make the next install
    /// merge the same resolutions again.
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_CLEAN_GIT_BRANCH_LOCKFILES))]
    #[display("Failed to remove the git branch lockfiles: {_0}")]
    CleanGitBranchLockfiles(#[error(source)] std::io::Error),

    /// The workspace state at `path` could not be removed before the install
    /// changed `node_modules`. Left in place, it would vouch for a tree the
    /// install may not finish.
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_REMOVE_WORKSPACE_STATE))]
    #[display("Failed to remove {}: {error}", dunce::simplified(path).display())]
    RemoveWorkspaceState {
        path: PathBuf,
        #[error(source)]
        error: std::io::Error,
    },

    #[diagnostic(transparent)]
    UnmatchedDependencySelector(#[error(source)] crate::UnmatchedDependencySelector),

    /// An entry could not be removed while the install was clearing the
    /// modules directory. `path` is that entry: the file or directory
    /// the user has to act on.
    // This variant and `ReadModulesDir` render their path through
    // `dunce::simplified` and `Display` rather than `{path:?}`: the
    // purge walks a canonicalized modules directory, so `Debug` would
    // print the verbatim prefix and escape every separator.
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_REMOVE_MODULES_DIR))]
    #[display(
        "Failed to remove {} from the modules directory: {error}",
        dunce::simplified(path).display()
    )]
    RemoveModulesDir {
        path: PathBuf,
        #[error(source)]
        error: std::io::Error,
    },

    /// The modules directory at `path` could not be listed, so the
    /// install cannot tell what is left in it. Shares the code of
    /// [`InstallError::RemoveModulesDir`] because both mean the same
    /// thing to a user: the modules directory could not be cleared.
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_REMOVE_MODULES_DIR))]
    #[display(
        "Failed to read the modules directory at {}: {error}",
        dunce::simplified(path).display()
    )]
    ReadModulesDir {
        path: PathBuf,
        #[error(source)]
        error: std::io::Error,
    },

    /// Surfaces a failure while removing the direct-dep links an
    /// `included` drift excluded, the non-destructive counterpart of
    /// the purge. See [`crate::prune_direct_deps_excluded_by_groups`].
    #[diagnostic(transparent)]
    PruneDirectDeps(#[error(source)] crate::PruneDirectDepsError),

    /// `pnpm-lock.yaml` doesn't match the on-disk `package.json` for
    /// the project being installed. `ERR_PNPM_OUTDATED_LOCKFILE`:
    /// the user (or CI) edited the manifest without regenerating the
    /// lockfile, and a frozen install would silently produce the
    /// wrong shape of `node_modules`. Fail the install instead.
    #[display(
        "Cannot install with \"frozen-lockfile\" because pnpm-lock.yaml is not up to date with package.json.\n\n  Failure reason:\n  {reason}"
    )]
    #[diagnostic(
        code(ERR_PNPM_OUTDATED_LOCKFILE),
        help(
            "Regenerate the lockfile with `pnpm install --lockfile-only` so that pnpm-lock.yaml reflects the current package.json, then re-run `pnpm install --frozen-lockfile`."
        )
    )]
    OutdatedLockfile { reason: StalenessReason },

    /// A setting the lockfile records no longer matches the one the
    /// current install resolved, `overrides`, `patchedDependencies`,
    /// `catalogs`, and the rest of pnpm's `getOutdatedLockfileSetting`
    /// set. Distinct from [`InstallError::OutdatedLockfile`], which is
    /// drift between the lockfile and `package.json`: naming the one
    /// setting that changed is more actionable than dumping the diff,
    /// and it is the code pnpm reports.
    #[display(
        r#"Cannot proceed with the frozen installation. The current "{setting}" configuration doesn't match the value found in the lockfile"#
    )]
    #[diagnostic(
        code(ERR_PNPM_LOCKFILE_CONFIG_MISMATCH),
        help(r#"Update your lockfile using "pnpm install --no-frozen-lockfile""#)
    )]
    LockfileConfigMismatch { setting: &'static str },

    /// The lockfile's `(patch_hash=...)` depPath suffixes disagree with
    /// its own `patchedDependencies` map. Distinct from
    /// [`InstallError::LockfileConfigMismatch`], which is the lockfile
    /// disagreeing with the *configuration*: no configuration change
    /// repairs this one, so the fix quoted is a re-resolve rather than a
    /// setting to look at.
    #[display(
        r#"Cannot proceed with the frozen installation. The lockfile records dependency paths whose patch hashes disagree with its own "patchedDependencies""#
    )]
    #[diagnostic(
        code(ERR_PNPM_INCONSISTENT_PATCH_HASH),
        help(
            r#"The lockfile disagrees with itself, which usually means it was hand-edited or a merge conflict was incorrectly resolved. Repair your lockfile using "pnpm install --no-frozen-lockfile""#
        )
    )]
    InconsistentPatchHash,

    /// The lockfile's `(patch_hash=...)` depPath suffixes could not be checked
    /// against its own `patchedDependencies`. A frozen install cannot
    /// re-resolve to settle the question, and installing from a lockfile whose
    /// patches are unverified is what this check exists to prevent.
    #[display(
        r#"Cannot proceed with the frozen installation. The lockfile's patch hashes cannot be checked against its own "patchedDependencies""#
    )]
    #[diagnostic(
        code(ERR_PNPM_UNCHECKABLE_PATCH_HASH),
        help(
            r#"The lockfile has a malformed patch hash, or is missing a package version or a usable "patchedDependencies" entry that checking needs. Repair your lockfile using "pnpm install --no-frozen-lockfile""#
        )
    )]
    UncheckablePatchHash,

    /// `--frozen-lockfile` was requested against a lockfile whose
    /// `importers` map has no entry for the root project. Distinct
    /// from `NoLockfile` (file missing); here the file exists but
    /// doesn't describe the project being installed.
    #[display(
        r#"Cannot install with "frozen-lockfile" because pnpm-lock.yaml has no `importers["{importer_id}"]` entry. Regenerate the lockfile with `pnpm install --lockfile-only`."#
    )]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_NO_IMPORTER))]
    NoImporter { importer_id: String },

    /// Two flags that cannot both hold: a frozen install never rewrites
    /// `pnpm-lock.yaml`, which is the only thing `--update-checksums`
    /// does. Not to be confused with pnpm's
    /// `ERR_PNPM_FROZEN_LOCKFILE_WITH_OUTDATED_LOCKFILE`, which is a
    /// stale lockfile under `--frozen-lockfile` and lives in
    /// `pnpm_env_installer`.
    #[display(
        "Cannot use --frozen-lockfile together with --update-checksums: frozen installs never rewrite pnpm-lock.yaml, but --update-checksums exists to do exactly that."
    )]
    #[diagnostic(code(ERR_PNPM_CONFIG_CONFLICT_FROZEN_LOCKFILE_WITH_UPDATE_CHECKSUMS))]
    FrozenLockfileWithUpdateChecksums,

    #[diagnostic(transparent)]
    FindWorkspaceDir(#[error(source)] pnpm_workspace::FindWorkspaceDirError),

    /// Reading `pnpm-workspace.yaml` to extract its `catalog` /
    /// `catalogs` sections failed.
    #[diagnostic(transparent)]
    ReadWorkspaceManifest(#[error(source)] pnpm_workspace::ReadWorkspaceManifestError),

    /// `pnpm-workspace.yaml` defined the `default` catalog twice
    /// (once via the top-level `catalog:` field and once via
    /// `catalogs.default`).
    #[diagnostic(transparent)]
    InvalidCatalogsConfiguration(#[error(source)] InvalidCatalogsConfigurationError),

    #[diagnostic(transparent)]
    CatalogResolution(#[error(source)] CatalogResolutionError),

    #[diagnostic(transparent)]
    FindWorkspaceProjects(#[error(source)] pnpm_workspace::FindWorkspaceProjectsError),

    #[diagnostic(transparent)]
    InvalidProjectManifest(#[error(source)] pnpm_package_manifest::PackageManifestError),

    #[diagnostic(transparent)]
    SaveProjectManifest(#[error(source)] pnpm_package_manifest::PackageManifestError),

    /// `disallowWorkspaceCycles` and the projects this install covers
    /// depend on each other in a cycle.
    #[diagnostic(transparent)]
    CyclicWorkspaceDependencies(
        #[error(source)] crate::workspace_cycles::CyclicWorkspaceDependenciesError,
    ),

    /// Building the verifier list from config rejected a
    /// `minimumReleaseAgeExclude` or `trustPolicyExclude` pattern.
    /// The `INVALID_MINIMUM_RELEASE_AGE_EXCLUDE` /
    /// `INVALID_TRUST_POLICY_EXCLUDE` codes; the inner diagnostic
    /// carries the offending pattern.
    #[diagnostic(transparent)]
    BuildVerifiers(#[error(source)] BuildVerifiersError),

    /// The lockfile-verification gate rejected one or more lockfile
    /// entries, the lockfile contains versions weaker than the
    /// active `minimumReleaseAge` / `trustPolicy='no-downgrade'`
    /// policies allow. Transparent so the inner miette code
    /// (`MINIMUM_RELEASE_AGE_VIOLATION`, `TRUST_DOWNGRADE`,
    /// `LOCKFILE_RESOLUTION_VERIFICATION`) is what the user sees.
    #[diagnostic(transparent)]
    LockfileVerification(#[error(source)] VerifyError),

    /// Surfaces a failure to record the `allowBuilds` placeholders for the
    /// builds this install ignored. Fatal rather than silent: the install
    /// is about to tell the user to decide those builds, and a message
    /// pointing at a file that was never written is worse than no message.
    #[diagnostic(transparent)]
    ScaffoldAllowBuilds(
        #[error(source)] pnpm_workspace_manifest_writer::UpdateWorkspaceManifestError,
    ),

    /// Surfaces a failure from post-install pruning of policy and build
    /// entries in `pnpm-workspace.yaml`.
    #[diagnostic(transparent)]
    WriteWorkspaceManifest(#[error(source)] crate::catalog_cleanup::WriteWorkspaceCatalogsError),

    /// Surfaces a failure to persist `node_modules/.package-map.json`,
    /// the package-map metadata Node consumes when the user opts into
    /// `--experimental-package-map`.
    #[display("Failed to write node_modules/.package-map.json: {_0}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_WRITE_PACKAGE_MAP))]
    WritePackageMap(#[error(source)] crate::WritePackageMapError),

    /// A value in `pnpm.overrides` couldn't be parsed, the selector
    /// key isn't a recognizable package name, or the override value
    /// uses the `catalog:` protocol (which pacquet doesn't support
    /// yet). The `ERR_PNPM_INVALID_SELECTOR` and
    /// `ERR_PNPM_CATALOG_IN_OVERRIDES` codes.
    #[diagnostic(transparent)]
    InvalidOverrides(#[error(source)] pnpm_config_parse_overrides::ParseOverridesError),

    /// `--lockfile-only` was requested together with `lockfile: false`
    /// (pnpm's `useLockfile: false`). There is nothing left to do (the
    /// only output `--lockfile-only` produces is the lockfile, and that
    /// write is disabled) so the combination is a user-config conflict
    /// rather than a silent no-op. The
    /// `ERR_PNPM_CONFIG_CONFLICT_LOCKFILE_ONLY_WITH_NO_LOCKFILE` error.
    #[display("Cannot generate a pnpm-lock.yaml because lockfile is set to false")]
    #[diagnostic(code(ERR_PNPM_CONFIG_CONFLICT_LOCKFILE_ONLY_WITH_NO_LOCKFILE))]
    ConfigConflictLockfileOnlyWithNoLockfile,

    #[display(
        "supportedArchitectures.fetch target current ({host}) is outside supportedArchitectures.resolve"
    )]
    #[diagnostic(code(ERR_PNPM_UNSUPPORTED_PLATFORM))]
    UncoveredFetchHost { host: String },

    /// `--force` was requested together with `frozenStore`. Force
    /// re-imports packages into the store, which `frozenStore` opens
    /// read-only, so the combination cannot proceed.
    #[display(
        "Cannot use force together with frozenStore: --force re-imports packages into the store, which is opened read-only when frozenStore is enabled"
    )]
    #[diagnostic(code(ERR_PNPM_CONFIG_CONFLICT_FROZEN_STORE_WITH_FORCE))]
    ConfigConflictFrozenStoreWithForce,

    /// `virtualStoreOnly` was requested with `enableModulesDir: false`
    /// while the global virtual store is off. The standard virtual
    /// store lives at `node_modules/.pnpm`, so suppressing
    /// `node_modules` leaves nowhere to populate. The global virtual
    /// store lives outside the project, which is why enabling it makes
    /// the same combination legal.
    #[display(
        "Cannot use virtualStoreOnly when enableModulesDir is false (the standard virtual store requires node_modules/.pnpm)"
    )]
    #[diagnostic(code(ERR_PNPM_CONFIG_CONFLICT_VIRTUAL_STORE_ONLY_WITH_NO_MODULES_DIR))]
    ConfigConflictVirtualStoreOnlyWithNoModulesDir,
}

impl From<pnpm_hooks::HookError> for InstallError {
    fn from(err: pnpm_hooks::HookError) -> Self {
        match err {
            pnpm_hooks::HookError::BadReadPackageResult { .. } => {
                Self::BadReadPackageHookResult(err)
            }
            _ => Self::ReadPackageHook(err),
        }
    }
}

impl From<pnpm_deps_restorer::EnrichLocalPolicyError> for InstallError {
    fn from(err: pnpm_deps_restorer::EnrichLocalPolicyError) -> Self {
        match err {
            pnpm_deps_restorer::EnrichLocalPolicyError::PnpmfileHook(err) => {
                Self::ReadPackageHook(err)
            }
            pnpm_deps_restorer::EnrichLocalPolicyError::InvalidPackageExtensionSelector(err) => {
                Self::InvalidPackageExtensionSelector(err)
            }
        }
    }
}

/// Hold back an [`InstallError::IgnoredBuilds`] verdict so the calling
/// command can finish writing `package.json` and `pnpm-workspace.yaml`
/// before it aborts: the install materialized the tree, and pnpm reports
/// the blocked builds only after both writes (`handleIgnoredBuilds` in
/// `installDeps`). The returned error is the caller's to raise once those
/// writes are done.
///
/// Every other error propagates straight away and leaves the manifests
/// untouched, matching pnpm, which throws those from inside the install
/// itself, before it reaches the writes.
pub fn defer_ignored_builds(
    outcome: Result<(), InstallError>,
) -> Result<Option<InstallError>, InstallError> {
    match outcome {
        Ok(()) => Ok(None),
        Err(error @ InstallError::IgnoredBuilds { .. }) => Ok(Some(error)),
        Err(error) => Err(error),
    }
}
