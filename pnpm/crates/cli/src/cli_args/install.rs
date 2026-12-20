pub(crate) use arguments::InstallEntryMode;
pub use arguments::{
    InstallFetchArgs,
    InstallLockfileArgs,
    InstallMaterializationArgs,
    LockfileUpdateArgs,
};

pub(crate) use pnpr_link::{
    PnprLink,
    PnprLockfilePolicy,
};
pub(crate) use pnpr_pnpmfile::{
    PnprTarget,
    pnpr_target,
    uses_pnpr_server,
};
pub(crate) use pnpr_resolution::{
    install_selected_via_pnpr,
    install_via_pnpr,
    resolves_locally_after,
};

mod arguments;

use crate::{
    State,
    cli_args::{
        legacy_pnpm_field::warn_ignored_pnpm_manifest_fields,
        lockfile_dir::LockfileDirArg,
        override_version_references::warn_deprecated_override_version_references,
        package_manager::read_root_manifest_json,
        pipelines::InstallFamilySelection,
        recursive::discover_workspace_projects,
        supported_architectures::SupportedArchitecturesArgs,
    },
};
use clap::{
    Args,
    ValueEnum,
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
use pnpm_config::NodeLinker;
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    MaybeLazyLockfile,
};
use pnpm_modules_yaml::IncludedDependencies;
use pnpm_package_manager::{
    InstallFrozenLockfileError,
    LockfileVerificationOverride,
    PolicyExcludes,
    SkippedSnapshots,
    TarballPrefetcher,
    UpToDateFastPathCheck,
    UpdateSeedPolicy,
    WantedLockfileSatisfactionCheck,
    WorkspaceInstallSelection,
    build_resolution_verifiers,
    config_exotic_subdeps_policy,
    install_already_up_to_date,
    install_already_up_to_date_from_records,
    install_already_up_to_date_per_project,
    materialization_closure,
    merge_filtered_wanted_lockfile,
    report_merged_lockfile_conflicts,
    verified_project_workspace_dirs,
    wanted_lockfile_satisfies_workspace,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_pnpr_client::{
    PnprClient,
    PnprClientError,
    PublishConfig,
    ResolveProject,
    ResolveProjectsOptions,
    VerifyLockfileOptions,
};
use pnpm_reporter::Reporter;
use pnpr_config_validation::DryRunIncompatibleWithPnpr;
use pnpr_lockfile::{
    LocalLockfileInstall,
    full_workspace_importer_ids,
    install_from_local_lockfile,
    link_pnpr_lockfile,
    merge_and_save_pnpr_lockfile,
    pnpr_lockfile_dir,
    selection_importer_ids,
    verify_frozen_pnpr_preflight,
};
use pnpr_pnpmfile::{
    check_frozen_pnpmfile,
    record_pnpmfile,
};
use pnpr_request::{
    PnprBenchmarkRegistryOverride,
    PnprRequestInputs,
    check_pnpr_applied_settings,
    pnpr_catalogs,
    pnpr_request_inputs,
    resolve_projects_for_pnpr,
    resolve_projects_options,
};
use pnpr_resolution::{
    PnprSession,
    install_via_pnpr_inner,
    prefetch_allowed,
};
use pnpr_verification::{
    state_resolution_verifiers,
    verify_pnpr_input_lockfile,
    verify_settled_pnpr_lockfile,
};

use std::path::PathBuf;

/// `--node-linker` value parser. CLI mirror of
/// [`pnpm_config::NodeLinker`] so the config crate stays free
/// of `clap` as a dependency. Converted to the canonical enum at
/// the CLI/Install boundary via [`Self::into_config`].
#[derive(Debug, Clone, Copy, ValueEnum)]
#[clap(rename_all = "kebab-case")]
pub enum NodeLinkerArg {
    Isolated,
    Hoisted,
    Pnp,
}

impl NodeLinkerArg {
    #[inline]
    pub(crate) fn into_config(self) -> NodeLinker {
        match self {
            NodeLinkerArg::Isolated => NodeLinker::Isolated,
            NodeLinkerArg::Hoisted => NodeLinker::Hoisted,
            NodeLinkerArg::Pnp => NodeLinker::Pnp,
        }
    }
}

#[derive(Debug, Default, Clone, Args)]
#[expect(clippy::struct_excessive_bools, reason = "flags mirror `pnpm install`'s CLI options")]
pub struct InstallDependencyOptions {
    /// Install only production dependencies. devDependencies are skipped,
    /// and removed if already installed.
    #[arg(short = 'P', long, visible_alias = "production")]
    prod: bool,
    /// Install only devDependencies. Regular dependencies are skipped, and
    /// removed if already installed.
    #[arg(short = 'D', long)]
    dev: bool,
    /// Include optionalDependencies even when the configured default excludes them.
    #[arg(long, overrides_with = "no_optional")]
    optional: bool,
    /// Don't install optionalDependencies.
    #[arg(long, overrides_with = "optional")]
    no_optional: bool,
}

impl InstallDependencyOptions {
    pub(crate) fn apply(&self, config: &mut pnpm_config::Config) {
        if self.optional || self.no_optional {
            config.cli_settings.insert("optional".to_string());
        }
        config.optional = resolve_bool_override(self.optional, self.no_optional, config.optional);
    }

    /// Convert the dependency options to an iterator of [`DependencyGroup`]
    /// which filters the types of dependencies to install.
    pub(crate) fn dependency_groups(
        &self,
        include_optional: bool,
    ) -> impl Iterator<Item = DependencyGroup> {
        let &InstallDependencyOptions { prod, dev, optional, no_optional } = self;
        included_dependency_groups(
            prod,
            dev,
            resolve_bool_override(optional, no_optional, include_optional),
        )
    }
}

/// The dependency groups an install resolves and materializes, given the
/// `--prod` / `--dev` filter and whether optional dependencies are
/// included.
///
/// Shared with `add`, which takes the same two flags through `pnpm
/// install <pkg>`.
pub(crate) fn included_dependency_groups(
    prod: bool,
    dev: bool,
    include_optional: bool,
) -> impl Iterator<Item = DependencyGroup> {
    // `--prod` wins over `--dev`.
    let (has_prod, has_dev) = if prod {
        (true, false)
    } else if dev {
        (false, true)
    } else {
        (true, true)
    };
    std::iter::empty()
        .chain(has_prod.then_some(DependencyGroup::Prod))
        .chain(has_dev.then_some(DependencyGroup::Dev))
        .chain(include_optional.then_some(DependencyGroup::Optional))
}

#[derive(Debug, Default, Clone, Args)]
pub struct InstallArgs {
    #[clap(flatten)]
    pub dependency_options: InstallDependencyOptions,
    /// Restrict which optional dependencies are installed, by CPU
    /// (`--cpu`), OS (`--os`), and C library (`--libc`).
    #[clap(flatten)]
    pub supported_architectures: SupportedArchitecturesArgs,
    #[clap(flatten)]
    pub scripts: crate::cli_args::install_options::ScriptExecutionArgs,
    #[clap(flatten)]
    pub network_cache: crate::cli_args::install_options::OfflineArgs,
    #[clap(flatten)]
    pub lockfile: InstallLockfileArgs,
    #[clap(flatten)]
    pub lockfile_updates: LockfileUpdateArgs,
    #[clap(flatten)]
    pub fetching: InstallFetchArgs,
    #[clap(flatten)]
    pub materialization: InstallMaterializationArgs,
}

/// Resolve a boolean whose CLI surface is a `--flag` / `--no-flag` pair
/// against the yaml/`.npmrc` `config` value. The pair's mutual
/// `overrides_with` collapses both spellings in one argv to the
/// last-specified, so at most one of `force_on` / `force_off` is ever
/// set: a set flag wins over `config` in its own direction and an unset
/// pair falls through to it. Mirrors pnpm, where a CLI boolean overrides
/// the workspace/`.npmrc` value either way (nopt's `--no-` negation).
pub(crate) fn resolve_bool_override(force_on: bool, force_off: bool, config: bool) -> bool {
    force_on || (config && !force_off)
}

impl InstallArgs {
    /// The install args for a reinstall triggered by an out-of-band change to
    /// the install inputs. Forces a fresh resolution so the changed
    /// inputs re-resolve rather than reusing (or failing against) the
    /// stale lockfile.
    pub(crate) fn for_reresolving_install() -> Self {
        Self {
            lockfile: InstallLockfileArgs {
                no_frozen: true,
                no_prefer_frozen: true,
                ..Default::default()
            },
            ..Self::default()
        }
    }

    /// `--frozen-lockfile` / `--no-frozen-lockfile` layered over the
    /// `frozenLockfile` setting.
    pub(crate) fn effective_frozen_lockfile(&self, config: &pnpm_config::Config) -> bool {
        self.configured_frozen_lockfile(config).unwrap_or(false)
    }

    /// A `--filter` selector that names dependencies installs only from the
    /// lockfile, so it makes the install frozen.
    fn configured_frozen_lockfile(&self, config: &pnpm_config::Config) -> Option<bool> {
        if !config.dependency_filters.is_empty() {
            return Some(true);
        }
        self.frozen_lockfile_flag().or(config.frozen_lockfile)
    }

    /// Reject the flags that would resolve or skip the install a
    /// [`pnpm_config::Config::dependency_filters`] selector narrows.
    fn check_dependency_filters(&self, config: &pnpm_config::Config) -> miette::Result<()> {
        let Some(selector) = config.dependency_selector() else { return Ok(()) };
        let conflict = [
            (self.lockfile.fix, "--fix-lockfile"),
            (self.lockfile.only, "--lockfile-only"),
            (!self.frozen_lockfile_flag().unwrap_or(true), "--no-frozen-lockfile"),
            (self.materialization.dry_run, "--dry-run"),
            (
                !config.enable_modules_dir && !config.enable_global_virtual_store,
                "enableModulesDir: false",
            ),
            (config.virtual_store_only, "virtualStoreOnly"),
            (config.exclude_links_from_lockfile, "excludeLinksFromLockfile"),
            (config.pnpr_server.is_some(), "a pnpr server"),
        ]
        .into_iter()
        .find_map(|(conflicts, setting)| conflicts.then_some(setting));
        match conflict {
            Some(conflict) => {
                Err(DependencySelectorConflict { selector: selector.to_string(), conflict }.into())
            }
            None => Ok(()),
        }
    }

    /// `--frozen-lockfile` / `--no-frozen-lockfile` as typed on the command
    /// line, before the `frozenLockfile` setting is layered under it.
    pub(crate) fn frozen_lockfile_flag(&self) -> Option<bool> {
        self.lockfile.frozen_flag()
    }

    /// Package names allowed to run lifecycle (build) scripts during this install.
    pub fn allow_build(&self) -> &[String] {
        &self.materialization.allow_build
    }

    pub async fn run<Reporter: self::Reporter + 'static>(self, state: State) -> miette::Result<()> {
        Box::pin(self.run_inner::<Reporter>(state, None, None)).await
    }

    pub(crate) async fn run_prepared<Reporter: self::Reporter + 'static>(
        self,
        state: State,
        prepared: Option<pnpm_package_manager::PreparedFrozenInstall>,
    ) -> miette::Result<()> {
        Box::pin(self.run_inner::<Reporter>(state, None, prepared)).await
    }

    pub(crate) async fn run_selected_prepared<Reporter: self::Reporter + 'static>(
        self,
        state: State,
        selection: InstallFamilySelection,
        prepared: Option<pnpm_package_manager::PreparedFrozenInstall>,
    ) -> miette::Result<()> {
        Box::pin(self.run_inner::<Reporter>(state, Some(selection), prepared)).await
    }

    #[cfg_attr(
        dylint_lib = "perfectionist",
        expect(
            perfectionist::constant_branch_parameter,
            reason = "`selection` passes through to the install; the only branches that name it are `.await` desugarings"
        )
    )]
    async fn run_inner<Reporter: self::Reporter + 'static>(
        self,
        state: State,
        selection: Option<InstallFamilySelection>,
        prepared: Option<pnpm_package_manager::PreparedFrozenInstall>,
    ) -> miette::Result<()> {
        state.http_client.set_warning_handler(pnpm_reporter::emit_global_warning::<Reporter>);
        self.check_dependency_filters(state.config)?;
        let frozen_lockfile = self.resolve_frozen_lockfile(&state)?;
        let lockfile_path = state.lockfile_path();
        let link = self.resolve_link_options(state.config, &lockfile_path, frozen_lockfile);
        if state.config.pnpr_server.is_some() && self.materialization.dry_run {
            return Err(DryRunIncompatibleWithPnpr.into());
        }
        if let Some(target) = pnpr_target::<Reporter>(&state, &link).await? {
            let server = target.server;
            let installed = Box::pin(install_via_pnpr_inner::<Reporter>(
                &state,
                target,
                selection.as_ref(),
                link,
            ))
            .await;
            match installed {
                Err(error) if resolves_locally_after::<Reporter>(&error, server) => {
                    let link =
                        self.resolve_link_options(state.config, &lockfile_path, frozen_lockfile);
                    self.run_local::<Reporter>(&state, link, selection.as_ref(), prepared).await?;
                }
                installed => installed?,
            }
        } else {
            self.run_local::<Reporter>(&state, link, selection.as_ref(), prepared).await?;
        }
        // Resolution watch senders must close inline; only inert manifest and lockfile data
        // may outlive the command through background destruction.
        pnpm_fs::background_drop((state.lockfile, state.manifest, selection));
        Ok(())
    }

    fn resolve_link_options<'a>(
        &self,
        config: &pnpm_config::Config,
        lockfile_path: &'a std::path::Path,
        frozen_lockfile: bool,
    ) -> PnprLink<'a> {
        PnprLink {
            dependency_groups: self.dependency_options.dependency_groups(config.optional).collect(),
            supported_architectures: self.supported_architectures.apply_to(
                config.supported_architectures.clone(),
            ),
            node_linker: self.materialization.node_linker
                .map(NodeLinkerArg::into_config)
                .unwrap_or(config.node_linker),
            skip_runtimes: config.skip_runtimes || self.materialization.no_runtime,
            lockfile_path: Some(lockfile_path),
            use_state_lockfile: true,
            save_workspace_manifest: true,
            lockfile: PnprLockfilePolicy {
                frozen: frozen_lockfile,
                prefer_frozen: self
                    .prefer_frozen_override()
                    .unwrap_or(config.prefer_frozen_lockfile),
                update_patches: false,
                update_checksums: self.lockfile_updates.update_checksums,
                fix: self.lockfile.fix,
                only: self.lockfile.only,
                ignore_manifest_check: self.lockfile.ignore_manifest_check,
                trust: resolve_bool_override(
                    self.lockfile_updates.trust_lockfile,
                    self.lockfile_updates.no_trust_lockfile,
                    config.trust_lockfile,
                ),
            },
        }
    }

    fn prefer_frozen_override(&self) -> Option<bool> {
        prefer_frozen_lockfile_override(
            self.lockfile.fix,
            self.lockfile.prefer_frozen,
            self.lockfile.no_prefer_frozen,
        )
    }

    fn build_local_install<'a>(
        &self,
        state: &'a State,
        link: PnprLink<'a>,
    ) -> pnpm_package_manager::Install<'a, Vec<DependencyGroup>> {
        let install_lockfile = if self.lockfile.fix {
            MaybeLazyLockfile::Repair(&state.lockfile)
        } else {
            MaybeLazyLockfile::Lazy(&state.lockfile)
        };
        let mut base_install = state.install(link.dependency_groups);
        base_install.lockfile_policy.frozen = link.lockfile.frozen;
        base_install.lockfile_policy.prefer_frozen = self.prefer_frozen_override();
        base_install.lockfile_policy.ignore_manifest_check = link.lockfile.ignore_manifest_check;
        base_install.lockfile_policy.trust = link.lockfile.trust;
        base_install.lockfile_policy.update_checksums = self.lockfile_updates.update_checksums;
        base_install.lockfile_policy.excludes = PolicyExcludes::Persist;
        // A trust flag reaches only these options, while the repeat check
        // compares the configured `trustLockfile`, so it cannot vouch for
        // an install whose flag overrides the setting. `pnpm ci` cleans
        // before installing. A dry run must skip the check because it can
        // restore a missing lockfile or refresh the workspace state.
        base_install.lockfile_policy.disable_optimistic_repeat =
            !state.config.dependency_filters.is_empty()
                || self.materialization.entry_mode.is_clean_install()
                || self.materialization.dry_run
                || self.materialization.verify_deps_before_run_install
                || link.lockfile.trust != state.config.trust_lockfile;
        base_install.execution.skip_runtimes = link.skip_runtimes;
        base_install.execution.node_linker = link.node_linker;
        base_install.execution.lockfile_only = link.lockfile.only;
        base_install.execution.dry_run = self.materialization.dry_run;
        base_install.resolution.update_seed_policy = if self.lockfile.fix {
            UpdateSeedPolicy::FixLockfile
        } else {
            UpdateSeedPolicy::KeepAll
        };
        base_install.context.lockfile_path = link.lockfile_path;
        base_install.context.lockfile = install_lockfile;
        base_install.projects.supported_architectures = link.supported_architectures;
        base_install
    }

    async fn run_local<Reporter: self::Reporter + 'static>(
        &self,
        state: &State,
        link: PnprLink<'_>,
        selection: Option<&InstallFamilySelection>,
        prepared: Option<pnpm_package_manager::PreparedFrozenInstall>,
    ) -> miette::Result<()> {
        let install = self.build_local_install(state, link);
        match selection {
            Some(selection) => {
                install.run_selected_prepared::<Reporter>(
                    workspace_install_selection(selection),
                    prepared,
                )
                .await
            }
            None => install.run_prepared::<Reporter>(prepared).await,
        }
        .wrap_err("installing dependencies")
    }

    /// Whether this install runs frozen.
    ///
    /// `--fix-lockfile` rewrites the lockfile, so it is never frozen. On
    /// CI a project that already has a non-empty lockfile installs frozen
    /// by default, unless the run is `--lockfile-only` or the effective
    /// `preferFrozenLockfile` is `false`.
    fn resolve_frozen_lockfile(&self, state: &State) -> miette::Result<bool> {
        if self.lockfile.fix {
            return Ok(false);
        }
        if let Some(value) = self.configured_frozen_lockfile(state.config) {
            return Ok(value);
        }
        let prefer_frozen =
            self.prefer_frozen_override().unwrap_or(state.config.prefer_frozen_lockfile);
        let ci_frozen = state.config.ci && !self.lockfile.only && prefer_frozen;
        if !ci_frozen {
            return Ok(false);
        }
        Ok(state.lockfile
            .get()?
            .is_some_and(|lockfile| !lockfile.is_empty()))
    }
}

pub(crate) fn workspace_install_selection(
    selection: &InstallFamilySelection,
) -> WorkspaceInstallSelection<'_> {
    WorkspaceInstallSelection {
        all_projects: &selection.projects,
        project_dependencies: &selection.project_dependencies,
        ordered_dirs: &selection.ordered_dirs,
        selected_dirs: selection.selected_dirs.as_ref(),
        edited_dirs: None,
        install: selection.install.as_install_targets(),
        active_manifest_is_standin: selection.active_manifest_is_standin,
        workspace_cycles: selection.workspace_cycles
            .as_ref()
            .map_or(pnpm_package_manager::PrecomputedWorkspaceCycles::Unknown, |cycles| {
                pnpm_package_manager::PrecomputedWorkspaceCycles::Known(
                    (!cycles.is_empty()).then_some(cycles.as_slice()),
                )
            }),
    }
}

/// A `--filter` selector that names dependencies, combined with a flag or
/// setting that does not install from the lockfile as it is.
#[derive(Debug, Display, Error, Diagnostic)]
#[display(r#"The "{selector}" selector cannot be combined with {conflict}"#)]
#[diagnostic(
    code(ERR_PNPM_DEPENDENCY_SELECTOR_CONFLICT),
    help("A --filter selector that names dependencies installs them from the lockfile as it is")
)]
struct DependencySelectorConflict {
    #[error(not(source))]
    selector: String,
    #[error(not(source))]
    conflict: &'static str,
}

/// `--prefer-frozen-lockfile` / `--no-prefer-frozen-lockfile` map to
/// `Option<bool>`: `Some` when either flag is set, `None` otherwise (use
/// config). The pair's mutual `overrides_with` collapses both spellings
/// to the last-specified, so at most one is set. `--fix-lockfile`
/// rewrites the lockfile, so it never prefers the frozen one.
fn prefer_frozen_lockfile_override(
    fix_lockfile: bool,
    prefer_frozen_lockfile: bool,
    no_prefer_frozen_lockfile: bool,
) -> Option<bool> {
    if fix_lockfile {
        return Some(false);
    }
    if prefer_frozen_lockfile {
        return Some(true);
    }
    no_prefer_frozen_lockfile.then_some(false)
}

#[cfg(test)]
mod tests;

mod fast_path;

mod frozen_validation;

mod pnpr_config_validation;

mod pnpr_link;

mod pnpr_local_specs;

mod pnpr_pnpmfile;

mod pnpr_request;

mod pnpr_lockfile;

mod pnpr_resolution;

mod pnpr_verification;
