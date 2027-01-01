pub use preview::{
    AddPreview,
    AddPreviewCatalogs,
};
pub use range_style::SaveRangeStyle;
pub(crate) use specifier::path_save_specifier;

mod preview;

mod install;
use install::{
    add_install,
    selected_add_seed,
    single_add_seed,
};

mod specifier;

mod alias;

mod selector;

mod protocol_selector;

mod range_fallback;

mod range_style;

mod workspace_specifier;

mod registry;

mod types;

mod aliasless;

mod finish;
use finish::{
    finish_selected_add,
    finish_single_add,
};

mod manifest;
mod prepared_manifest;
use manifest::{
    prepare_selected_add,
    prepare_single_add,
};

mod source;

mod catalog_reference;
mod crate_tool;
mod tool;

use crate::{
    CatalogVersionMismatchError,
    CommandLockfile,
    InstallError,
    ResolvedPackages,
    SelectedProjects,
    catalog_cleanup::WriteWorkspaceCatalogsError,
    defer_ignored_builds,
    resolve_latest::LatestPicker,
    selected_project_indices,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pipe_trait::Pipe;
use pnpm_catalogs_config::InvalidCatalogsConfigurationError;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
#[cfg(feature = "runtime-provisioning")]
use pnpm_engine_runtime_node_resolver::NodeResolverError;
use pnpm_network::ThrottledClient;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
    PackageManifestError,
};
use pnpm_reporter::Reporter;
use pnpm_resolving_jsr_specifier_parser::ParseJsrSpecifierError;
use pnpm_resolving_local_resolver::ResolveLocalError;
use pnpm_resolving_npm_resolver::{
    InMemoryPackageMetaCache,
    OfflineStoreView,
    PackumentFetchLocker,
    PickPackageError,
    shared_packument_fetch_locker,
};
use pnpm_resolving_resolver_base::{
    GitResolveError,
    WorkspacePackages,
};
use pnpm_tarball::MemCache;

#[must_use]
pub struct Add<'a, DependencyGroupList>
where
    DependencyGroupList: IntoIterator<Item = DependencyGroup>,
{
    pub manifest: &'a mut PackageManifest,
    pub options: AddOptions<'a>,
    pub resources: AddResources<DependencyGroupList>,
}

/// Error type of [`Add`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum AddError {
    #[display("Could not create temporary storage for the preview: {_0}")]
    #[diagnostic(code(ERR_PNPM_PREVIEW_STORE))]
    PreviewStore(#[error(source)] std::io::Error),

    #[display("Failed to add package to manifest: {_0}")]
    AddDependencyToManifest(#[error(source)] PackageManifestError),
    #[display("Failed to save the manifest file: {_0}")]
    SaveManifest(#[error(source)] PackageManifestError),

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

    #[diagnostic(transparent)]
    CatalogReference(#[error(source)] pnpm_catalogs_resolver::CatalogResolutionError),

    /// `catalogMode: strict` and the added version disagreed with the
    /// catalog entry for that package.
    #[diagnostic(transparent)]
    CatalogVersionMismatch(#[error(source)] CatalogVersionMismatchError),

    /// Writing the auto-cataloged entry back to `pnpm-workspace.yaml`
    /// (or the `catalog.unused: prune` pass it runs) failed.
    #[diagnostic(transparent)]
    WriteWorkspaceManifest(#[error(source)] WriteWorkspaceCatalogsError),

    #[diagnostic(transparent)]
    Install(#[error(source)] InstallError),

    /// Resolving a brand-new dependency's `latest` tag against the registry
    /// failed while computing the version to add.
    #[display("Failed to resolve the latest version of {name}: {error}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_ADD_RESOLVE_LATEST))]
    ResolveLatest {
        name: String,
        #[error(source)]
        error: crate::resolve_latest::ResolveLatestError,
    },

    /// Resolving an explicit `add <name>@<spec>` specifier against the
    /// registry (to pin the manifest range to a concrete version) failed.
    #[diagnostic(transparent)]
    ResolveSpec(#[error(source)] Box<PickPackageError>),

    #[display("Failed to resolve git dependency {specifier:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_ADD_RESOLVE_GIT))]
    ResolveGit {
        specifier: String,
        #[error(source)]
        source: pnpm_resolving_resolver_base::ResolveError,
    },

    /// The git dependency's `git ls-remote` failed. Kept as the diagnostic the
    /// resolver raised, which already names the specifier and carries the
    /// `ERR_PNPM_GIT_RESOLVE_FAILED` code and its remediation.
    #[diagnostic(transparent)]
    GitResolve(#[error(source)] GitResolveError),

    #[display("Could not determine the package name of git dependency {specifier:?}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_ADD_GIT_PACKAGE_NAME))]
    GitPackageName { specifier: String },

    #[display("Invalid package name {name:?} in git dependency {specifier:?}")]
    #[diagnostic(code(ERR_PNPM_INVALID_PACKAGE_NAME))]
    InvalidGitPackageName { specifier: String, name: String },

    /// Reading the directory or tarball an alias-less local selector names
    /// failed. Kept as the diagnostic the local resolver raised, which
    /// already names the offending path and carries its own code.
    #[diagnostic(transparent)]
    ResolveLocal(#[error(source)] ResolveLocalError),

    /// The tarball fetch itself failed. Kept as the diagnostic the fetcher
    /// raised, so `pnpm add <url>` reports the same code an install of the
    /// same URL does (`ERR_PNPM_TARBALL_HTTP_STATUS`, ...) rather than one
    /// only this command can produce.
    #[diagnostic(transparent)]
    TarballResolve(#[error(source)] Box<pnpm_tarball::TarballError>),

    /// Anything else the tarball resolver raised, a malformed URL, a
    /// transport failure the fetcher doesn't classify.
    ///
    /// The cause is carried as already-redacted text rather than as an
    /// `#[error(source)]`: `reqwest` echoes the request URL back in its own
    /// message, and miette renders every frame of a source chain, so an
    /// attached cause would print the URL this variant took care to redact.
    #[display("Failed to resolve tarball dependency {specifier:?}: {reason}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_ADD_RESOLVE_TARBALL))]
    ResolveTarball {
        #[error(not(source))]
        specifier: String,
        reason: String,
    },

    #[display("Could not determine the package name of dependency {specifier:?}")]
    #[diagnostic(code(ERR_PNPM_MISSING_PACKAGE_NAME))]
    MissingPackageName { specifier: String },

    #[display("Invalid package name {name:?} in dependency {specifier:?}")]
    #[diagnostic(code(ERR_PNPM_INVALID_PACKAGE_NAME))]
    InvalidPackageName { specifier: String, name: String },

    /// Resolving a `node@runtime:<spec>` selector against the Node.js
    /// release index (to pin the manifest to the picked version) failed.
    #[cfg(feature = "runtime-provisioning")]
    #[diagnostic(transparent)]
    ResolveRuntimeSpec(#[error(source)] NodeResolverError),

    #[cfg(not(feature = "runtime-provisioning"))]
    #[display("Runtime provisioning is not enabled in this build")]
    #[diagnostic(code(ERR_PNPM_RUNTIME_PROVISIONING_UNAVAILABLE))]
    RuntimeProvisioningUnavailable,

    /// A `jsr:` add selector that names no package, an unscoped one, or
    /// one npm would reject. Kept as the diagnostic the parser raised, so
    /// `pnpm add jsr:foo` reports the same code an install of the same
    /// specifier does.
    #[diagnostic(transparent)]
    ParseJsrSpecifier(#[error(source)] ParseJsrSpecifierError),

    /// Resolving a registry tool selector, to name the version `add` saves,
    /// failed.
    #[cfg(feature = "runtime-provisioning")]
    #[display("{_0}")]
    #[diagnostic(code(ERR_PNPM_TOOL_RESOLUTION_FAILURE))]
    ResolveTool(#[error(source)] pnpm_resolving_resolver_base::ResolveError),

    /// Reading the Cargo index for a crate tool selector, to name the
    /// version `add` saves, failed.
    #[diagnostic(transparent)]
    ResolveCrateTool(#[error(source)] Box<dyn Diagnostic + Send + Sync>),

    /// The requirement is left out: an aliased selector can put a URL with
    /// credentials where the requirement belongs.
    #[display("The version requirement of crate {name} is not a Cargo version requirement")]
    #[diagnostic(code(ERR_PNPM_INVALID_CRATE_REQUIREMENT))]
    InvalidCrateRequirement { name: String },

    #[display("Crate {name} has no stable release to add")]
    #[diagnostic(code(ERR_PNPM_NO_CRATE_RELEASE))]
    NoCrateRelease { name: String },

    #[display(
        "{name} is an aqua:, gh-release:, or crate: tool, which can only be a development dependency"
    )]
    #[diagnostic(
        code(ERR_PNPM_TOOL_OUTSIDE_DEV_DEPENDENCIES),
        help(
            "Add it without --save-prod, --save-optional or --save-peer. A package's consumers would install any other group, and npm and Yarn do not know the aqua:, gh-release:, and crate: protocols."
        )
    )]
    ToolOutsideDevDependencies {
        #[error(not(source))]
        name: String,
    },

    /// `minimumReleaseAgeExclude` contained an invalid rule.
    #[display("Invalid value in minimumReleaseAgeExclude: {_0}")]
    #[diagnostic(code(ERR_PNPM_INVALID_MINIMUM_RELEASE_AGE_EXCLUDE))]
    MinimumReleaseAgeExclude(#[error(source)] pnpm_config::version_policy::VersionPolicyError),

    /// `trustPolicyExclude` contained an invalid rule.
    #[display("Invalid value in trustPolicyExclude: {_0}")]
    #[diagnostic(code(ERR_PNPM_INVALID_TRUST_POLICY_EXCLUDE))]
    TrustPolicyExclude(#[error(source)] pnpm_config::version_policy::VersionPolicyError),
}

impl<'a, DependencyGroupList> Add<'a, DependencyGroupList>
where
    DependencyGroupList: IntoIterator<Item = DependencyGroup>,
{
    /// Separate what every step reads from what the install consumes, and
    /// the manifest the add rewrites.
    fn split(self) -> (AddOptions<'a>, AddOwned, &'a mut PackageManifest) {
        (
            self.options,
            AddOwned {
                tarball_mem_cache: self.resources.tarball_mem_cache,
                http_client_arc: self.resources.http_client_arc,
                dependency_groups: self.resources.dependency_groups.map(|groups| {
                    groups.into_iter().collect()
                }),
                included_groups: self.resources.included_groups,
                save_catalog_name: self.resources.save_catalog_name,
                supported_architectures: self.resources.supported_architectures,
                save_tool: self.resources.save_tool,
            },
            self.manifest,
        )
    }

    pub async fn run<Reporter: self::Reporter + 'static>(self) -> Result<(), AddError> {
        let (add, owned, manifest) = self.split();
        begin::<Reporter>(add, &owned);
        let preparation = prepare_single_add::<Reporter>(add, &owned, manifest).await?;
        let (seed, workspace_dir) = single_add_seed(add, &owned, manifest, preparation);
        let (install, tool_resolver) = add_install(add, owned, manifest, seed);
        let install_result = install
            .run_with_tool_resolver::<Reporter>(tool_resolver)
            .await
            .pipe(defer_ignored_builds);

        finish_single_add::<Reporter>(add, manifest, &workspace_dir, install_result).await
    }

    pub async fn run_selected<Reporter: self::Reporter + 'static>(
        self,
        selected: SelectedProjects<'_>,
    ) -> Result<(), AddError> {
        let (add, owned, manifest) = self.split();
        begin::<Reporter>(add, &owned);
        let selected_indices = selected_project_indices(
            selected.projects,
            selected.ordered_dirs,
            selected.selected_dirs,
        );
        if selected_indices.is_empty() {
            return Ok(());
        }
        let prepared =
            prepare_selected_add::<Reporter>(selected.projects, &selected_indices, add, &owned)
                .await?;
        let (seed, workspace_dir) = selected_add_seed(
            add,
            &owned,
            manifest,
            (selected.projects, &selected_indices),
            prepared,
        );
        let (install, tool_resolver) = add_install(add, owned, manifest, seed);
        let install_result = Box::pin(install.run_selected_with_tool_resolver::<Reporter>(
            selected.selection(),
            tool_resolver,
        ))
        .await
        .pipe(defer_ignored_builds);

        finish_selected_add::<Reporter>(
            add,
            manifest,
            selected.projects,
            &selected_indices,
            &workspace_dir,
            install_result,
        )
        .await
    }
}

/// The add's borrowed and `Copy` inputs, as one value every step reads.
#[derive(Clone, Copy)]
pub struct AddOptions<'a> {
    pub resolved_packages: &'a ResolvedPackages,
    pub http_client: &'a ThrottledClient,
    pub config: &'static Config,
    /// The wanted lockfile, as the command reads it and as the
    /// install it runs needs it.
    pub lockfile: CommandLockfile<'a>,
    /// Package selectors, each of which may carry an `@<version>` suffix.
    pub package_names: &'a [String],
    /// How the freshly-resolved version is pinned into the manifest range,
    /// derived from `--save-exact` / `--save-prefix`. See
    /// [`pnpm_registry::RangeSpecStyle::from_save_options`].
    pub range_spec_style: SaveRangeStyle,
    /// `--lockfile-only`: add the dependency to the manifest and write
    /// `pnpm-lock.yaml`, but skip materializing `node_modules`. Forwarded
    /// to the follow-up `Install` run. See [`crate::InstallExecution::lockfile_only`].
    pub lockfile_only: bool,
    /// Discover companion declaration packages for an explicit add command.
    pub save_types: bool,
}

/// The add's owned inputs, consumed by the install it runs.
pub struct AddResources<DependencyGroupList> {
    pub tarball_mem_cache: std::sync::Arc<MemCache>,
    pub http_client_arc: std::sync::Arc<ThrottledClient>,
    /// The manifest groups the added packages are saved into. `None`
    /// means pnpm's default: an already-declared package is updated in
    /// the group it occupies (`guessDependencyType`, checked in
    /// `optionalDependencies`, `dependencies`, `devDependencies`,
    /// `peerDependencies` order, with a peer-only entry left untouched),
    /// and a new package lands in `dependencies`.
    pub dependency_groups: Option<DependencyGroupList>,
    /// The dependency groups the install that follows the manifest edit
    /// resolves and materializes, from `--prod` / `--dev`. `None` includes
    /// every direct group the `optional` setting allows.
    pub included_groups: Option<Vec<DependencyGroup>>,
    /// `--save-catalog-name=<name>` (with `--save-catalog` a shorthand for
    /// `default`), or the `saveCatalogName` config default. When `Some`,
    /// the added dependency is written as `catalog:` / `catalog:<name>`
    /// and recorded in `pnpm-workspace.yaml` even under
    /// [`pnpm_config::CatalogMode::Manual`].
    pub save_catalog_name: Option<String>,
    /// CLI-merged `supportedArchitectures` forwarded to the
    /// `Install` run that follows the manifest mutation. See
    /// [`crate::InstallProjects::supported_architectures`].
    pub supported_architectures: Option<pnpm_package_is_installable::SupportedArchitectures>,
    /// `--save-tool`: save every added package as a tool, in
    /// `devDependencies` and marked by `dependenciesMeta.<name>.tool`.
    pub save_tool: bool,
}

fn begin<Reporter: self::Reporter>(add: AddOptions<'_>, owned: &AddOwned) {
    add.http_client.set_warning_handler(pnpm_reporter::emit_global_warning::<Reporter>);
    owned.http_client_arc.set_warning_handler(pnpm_reporter::emit_global_warning::<Reporter>);
}

/// What one add pass shares across the selectors it resolves, and across
/// the projects a selected add touches: the `latest` picker (created on
/// first use, so a pass that resolves no `latest` tag never builds one),
/// the packument cache, the fetch locker and the offline store view (opened
/// on first use as well).
struct AddResolution<'a> {
    preview_store: Option<crate::preview_store::PreviewStore>,
    started_at: jiff::Timestamp,
    latest_picker: tokio::sync::OnceCell<LatestPicker<'a>>,
    meta_cache: std::sync::Arc<InMemoryPackageMetaCache>,
    fetch_locker: PackumentFetchLocker,
    store_view: std::sync::OnceLock<Option<OfflineStoreView>>,
    #[cfg(feature = "runtime-provisioning")]
    tool_resolver: std::sync::OnceLock<pnpm_tool_registry_resolver::ToolRegistryResolver>,
}

impl AddResolution<'_> {
    fn new(config: &Config) -> Self {
        Self::with_cache(config, InMemoryPackageMetaCache::default())
    }

    fn with_cache(config: &Config, cache: InMemoryPackageMetaCache) -> Self {
        Self {
            preview_store: None,
            started_at: config.resolved_reference_time(),
            latest_picker: tokio::sync::OnceCell::new(),
            meta_cache: std::sync::Arc::new(cache),
            fetch_locker: shared_packument_fetch_locker(),
            store_view: std::sync::OnceLock::new(),
            #[cfg(feature = "runtime-provisioning")]
            tool_resolver: std::sync::OnceLock::new(),
        }
    }

    fn archive_store<'a>(&'a self, config: &'a Config) -> &'a pnpm_store_dir::StoreDir {
        crate::preview_store::PreviewStore::archive_dir(self.preview_store.as_ref(), config)
    }

    fn store_view(&self, config: &Config) -> Option<&OfflineStoreView> {
        self.store_view
            .get_or_init(|| {
                OfflineStoreView::open_for_offline(
                    config.offline,
                    &config.store_dir,
                    self.preview_store.is_some() || config.frozen_store,
                )
            })
            .as_ref()
    }

    #[cfg(feature = "runtime-provisioning")]
    fn tool_resolver(
        &self,
        config: &Config,
        http_client: &std::sync::Arc<ThrottledClient>,
        mem_cache: Option<&std::sync::Arc<MemCache>>,
    ) -> &pnpm_tool_registry_resolver::ToolRegistryResolver {
        self.tool_resolver.get_or_init(|| {
            let resolver = crate::resolution_policy::create_configured_tool_registry_resolver(
                config,
                std::sync::Arc::clone(http_client),
            );
            match mem_cache {
                Some(mem_cache) => {
                    let cache = std::sync::Arc::clone(mem_cache);
                    resolver.with_download_cache(move |url, integrity, bytes| {
                        cache.insert_binary_download(url, integrity, bytes);
                    })
                }
                None => resolver,
            }
        })
    }

    fn into_tool_resolver(self) -> Option<crate::SharedToolResolver> {
        #[cfg(feature = "runtime-provisioning")]
        {
            self.tool_resolver.into_inner().map(std::sync::Arc::new)
        }
        #[cfg(not(feature = "runtime-provisioning"))]
        {
            let _ = self;
            None
        }
    }
}

/// What every selector of an add resolves against.
struct AddResolveInputs<'a, 'r> {
    add: AddOptions<'a>,
    owned: &'r AddOwned,
    /// One checkout per repository and commit for every alias-less git
    /// selector this command resolves.
    git_source_cache: &'r std::sync::Arc<pnpm_git_fetcher::GitSourceCache>,
    resolution: &'r AddResolution<'a>,
    preferred_versions: &'r std::sync::OnceLock<pnpm_resolving_resolver_base::PreferredVersions>,
    catalogs: &'r Catalogs,
    prefix: &'r str,
    workspace_packages: Option<&'r WorkspacePackages>,
}

impl AddResolveInputs<'_, '_> {
    fn preferred_versions(
        &self,
        manifest: &PackageManifest,
    ) -> &pnpm_resolving_resolver_base::PreferredVersions {
        self.preferred_versions.get_or_init(|| {
            pnpm_lockfile_preferred_versions::get_preferred_versions_from_lockfile_and_manifests(
                self.add.lockfile.document.and_then(|lockfile| {
                    lockfile.snapshots.as_ref()
                }),
                pnpm_lockfile_preferred_versions::DirectSpecs {
                    manifests: &[manifest],
                    catalogs: self.catalogs,
                },
            )
        })
    }
}

#[cfg(test)]
mod tests;

type AddOwned = AddResources<Vec<DependencyGroup>>;
