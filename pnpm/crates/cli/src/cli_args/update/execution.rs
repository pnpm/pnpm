use super::UpdateArgs;
use crate::{
    cli_args::{
        ecosystem_deps::excludes_only,
        install::{
            PnprLink,
            PnprTarget,
            install_selected_via_pnpr,
            install_via_pnpr,
            pnpr_target,
            resolves_locally_after,
        },
        pipelines::InstallFamilySelection,
        recursive,
    },
    state::{
        State,
        command_lockfile,
    },
};
use miette::Context;
use pnpm_config::Config;
use pnpm_github_actions as github_actions;
use pnpm_matcher::Matcher;
use pnpm_package_manager::{
    Update,
    build_workspace_packages_map,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_reporter::Reporter;
use std::path::Path;

/// The workspace's packages when the update runs inside one.
fn discovered_workspace_packages(
    workspace_root: Option<&Path>,
    config: &Config,
) -> miette::Result<Option<pnpm_resolving_resolver_base::WorkspacePackages>> {
    workspace_root
        .map(|workspace_root| {
            recursive::discover_workspace_projects(workspace_root, config)
                .map(|(projects, _)| build_workspace_packages_map(Some(&projects)))
        })
        .transpose()
        .map(Option::flatten)
}

struct UpdateInputs {
    standalone_dirs: Vec<std::path::PathBuf>,
    include_direct: Vec<DependencyGroup>,
    explicit_groups: pnpm_package_manager::UpdateExplicitGroups,
    update_actions: bool,
    lockfile_path: std::path::PathBuf,
    workspace_packages: Option<pnpm_resolving_resolver_base::WorkspacePackages>,
    actions_root: std::path::PathBuf,
}

impl UpdateInputs {
    fn action_matcher(&self, selectors: &[String], config: &Config) -> Option<Matcher> {
        self.update_actions
            .then(|| crate::github_actions::action_matcher(selectors, config))
            .flatten()
    }

    fn package_selectors(&self, selectors: &[String]) -> Vec<String> {
        if self.update_actions {
            crate::github_actions::without_action_selectors(selectors)
        } else {
            selectors.to_vec()
        }
    }
}

fn update_actions_root(
    state: &State,
    selection: Option<&InstallFamilySelection>,
) -> std::path::PathBuf {
    match (selection, &state.config.workspace_dir) {
        (Some(selection), _) => selection.workspace_root.clone(),
        (None, Some(workspace_dir)) => workspace_dir.clone(),
        (None, None) => state.manifest
            .path()
            .parent()
            .expect("manifest path always has a parent directory")
            .to_path_buf(),
    }
}

impl UpdateArgs {
    #[cfg_attr(
        dylint_lib = "perfectionist",
        expect(
            perfectionist::constant_branch_parameter,
            reason = "the `match` on `selection` picks where the workspace packages come from, `run` passing `None` and `run_selected` a selection; every later update step takes the same `Option`, so one function per caller would duplicate the whole pipeline"
        )
    )]
    pub(super) async fn run_inner<Reporter: self::Reporter + 'static>(
        self,
        state: State,
        selection: Option<InstallFamilySelection>,
        standalone_dirs: Vec<std::path::PathBuf>,
    ) -> miette::Result<()> {
        self.check_flag_combinations()?;
        state.http_client.set_warning_handler(pnpm_reporter::emit_global_warning::<Reporter>);
        let workspace_root = self.check_workspace_option(state.config.workspace_dir.as_deref())?;
        let include_direct = self.dependency_options.include_direct();
        let explicit_groups = self.dependency_options.explicit_groups();
        let update_actions = self.should_update_github_actions(state.config, &include_direct);
        let lockfile_path = state.lockfile_path();
        if self.can_delegate_patch_refresh(update_actions, &include_direct) {
            let link = self.pnpr_patch_link(&state, &lockfile_path);
            if let Some(target) = pnpr_target::<Reporter>(&state, &link).await?
                && run_patch_refresh::<Reporter>(&state, selection.as_ref(), target, link).await?
                    == PatchRefresh::Refreshed
            {
                return Ok(());
            }
        }
        let workspace_packages = match &selection {
            Some(selection) => {
                workspace_root.and_then(|_| build_workspace_packages_map(Some(&selection.projects)))
            }
            None => discovered_workspace_packages(workspace_root, state.config)?,
        };
        let actions_root = update_actions_root(&state, selection.as_ref());
        self.run_local::<Reporter>(
            state,
            selection,
            &UpdateInputs {
                standalone_dirs,
                include_direct,
                explicit_groups,
                update_actions,
                lockfile_path,
                workspace_packages,
                actions_root,
            },
        )
        .await
    }

    async fn run_local<Reporter: self::Reporter + 'static>(
        &self,
        mut state: State,
        mut selection: Option<InstallFamilySelection>,
        inputs: &UpdateInputs,
    ) -> miette::Result<()> {
        let Some(packages) =
            self.select_local_packages::<Reporter>(&state, selection.as_ref(), inputs).await?
        else {
            return Ok(());
        };
        let action_matcher = if self.selection.display.interactive {
            crate::github_actions::action_matcher(&packages, state.config)
        } else {
            inputs.action_matcher(&self.packages, state.config)
        };
        let packages = inputs.package_selectors(&packages);
        if self.updates_packages(&packages) {
            self.run_all_package_steps::<Reporter>(&mut state, &mut selection, inputs, &packages)
                .await?;
        }
        self.update_github_actions::<Reporter>(inputs, action_matcher.as_ref(), state.config).await
    }

    async fn run_all_package_steps<Reporter: self::Reporter + 'static>(
        &self,
        state: &mut State,
        selection: &mut Option<InstallFamilySelection>,
        inputs: &UpdateInputs,
        packages: &[String],
    ) -> miette::Result<()> {
        let engine_outcome =
            self.run_engine_update_step(state, selection.as_mut(), inputs, packages).await?;
        let eco_selectors =
            if engine_outcome.remaining_packages.is_empty() && excludes_only(packages) {
                packages
            } else {
                &engine_outcome.remaining_packages
            };
        let eco_outcome = self.run_ecosystem_update_step::<Reporter>(
            state,
            selection.as_ref(),
            inputs,
            eco_selectors,
        )
        .await?;
        if self.should_run_node_update(
            state,
            selection.as_ref(),
            packages,
            &engine_outcome,
            &eco_outcome,
        ) {
            self.run_package_update_step::<Reporter>(
                state,
                selection.as_mut(),
                inputs,
                &eco_outcome.remaining_node_selectors,
            )
            .await?;
        }
        Ok(())
    }

    async fn run_engine_update_step(
        &self,
        state: &mut State,
        selection: Option<&mut InstallFamilySelection>,
        inputs: &UpdateInputs,
        packages: &[String],
    ) -> miette::Result<crate::cli_args::engine_deps::EngineUpdateOutcome> {
        if self.selection.patches {
            return Ok(crate::cli_args::engine_deps::EngineUpdateOutcome {
                has_engine_deps: false,
                remaining_packages: packages.to_vec(),
                has_regular_deps: true,
            });
        }
        let engine_opts = crate::cli_args::engine_deps::EngineUpdateOptions {
            include_direct: &inputs.include_direct,
            packages,
            latest: self.selection.latest,
            no_save: self.save.no_save,
            save_exact: self.save.exact || state.config.save_exact,
            range_spec_style: self.range_spec_style(state.config),
        };
        Box::pin(crate::cli_args::engine_deps::update_engine_deps(state, selection, &engine_opts))
            .await
    }

    fn should_run_node_update(
        &self,
        state: &State,
        selection: Option<&InstallFamilySelection>,
        packages: &[String],
        engine_outcome: &crate::cli_args::engine_deps::EngineUpdateOutcome,
        eco_outcome: &crate::cli_args::ecosystem_deps::EcosystemUpdateOutcome,
    ) -> bool {
        if !engine_outcome.should_run_package_update(
            packages,
            self.selection.patches,
            self.updates_packages(packages),
        ) {
            return false;
        }
        let updates_all = packages.is_empty() || excludes_only(packages);
        if !updates_all && eco_outcome.remaining_node_selectors.is_empty() {
            return false;
        }
        let has_node_targets = selection
            .map(|selection| !selection.selected_dirs.is_empty())
            .unwrap_or_else(|| state.manifest.path().exists());
        has_node_targets || (selection.is_none() && !eco_outcome.updated_any)
    }

    async fn run_ecosystem_update_step<Reporter: self::Reporter + 'static>(
        &self,
        state: &State,
        selection: Option<&InstallFamilySelection>,
        inputs: &UpdateInputs,
        selectors: &[String],
    ) -> miette::Result<crate::cli_args::ecosystem_deps::EcosystemUpdateOutcome> {
        use crate::cli_args::{
            ecosystem_deps::{
                EcosystemUpdateOutcome,
                EcosystemUpdateStepOptions,
                run_ecosystem_updates_for_selection,
            },
            outdated::ignored_dependencies_matcher,
        };
        if self.selection.patches {
            return Ok(EcosystemUpdateOutcome {
                updated_any: false,
                remaining_node_selectors: selectors.to_vec(),
            });
        }
        let ignored = ignored_dependencies_matcher(state.config);
        run_ecosystem_updates_for_selection::<Reporter>(
            state,
            selection,
            &inputs.standalone_dirs,
            EcosystemUpdateStepOptions {
                bare_names: if self.selection.display.interactive {
                    crate::cli_args::ecosystem_deps::selectors::BareUpdateNames::NodeOnly
                } else {
                    crate::cli_args::ecosystem_deps::selectors::BareUpdateNames::AllEcosystems
                },
                requests_validated: self.dependency_options.ecosystem_requests_validated,
                selectors,
                include_groups: &inputs.include_direct,
                ignore_matcher: ignored.as_ref(),
                latest: self.selection.latest,
                no_save: self.save.no_save,
                lockfile_only: self.install.lockfile_only,
            },
        )
        .await
    }

    async fn run_package_update_step<Reporter: self::Reporter + 'static>(
        &self,
        state: &mut State,
        selection: Option<&mut InstallFamilySelection>,
        inputs: &UpdateInputs,
        remaining_packages: &[String],
    ) -> miette::Result<()> {
        let update = self.prepare_update(state, inputs, remaining_packages)?;
        match selection {
            Some(selection) => update.run_selected::<Reporter>(selection.selected_projects()).await,
            None => update.run::<Reporter>().await,
        }
        .wrap_err("updating dependencies")
    }

    async fn select_local_packages<Reporter: self::Reporter + 'static>(
        &self,
        state: &State,
        selection: Option<&InstallFamilySelection>,
        inputs: &UpdateInputs,
    ) -> miette::Result<Option<Vec<String>>> {
        let packages = inputs.package_selectors(&self.packages);
        let action_matcher = inputs.action_matcher(&self.packages, state.config);
        if !self.selection.display.interactive
            && inputs.update_actions
            && crate::github_actions::selects_actions_only(&self.packages, &packages)
        {
            self.update_github_actions::<Reporter>(inputs, action_matcher.as_ref(), state.config)
                .await?;
            return Ok(None);
        }
        let lockfile = command_lockfile(&state.lockfile, &inputs.lockfile_path)?.document;
        let prompt = self.interactive_options(
            &inputs.include_direct,
            inputs.update_actions,
            &packages,
            action_matcher,
        );
        match selection {
            Some(selection) => {
                self.prompted_or_given_for_projects::<Reporter>(
                    state,
                    (selection, &inputs.standalone_dirs),
                    lockfile,
                    &inputs.actions_root,
                    prompt,
                    packages.clone(),
                )
                .await
            }
            None => {
                self.prompted_or_given::<Reporter>(
                    state,
                    lockfile,
                    &inputs.actions_root,
                    prompt,
                    packages.clone(),
                )
                .await
            }
        }
    }

    fn prepare_update<'a>(
        &'a self,
        state: &'a mut State,
        inputs: &'a UpdateInputs,
        packages: &'a [String],
    ) -> miette::Result<Update<'a>> {
        Ok(Update {
            manifest: &mut state.manifest,
            options: pnpm_package_manager::UpdateOptions {
                resolved_packages: &state.resolved_packages,
                http_client: &state.http_client,
                config: state.config,
                lockfile: command_lockfile(&state.lockfile, &inputs.lockfile_path)?,
                lockfile_only: self.install.lockfile_only,
                selection: pnpm_package_manager::UpdateSelection {
                    packages,
                    depth: self.selection.depth.unwrap_or(usize::MAX),
                    workspace_packages: inputs.workspace_packages.as_ref(),
                    interactive: self.selection.display.interactive,
                    targets: None,
                },
                version: self.version_options(state.config),
            },
            resources: pnpm_package_manager::UpdateResources {
                tarball_mem_cache: std::sync::Arc::clone(&state.tarball_mem_cache),
                http_client_arc: std::sync::Arc::clone(&state.http_client),
                include_direct: inputs.include_direct.clone(),
                explicit_groups: inputs.explicit_groups,
                supported_architectures: self.supported_architectures.apply_to(
                    state.config.supported_architectures.clone(),
                ),
                resolution_observer: None,
                policy_excludes: None,
            },
        })
    }

    /// Run the GitHub Actions half of the update, if this run covers it.
    async fn update_github_actions<Reporter: self::Reporter + 'static>(
        &self,
        inputs: &UpdateInputs,
        matcher: Option<&Matcher>,
        config: &Config,
    ) -> miette::Result<()> {
        if !inputs.update_actions {
            return Ok(());
        }
        github_actions::update::<Reporter>(
            &inputs.actions_root,
            self.selection.latest,
            matcher,
            config.update_config.github_actions_server.as_deref(),
            crate::github_actions::release_age(config)?.as_ref(),
        )
        .await?;
        Ok(())
    }

    /// Whether the package half of the update runs. An interactive run that
    /// ended with no package selected updates only workflow files.
    fn updates_packages(&self, package_selectors: &[String]) -> bool {
        !self.selection.display.interactive || !package_selectors.is_empty()
    }
}

/// What [`run_patch_refresh`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PatchRefresh {
    Refreshed,
    /// The server refused the request, so the update resolves locally.
    ResolveLocally,
}

/// Refresh patches through the pnpr server.
async fn run_patch_refresh<Reporter: self::Reporter + 'static>(
    state: &State,
    selection: Option<&InstallFamilySelection>,
    target: PnprTarget<'_>,
    link: PnprLink<'_>,
) -> miette::Result<PatchRefresh> {
    let server = target.server;
    let refreshed = match selection {
        Some(selection) => {
            install_selected_via_pnpr::<Reporter>(state, target, selection, link).await
        }
        None => install_via_pnpr::<Reporter>(state, target, link).await,
    };
    match refreshed {
        Err(error) if resolves_locally_after::<Reporter>(&error, server) => {
            Ok(PatchRefresh::ResolveLocally)
        }
        refreshed => refreshed.map(|()| PatchRefresh::Refreshed),
    }
}
