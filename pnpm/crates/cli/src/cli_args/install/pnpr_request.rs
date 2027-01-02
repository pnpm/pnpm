use super::{
    PnprLink,
    pnpr_lockfile::{
        pnpr_exotic_subdeps_policy,
        pnpr_lockfile_dir,
    },
    pnpr_resolution::{
        PnprSession,
        prefetch_allowed,
    },
};
use crate::{
    cli_args::{
        pipelines::InstallFamilySelection,
        recursive::discover_workspace_projects,
    },
    state::State,
};
use derive_more::{
    Display,
    Error,
};
use miette::{
    Context,
    Diagnostic,
    IntoDiagnostic,
};
use pnpm_catalogs_config::get_catalogs_from_workspace_manifest;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
};
use pnpm_lockfile_verification::ExoticSubdepsPolicy;
use pnpm_network::normalize_registry_url;
use pnpm_package_manifest::{
    DependencyGroup,
    has_injected_markers,
    remove_injected_markers,
};
use pnpm_pnpr_client::{
    PublishConfig,
    ResolveProject,
    ResolveProjectsOptions,
};
use std::{
    borrow::Cow,
    path::PathBuf,
};

const BENCHMARK_PNPR_SERVER_REGISTRY_ENV: &str = "PACQUET_BENCHMARK_PNPR_SERVER_REGISTRY";

const BENCHMARK_PNPR_TARBALL_REWRITE_FROM_ENV: &str = "PACQUET_BENCHMARK_PNPR_TARBALL_REWRITE_FROM";

/// The request-side inputs both pnpr paths need: the client policy the
/// server resolves under, and the lockfile path and pnpmfile the local link
/// runs with.
pub(super) struct PnprRequestInputs {
    pub(super) overrides: Option<serde_json::Value>,
    pub(super) patched_dependencies: Option<indexmap::IndexMap<String, String>>,
    pub(super) benchmark_registry_override: Option<PnprBenchmarkRegistryOverride>,
    pub(super) resolve_registry: String,
    pub(super) pnpmfile_hook: Option<std::sync::Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    pub(super) prefetch_allowed: bool,
    pub(super) lockfile_path: PathBuf,
    pub(super) exotic_subdeps: ExoticSubdepsPolicy,
}

pub(super) async fn pnpr_request_inputs(
    state: &State,
    link: &PnprLink<'_>,
    session: &PnprSession<'_>,
    pnpmfile_hook: Option<std::sync::Arc<dyn pnpm_hooks::PnpmfileHooks>>,
) -> miette::Result<PnprRequestInputs> {
    let lockfile_dir = pnpr_lockfile_dir(state, link);
    let overrides = state.config.overrides
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|err| miette::miette!("failed to serialize overrides: {err}"))?;
    let patched_dependencies =
        state.config.patched_dependency_hashes_in_config_order().map_err(miette::Report::new)?;
    let benchmark_registry_override =
        PnprBenchmarkRegistryOverride::from_env(&state.config.registry);
    let resolve_registry = match &benchmark_registry_override {
        Some(override_) => override_.resolve_registry().to_owned(),
        None => state.config.registry.clone(),
    };

    let prefetch_allowed = prefetch_allowed(pnpmfile_hook.as_ref()).await?;
    let lockfile_path = match link.lockfile_path {
        Some(lockfile_path) => lockfile_path.to_path_buf(),
        None => lockfile_dir.join(state.config.wanted_lockfile_name()),
    };
    let exotic_subdeps = pnpr_exotic_subdeps_policy(state, link, session);
    Ok(PnprRequestInputs {
        overrides,
        patched_dependencies,
        benchmark_registry_override,
        resolve_registry,
        pnpmfile_hook,
        prefetch_allowed,
        lockfile_path,
        exotic_subdeps,
    })
}

/// Send the on-disk lockfile + the full client policy so the server
/// verifies the input lockfile under *our* policy before resolving;
/// the client never runs `verify_lockfile_resolutions` on the pnpr
/// path ([pnpm/pnpm#12139](https://github.com/pnpm/pnpm/issues/12139)).
/// `trustPolicy: no-downgrade` is enforced
/// server-side; both for reused entries (the input-lockfile
/// verifier) and freshly-resolved ones (the resolver's pick-time
/// gate, since the policy is wired into the server's config).
pub(super) fn resolve_projects_options(
    state: &State,
    pnpr_server: &str,
    link: &PnprLink<'_>,
    session: &mut PnprSession<'_>,
    inputs: &mut PnprRequestInputs,
) -> ResolveProjectsOptions {
    ResolveProjectsOptions {
        projects: std::mem::take(&mut session.projects),
        fix_lockfile: link.lockfile.fix,
        routing: pnpm_pnpr_client::RegistryRouting {
            registry: std::mem::take(&mut inputs.resolve_registry),
            registries: state.config.registry_declarations(),
            // Only the caller's identity to pnpr is sent. Upstream registry
            // credentials are never forwarded: pnpr selects them from its own
            // route policy, so they stay out of the request body.
            authorization: state.config.auth_headers.for_secure_url(pnpr_server),
        },
        transforms: pnpm_pnpr_client::ManifestTransforms {
            overrides: inputs.overrides.take(),
            patched_dependencies: inputs.patched_dependencies.take(),
            package_extensions: state.config.package_extensions.clone(),
            allow_unused_patches: state.config.allow_unused_patches,
            catalogs: session.catalogs.take(),
        },
        resolution: resolution_settings(state.config),
        reuse: pnpm_pnpr_client::LockfileReuseOptions {
            lockfile: session.previous_wanted.cloned(),
            frozen_lockfile: link.lockfile.frozen,
            prefer_frozen_lockfile: Some(link.lockfile.prefer_frozen),
            update_patches: link.lockfile.update_patches,
            update_checksums: link.lockfile.update_checksums,
            ignore_manifest_check: link.lockfile.ignore_manifest_check,
            trust_lockfile: link.lockfile.trust,
        },
        verification: verification_policy(state.config),
    }
}

/// The client's settings that shape the lockfile the server resolves.
fn resolution_settings(config: &pnpm_config::Config) -> pnpm_pnpr_client::ResolutionSettings {
    pnpm_pnpr_client::ResolutionSettings {
        auto_install_peers: Some(config.auto_install_peers),
        dedupe_peers: Some(config.dedupe_peers),
        exclude_links_from_lockfile: Some(config.exclude_links_from_lockfile),
        add_missing_peer_types: Some(config.add_missing_peer_types),
        project_scoped_optional_peers: Some(config.project_scoped_optional_peers_take_effect()),
        resolution_mode: config.resolution_mode,
        dependency_graph: pnpm_pnpr_client::DependencyGraphSettings {
            inject_workspace_packages: config.inject_workspace_packages,
            dedupe_injected_deps: (!config.dedupe_injected_deps).then_some(false),
            ignored_optional_dependencies: config.ignored_optional_dependencies.clone(),
            block_exotic_subdeps: config.block_exotic_subdeps,
        },
    }
}

/// `addMissingPeerTypes` was on, but the lockfile the pnpr server returned
/// was resolved without it. A server that predates the setting drops it from
/// the request, and every later install would reject the lockfile.
#[derive(Debug, Display, Error, Diagnostic)]
#[display("The pnpr server resolved the lockfile without the addMissingPeerTypes setting.")]
#[diagnostic(
    code(ERR_PNPM_PNPR_SERVER_IGNORED_ADD_MISSING_PEER_TYPES),
    help("Upgrade the pnpr server, or set addMissingPeerTypes to false.")
)]
pub(super) struct AddMissingPeerTypesIgnoredByPnpr;

/// `projectScopedOptionalPeers` took effect, but the lockfile the pnpr
/// server returned was resolved without it, like
/// [`AddMissingPeerTypesIgnoredByPnpr`].
#[derive(Debug, Display, Error, Diagnostic)]
#[display("The pnpr server resolved the lockfile without the projectScopedOptionalPeers setting.")]
#[diagnostic(
    code(ERR_PNPM_PNPR_SERVER_IGNORED_PROJECT_SCOPED_OPTIONAL_PEERS),
    help("Upgrade the pnpr server, or set projectScopedOptionalPeers to false.")
)]
pub(super) struct ProjectScopedOptionalPeersIgnoredByPnpr;

/// Reject a server lockfile resolved without a setting the request sent.
pub(super) fn check_pnpr_applied_settings(
    config: &pnpm_config::Config,
    returned: Option<&pnpm_lockfile::LockfileSettings>,
) -> miette::Result<()> {
    if config.add_missing_peer_types && !pnpm_lockfile::recorded_add_missing_peer_types(returned) {
        return Err(AddMissingPeerTypesIgnoredByPnpr.into());
    }
    if config.project_scoped_optional_peers_take_effect()
        && !pnpm_lockfile::recorded_project_scoped_optional_peers(returned)
    {
        return Err(ProjectScopedOptionalPeersIgnoredByPnpr.into());
    }
    Ok(())
}

/// The catalogs the pnpr server resolves `catalog:` specifiers against,
/// picked the same way [`pnpm_package_manager::Install`] picks them:
/// an `updateConfig` pnpmfile hook's complete set when it produced one,
/// otherwise the raw workspace-manifest read. `None` when the workspace
/// defines none, which keeps the field off the request entirely.
pub(super) fn pnpr_catalogs(state: &State) -> miette::Result<Option<Catalogs>> {
    if let Some(catalogs) = state.config.catalogs.clone() {
        return Ok(Some(catalogs));
    }
    let workspace_root = state.config.workspace_dir
        .as_deref()
        .unwrap_or_else(|| {
            state.manifest
                .path()
                .parent()
                .expect("manifest path always has a parent dir")
        });
    let workspace_manifest =
        pnpm_workspace::read_workspace_manifest(workspace_root).into_diagnostic()?;
    let catalogs = get_catalogs_from_workspace_manifest(workspace_manifest.as_ref())
        .into_diagnostic()
        .wrap_err("reading catalogs to forward to the pnpr server")?;
    Ok((!catalogs.is_empty()).then_some(catalogs))
}

fn resolve_project(
    dir: String,
    manifest: &pnpm_package_manifest::PackageManifest,
    config: &Config,
) -> ResolveProject {
    ResolveProject {
        dir,
        name: manifest
            .value()
            .get("name")
            .and_then(|value| value.as_str())
            .map(str::to_string),
        version: manifest
            .value()
            .get("version")
            .and_then(|value| value.as_str())
            .map(str::to_string),
        publish_config: publish_config(manifest),
        dependencies: manifest
            .dependencies([DependencyGroup::Prod])
            .map(|(name, spec)| (name.to_string(), spec.to_string()))
            .collect(),
        dev_dependencies: manifest
            .dependencies([DependencyGroup::Dev])
            .map(|(name, spec)| (name.to_string(), spec.to_string()))
            .collect(),
        optional_dependencies: manifest
            .dependencies([DependencyGroup::Optional])
            .map(|(name, spec)| (name.to_string(), spec.to_string()))
            .collect(),
        peer_dependencies: manifest
            .dependencies([DependencyGroup::Peer])
            .map(|(name, spec)| (name.to_string(), spec.to_string()))
            .collect(),
        dependencies_meta: dependencies_meta(manifest, config),
    }
}

/// The manifest's `dependenciesMeta`, without the `injected` markers a local
/// resolution would ignore.
pub(super) fn dependencies_meta(
    manifest: &pnpm_package_manifest::PackageManifest,
    config: &Config,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let mut value = Cow::Borrowed(manifest.value());
    if config.ignore_injected_markers && has_injected_markers(&value) {
        remove_injected_markers(value.to_mut());
    }
    value
        .get("dependenciesMeta")
        .and_then(serde_json::Value::as_object)
        .filter(|meta| !meta.is_empty())
        .cloned()
}

/// The manifest's `publishConfig` link target, or `None` when the project only
/// publishes from its own root. `linkDirectory` is forwarded verbatim; the
/// server reads an absent flag and `true` as the same instruction.
fn publish_config(manifest: &pnpm_package_manifest::PackageManifest) -> Option<PublishConfig> {
    let directory = pnpm_package_manifest::publish_directory(manifest.value())?.to_string();
    let link_directory = manifest
        .value()
        .get("publishConfig")?
        .get("linkDirectory")
        .and_then(serde_json::Value::as_bool);
    Some(PublishConfig { directory, link_directory })
}

pub(super) fn resolve_projects_for_pnpr(
    state: &State,
    selection: Option<&InstallFamilySelection>,
    use_state_lockfile: bool,
) -> miette::Result<Vec<ResolveProject>> {
    if let Some(selection) = selection {
        return Ok(resolve_workspace_projects(
            state.config.lockfile_dir_for(&selection.workspace_root),
            &selection.projects,
            state.config,
        ));
    }
    if use_state_lockfile
        && state.config.shares_one_lockfile()
        && let Some(workspace_root) = state.config.workspace_dir.as_deref()
    {
        let (projects, _) = discover_workspace_projects(workspace_root, state.config)?;
        return Ok(resolve_workspace_projects(
            state.config.lockfile_dir_for(workspace_root),
            &projects,
            state.config,
        ));
    }
    Ok(vec![resolve_project(".".to_string(), &state.manifest, state.config)])
}

fn resolve_workspace_projects(
    workspace_root: &std::path::Path,
    projects: &[pnpm_workspace::Project],
    config: &Config,
) -> Vec<ResolveProject> {
    projects
        .iter()
        .map(|project| {
            resolve_project(
                pnpm_workspace::importer_id_from_root_dir(workspace_root, &project.root_dir),
                &project.manifest,
                config,
            )
        })
        .collect()
}

pub(super) struct PnprBenchmarkRegistryOverride {
    pub(super) resolve_registry: String,
    pub(super) tarball_rewrite: Option<BenchmarkRegistryRewrite>,
}

impl PnprBenchmarkRegistryOverride {
    /// Benchmark-only hook for `pnpm/tasks/integrated-benchmark`.
    ///
    /// The benchmark runs release-built pacquet and pnpr binaries, so this
    /// cannot be hidden behind `#[cfg(test)]`. Keep every
    /// `PACQUET_BENCHMARK_*` env read in this type: normal pnpr installs
    /// take one no-op branch, while benchmark runs can ask the pnpr server
    /// to resolve against a server-side registry URL and then rewrite
    /// server-origin tarball URLs back to the client-facing registry. The
    /// rewrite is applied before saving the lockfile because the benchmark's
    /// frozen materialization must use the same client-registry path that
    /// direct installs pay for.
    fn from_env(client_registry: &str) -> Option<Self> {
        let resolve_registry = std::env::var(BENCHMARK_PNPR_SERVER_REGISTRY_ENV)
            .ok()
            .filter(|registry| !registry.is_empty())
            .map(|registry| normalize_registry_url(&registry).into_owned())?;
        let tarball_rewrite_from = std::env::var(BENCHMARK_PNPR_TARBALL_REWRITE_FROM_ENV)
            .ok()
            .filter(|registry| !registry.is_empty());
        let tarball_rewrite = BenchmarkRegistryRewrite::new(
            [Some(resolve_registry.as_str()), tarball_rewrite_from.as_deref()]
                .into_iter()
                .flatten(),
            client_registry,
        );
        Some(Self { resolve_registry, tarball_rewrite })
    }

    pub(super) fn resolve_registry(&self) -> &str {
        &self.resolve_registry
    }

    pub(super) fn client_tarball_url(&self, url: &str) -> String {
        self.tarball_rewrite
            .as_ref()
            .map(|rewrite| rewrite.url(url))
            .unwrap_or_else(|| url.to_string())
    }

    pub(super) fn rewrite_lockfile(&self, lockfile: &mut Lockfile) {
        let Some(rewrite) = self.tarball_rewrite.as_ref() else { return };
        let Some(packages) = lockfile.packages.as_mut() else { return };
        for metadata in packages.values_mut() {
            rewrite_resolution_registry(&mut metadata.resolution, rewrite);
        }
    }
}

pub(super) struct BenchmarkRegistryRewrite {
    pub(super) from: Vec<String>,
    pub(super) to: String,
}

impl BenchmarkRegistryRewrite {
    pub(in super::super) fn new<Registry, Registries>(from: Registries, to: &str) -> Option<Self>
    where
        Registry: AsRef<str>,
        Registries: IntoIterator<Item = Registry>,
    {
        let to = normalize_registry_url(to).into_owned();
        let mut from_registries = Vec::new();
        for registry in from {
            let registry = normalize_registry_url(registry.as_ref()).into_owned();
            if registry != to && !from_registries.contains(&registry) {
                from_registries.push(registry);
            }
        }
        (!from_registries.is_empty()).then_some(Self { from: from_registries, to })
    }

    pub(in super::super) fn url(&self, url: &str) -> String {
        self.from
            .iter()
            .find_map(|from| url.strip_prefix(from))
            .map(|suffix| format!("{}{}", self.to, suffix))
            .unwrap_or_else(|| url.to_string())
    }
}

pub(super) fn rewrite_resolution_registry(
    resolution: &mut LockfileResolution,
    rewrite: &BenchmarkRegistryRewrite,
) {
    match resolution {
        LockfileResolution::Tarball(resolution) => {
            resolution.tarball = rewrite.url(&resolution.tarball);
        }
        LockfileResolution::Binary(resolution) => {
            resolution.url = rewrite.url(&resolution.url);
        }
        LockfileResolution::Variations(resolution) => {
            for variant in &mut resolution.variants {
                rewrite_resolution_registry(&mut variant.resolution, rewrite);
            }
        }
        // Custom resolutions are opaque, the benchmark rewrite can't
        // know which of their fields (if any) is a registry URL.
        LockfileResolution::Directory(_)
        | LockfileResolution::Git(_)
        | LockfileResolution::Registry(_)
        | LockfileResolution::Crate(_)
        | LockfileResolution::Custom(_) => {}
    }
}

pub(super) fn verification_policy(
    config: &pnpm_config::Config,
) -> pnpm_pnpr_client::VerificationPolicy {
    pnpm_pnpr_client::VerificationPolicy {
        minimum_release_age: config.minimum_release_age,
        minimum_release_age_exclude: config.minimum_release_age_exclude.clone(),
        minimum_release_age_ignore_missing_time: config.minimum_release_age_ignore_missing_time,
        minimum_release_age_strict: config.resolved_minimum_release_age_strict(),
        trust_policy: config.trust_policy,
        trust_policy_exclude: config.trust_policy_exclude.clone(),
        trust_policy_ignore_after: config.trust_policy_ignore_after,
    }
}
