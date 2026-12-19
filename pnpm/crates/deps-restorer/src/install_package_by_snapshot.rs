pub(crate) use runtime::fetch_binary_with_release_fallback;
pub use runtime::{
    binary_store_index_key,
    host_platform_selector,
    installed_binary_store_index_keys,
    runtime_platform_selector,
};
pub use tarball_resolution::{
    local_file_tarball_install_url,
    tarball_url_and_integrity,
    unverified_fetch_is_allowed,
};

pub(crate) use fetch::walk_directory;

pub(crate) fn running_pnpm_execpath() -> Option<&'static std::path::Path> {
    PNPM_EXECPATH.as_deref()
}

/// How a git-hosted package's prepare scripts run under `config`.
#[must_use]
pub fn git_prepare_script_options(
    config: &pnpm_config::Config,
) -> pnpm_git_fetcher::PrepareScriptOptions<'_> {
    pnpm_git_fetcher::PrepareScriptOptions {
        ignore: config.ignore_scripts,
        unsafe_perm: config.unsafe_perm,
        user_agent: Some(&config.user_agent),
        shell: None,
        node_execpath: None,
        npm_execpath: None,
        running_pnpm: pnpm_git_fetcher::RunningPnpm {
            execpath: running_pnpm_execpath(),
            pm_on_fail: config.pm_on_fail.map(pnpm_config::PmOnFail::as_str),
        },
    }
}

mod built_tool;
mod crate_tool;
mod fetch;
mod pypi_tool;

mod runtime;

mod tarball_resolution;

use crate::CreateVirtualDirError;
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_directory_fetcher::DirectoryFetcherError;
use pnpm_git_fetcher::GitFetcherError;
use pnpm_lockfile::{
    PackageKey,
    PackageMetadata,
    PlatformSelector,
};
use pnpm_package_manifest::PackageBin;
use pnpm_tarball::TarballError;
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    path::PathBuf,
    sync::{
        Arc,
        LazyLock,
    },
};

/// The running pnpm.
///
/// `None` when the executable is something other than pnpm itself: the
/// Node.js addon runs this code inside `node`. Each use falls back as its
/// own documentation says.
static PNPM_EXECPATH: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let path = pnpm_executor::current_pnpm_exe().ok()?;
    let stem = path.file_stem()?.to_str()?;
    (stem == "pnpm").then_some(path)
});

/// Downloads a package tarball, extracts it, installs it to a virtual
/// dir, then creates the symlink layout for the package. CAS file
/// import and symlink creation run concurrently via `rayon::join`
/// inside [`CreateVirtualDirBySnapshot::run`](crate::CreateVirtualDirBySnapshot::run).
///
/// Holds only what every snapshot of one install shares (the clients,
/// the store handles, the layout, the policies) so it is built once
/// and each snapshot is passed to [`Self::run`].
#[derive(Clone, Copy)]
pub struct InstallPackageBySnapshot<'a> {
    pub fetching: crate::SnapshotFetchContext<'a>,
    pub ctx: &'a crate::InstallContext<'a>,
    /// Snapshots the installability pass ruled out on this host.
    pub skipped: &'a crate::SkippedSnapshots,
    /// The entries of the lockfile being installed, which hold the
    /// environment of a Python tool.
    pub packages: &'a HashMap<PackageKey, PackageMetadata>,
    pub include_optional_dependencies: bool,
    /// Platform triple used to select a runtime archive. This is the host
    /// triple unless `supportedArchitectures` targets another platform.
    pub runtime_platform_selector: &'a PlatformSelector,
    /// When `true`, return the fetched CAS paths without populating the
    /// virtual-store slot ([`CreateVirtualDirBySnapshot`](crate::CreateVirtualDirBySnapshot)), the caller
    /// links them itself in a separate parallel pass. The cold batch in
    /// [`crate::CreateVirtualStore`] sets this so the per-snapshot
    /// download futures don't each run a *blocking* `rayon::join` link
    /// inside the cooperative `try_join_all` task, which would serialize
    /// the links one-at-a-time; instead every slot links concurrently
    /// once its tarball is in the store. No effect under
    /// [`NodeLinker::Hoisted`](pnpm_modules_yaml::NodeLinker::Hoisted), which never writes virtual-store slots.
    pub defer_link: bool,
    #[cfg(test)]
    pub link_concurrency_probe:
        Option<&'a crate::create_virtual_dir_by_snapshot::tests::LinkConcurrencyProbe>,
}

/// Error type of [`InstallPackageBySnapshot`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum InstallPackageBySnapshotError {
    #[diagnostic(transparent)]
    DownloadTarball(#[error(source)] TarballError),

    #[diagnostic(transparent)]
    CreateVirtualDir(#[error(source)] CreateVirtualDirError),

    /// A remote archive the lockfile pins no `integrity` for.
    /// Message and code mirror the TypeScript
    /// `assertFetchableResolution` in
    /// [`pnpm11/installing/package-requester/src/packageRequester.ts`](https://github.com/pnpm/pnpm/blob/664d81d95b84d7fca2f91f737c5ab56e3784a81e/pnpm11/installing/package-requester/src/packageRequester.ts).
    /// See [`unverified_fetch_is_allowed`] for the shapes that are
    /// exempt.
    #[display(
        "Cannot fetch package \"{package_key}\" from the lockfile: it has no \"integrity\" field, so the downloaded tarball cannot be verified. Run a fresh install to repair the lockfile."
    )]
    #[diagnostic(
        code(ERR_PNPM_MISSING_TARBALL_INTEGRITY),
        help(
            "Re-resolving the entry is what records the missing hash: run `pnpm clean --lockfile` and then `pnpm install`."
        )
    )]
    MissingTarballIntegrity { package_key: String },

    #[display(
        "Cannot install package \"{package_key}\": its registry prefix '{registry_name}:' is not declared by the registries setting."
    )]
    #[diagnostic(
        code(ERR_PNPM_MISSING_NAMED_REGISTRY),
        help("Add a registries entry with \"prefix: {registry_name}\" to pnpm-workspace.yaml.")
    )]
    MissingNamedRegistry { package_key: String, registry_name: String },

    #[display(
        "Cannot install package \"{package_key}\": its lockfile entry with a revision {reason}."
    )]
    #[diagnostic(code(ERR_PNPM_INVALID_TARBALL_REVISION))]
    InvalidTarballRevision { package_key: String, reason: &'static str },

    #[display(
        "Package `{package_key}` uses a `{resolution_kind}` resolution, which pnpm does not yet support."
    )]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_UNSUPPORTED_RESOLUTION))]
    UnsupportedResolution { package_key: String, resolution_kind: &'static str },

    /// Failure from either git fetcher: the git-CLI path for
    /// `type: git` resolutions (clone / checkout / preparePackage /
    /// CAS import) or the git-hosted-tarball post-pass for
    /// `TarballResolution { gitHosted: true }` (materialize /
    /// preparePackage / packlist / re-import). Both share the same
    /// `GitFetcherError` taxonomy because they share `prepare_package`,
    /// `packlist`, and the CAS-import helpers; the variant covers
    /// every fetcher path that exits through `pnpm-git-fetcher`.
    #[diagnostic(transparent)]
    GitFetch(#[error(source)] GitFetcherError),

    /// Failure from the directory fetcher: walking the source
    /// directory of an injected workspace dep, reading its manifest,
    /// or running the npm-packlist filter for
    /// `includeOnlyPackageFiles` mode.
    #[diagnostic(transparent)]
    DirectoryFetch(#[error(source)] DirectoryFetcherError),

    /// A custom fetcher from the pnpmfile threw or returned an error.
    #[display("Custom fetcher failed: {_0}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_CUSTOM_FETCHER_FAILED))]
    CustomFetcher(#[error(not(source))] String),

    #[display(
        "Custom fetcher delegated package \"{package_id}\" to a resolution that cannot verify its locked integrity"
    )]
    #[diagnostic(code(ERR_PNPM_TARBALL_INTEGRITY))]
    CustomFetcherIntegrityMismatch { package_id: String },

    /// A custom-typed resolution reached the built-in dispatch, no
    /// pnpmfile custom fetcher claimed it. Message and code mirror the
    /// TypeScript `pickFetcher` in
    /// [`pnpm11/fetching/pick-fetcher/src/index.ts`](https://github.com/pnpm/pnpm/blob/664d81d95b84d7fca2f91f737c5ab56e3784a81e/pnpm11/fetching/pick-fetcher/src/index.ts).
    #[display(
        "Cannot fetch dependency with custom resolution type \"{resolution_type}\". Custom resolutions must be handled by custom fetchers."
    )]
    #[diagnostic(code(ERR_PNPM_UNSUPPORTED_RESOLUTION_TYPE))]
    UnsupportedResolutionType { resolution_type: String },

    /// No variant in a [`LockfileResolution::Variations`](pnpm_lockfile::LockfileResolution::Variations) matches the
    /// selected triple `(os, cpu, libc?)`. Surfaces with that triple
    /// plus the list of advertised target triples so the user can see
    /// at a glance whether they're running on an unsupported platform
    /// or whether the lockfile was generated without the host's
    /// architecture in mind.
    #[display(
        "Package `{package_key}` is a runtime dependency, but none of its declared variants matches the selected triple ({selected_target}). Available variants: {available_targets}"
    )]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_NO_MATCHING_PLATFORM_VARIANT))]
    NoMatchingPlatformVariant {
        package_key: String,
        selected_target: String,
        /// Pre-rendered list of the lockfile's advertised target
        /// triples, formatted as `os/cpu[+libc]`. Lives in the error
        /// payload rather than the lockfile (which is borrowed from
        /// the install request) so the error stays cheap to construct
        /// at the rejection site and isn't tied to the lockfile's
        /// lifetime.
        available_targets: String,
    },

    /// A variant inside a [`LockfileResolution::Variations`](pnpm_lockfile::LockfileResolution::Variations) carries
    /// a resolution other than [`LockfileResolution::Binary`](pnpm_lockfile::LockfileResolution::Binary).
    /// The lockfile contract guarantees variants are atomic
    /// `BinaryResolution`s; this variant catches lockfile corruption
    /// or a future shape pacquet doesn't recognise rather than
    /// silently routing through and confusing the install pipeline.
    #[display(
        "Package `{package_key}` carries a runtime variant whose inner resolution is `{inner_kind}` rather than `binary`; pnpm only knows how to install binary-shaped variants."
    )]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_VARIANT_HAS_NON_BINARY_RESOLUTION))]
    VariantHasNonBinaryResolution { package_key: String, inner_kind: &'static str },

    /// `allowBuilds` does not approve building a `crate:` tool, which runs
    /// the build scripts and procedural macros of the crate and of its
    /// dependencies.
    #[display(
        "Building crate \"{crate_name}\" runs its build scripts, which allowBuilds does not approve"
    )]
    #[diagnostic(
        code(ERR_PNPM_CRATE_BUILD_NOT_APPROVED),
        help(
            "Set \"crate:{crate_name}\" to true in the allowBuilds setting of pnpm-workspace.yaml to approve every version, or \"{approval_key}\" to approve this one."
        )
    )]
    CrateBuildNotApproved { crate_name: String, approval_key: String },

    /// A rule of `allowBuilds` denies building a `crate:` tool. A denial
    /// outranks every approval of the tool.
    #[display("Building crate \"{crate_name}\" runs its build scripts, which allowBuilds denies")]
    #[diagnostic(
        code(ERR_PNPM_CRATE_BUILD_NOT_APPROVED),
        help(
            "Remove the allowBuilds rule that sets \"{crate_name}\", \"crate:{crate_name}\", or one of their versions to false, and set \"crate:{crate_name}\" or \"{approval_key}\" to true."
        )
    )]
    CrateBuildDenied { crate_name: String, approval_key: String },

    #[diagnostic(transparent)]
    CrateFrozenStore(#[error(source)] pnpm_crate_tool::FrozenStoreNeedsBuildError),

    #[display("Failed to build crate tool \"{package_key}\": {message}")]
    #[diagnostic(code(ERR_PNPM_CRATE_BUILD_FAILED))]
    CrateBuild {
        package_key: String,
        #[error(not(source))]
        message: String,
    },

    #[display("Failed to install Python tool \"{package_key}\": {message}")]
    #[diagnostic(code(ERR_PNPM_PYPI_TOOL_INSTALL_FAILED))]
    PypiToolInstall {
        package_key: String,
        #[error(not(source))]
        message: String,
    },

    /// Serializing the synthesized runtime `package.json` failed.
    /// The manifest is a small fixed-shape JSON object (`name`,
    /// `version`, `bin`); `serde_json` rejects this only on a
    /// numeric or struct value the writer can't render, which can't
    /// happen for the three string-typed fields we pass it.
    /// Surfaces as a typed error rather than a panic so a future
    /// shape change to [`BinarySpec`](pnpm_lockfile::BinarySpec) doesn't crash an install.
    #[display(
        "Failed to serialize the synthesized package.json for runtime entry `{package_key}`: {error}"
    )]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_SYNTHESIZE_RUNTIME_MANIFEST))]
    SynthesizeRuntimeManifest {
        package_key: String,
        #[error(source)]
        error: serde_json::Error,
    },
}

/// What installing one package produced.
#[derive(Debug)]
pub struct InstalledPackage {
    /// Shared with every snapshot that fetched the same package through
    /// the in-memory tarball cache or the prefetch.
    pub cas_paths: Arc<pnpm_fs::CasPaths>,
    /// Bundled `package.json` captured during tarball extraction or store-index
    /// load.
    pub manifest: Option<Arc<serde_json::Value>>,
    /// Whether the fetched archive carries build triggers, when determined
    /// during tarball extraction or store-index load. `None` when the caller
    /// must inspect [`Self::cas_paths`].
    pub requires_build: Option<bool>,
    /// Precalculated bin commands and shebang runtimes captured during tarball
    /// extraction.
    pub bins: Option<Arc<BTreeMap<String, PackageBin>>>,
    /// Whether [`Self::cas_paths`] points at mutable local source
    /// rather than immutable content-addressed entries. See
    /// [`crate::SlotImportSource::is_mutable`].
    pub source_is_mutable: bool,
    /// See [`crate::SlotImportSource::source_exists`].
    pub source_exists: bool,
}

#[cfg(test)]
mod tests;
