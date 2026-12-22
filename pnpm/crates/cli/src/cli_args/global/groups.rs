use super::{
    super::reporter::EventFilter,
    activation::{
        ActivationBinSets,
        ArtifactCleanupError,
        activate_global_install_with_extra_bin_names,
        get_actual_bin_names,
        hash_linked_packages,
    },
    cleanup::discard_install_dir_on_error,
    emit_global_summary,
    global_approval_store,
    global_group_config,
    install::{
        GlobalInstallTarget,
        GroupActivation,
        GroupInstall,
        run_group_install,
    },
    registries_with_default,
    remove::{
        cleanup_replaced_global_installs,
        collect_existing_global_installs,
        snapshot_global_package,
    },
    selectors::{
        replacement_aliases,
        should_replace_existing_package,
    },
    shims::{
        ReplacedGlobalBinPlan,
        bin_names_of_other_groups,
        check_virtual_shim_conflicts,
        link_global_bins,
        plan_replaced_global_bins,
        restore_virtual_shims,
    },
    skills::{
        links_of_other_groups,
        prepare_skill_link_replacement,
    },
    update_selectors::missing_file_source_warning,
    warn_global,
};
use crate::cli_args::global_bin_lock::acquire_global_bin_lock;
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_cmd_shim::{
    Host as CmdShimHost,
    PackageBinSource,
};
use pnpm_config::Config;
use pnpm_global::{
    GlobalPackageInfo,
    check_global_bin_conflicts,
    create_global_cache_key,
    create_install_dir,
    get_hash_link,
    read_direct_dependencies,
    read_installed_packages,
};
use pnpm_lockfile::Lockfile;
use pnpm_package_is_installable::SupportedArchitectures;
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::Reporter;
use std::{
    collections::HashSet,
    fs,
    path::{
        Path,
        PathBuf,
    },
};
mod update;

use pnpm_modules_yaml::{
    Host as ModulesHost,
    read_modules_manifest,
};

impl GlobalInstallTarget<'_> {
    /// Install each `add -g` group in turn, stopping at the first that fails.
    /// The reporter prints only the first summary, so the groups close with
    /// one summary that lists the packages of all of them. A failed command
    /// prints none: a group that fails activation has already reported its
    /// packages as added.
    pub(super) async fn add_groups<Reporter: self::Reporter + 'static>(
        &self,
        groups: &[Vec<String>],
        range_spec_style: RangeSpecStyle,
        supported_architectures: Option<SupportedArchitectures>,
        allow_build: &[String],
    ) -> miette::Result<()> {
        let filter = EventFilter::GlobalUpdateMaterialization.apply();
        for group in groups {
            self.add_group::<Reporter>(
                group,
                range_spec_style,
                supported_architectures.clone(),
                allow_build,
            )
            .await?;
        }
        drop(filter);
        emit_global_summary::<Reporter>(self.global_pkg_dir);
        Ok(())
    }

    /// Install one `add -g` group and activate it over the groups it
    /// replaces.
    pub(super) async fn add_group<Reporter: self::Reporter + 'static>(
        &self,
        group: &[String],
        range_spec_style: RangeSpecStyle,
        supported_architectures: Option<SupportedArchitectures>,
        allow_build: &[String],
    ) -> miette::Result<()> {
        let install_dir = create_install_dir(self.global_pkg_dir)
            .into_diagnostic()
            .wrap_err("create global install dir")?;
        let config = Box::pin(run_group_install::<Reporter>(GroupInstall {
            base_config: self.base_config,
            global_pkg_dir: self.global_pkg_dir,
            install_dir: &install_dir,
            selectors: group,
            range_spec_style,
            supported_architectures,
            allow_build,
            lockfile_only: false,
        }))
        .await?;

        self.activate_added_group::<Reporter>(&install_dir, config)
    }

    fn activate_added_group<Reporter: self::Reporter>(
        &self,
        install_dir: &Path,
        config: &Config,
    ) -> miette::Result<()> {
        let pkgs = read_installed_packages(install_dir);
        let dependencies = read_direct_dependencies(install_dir);
        let aliases = dependency_aliases(&dependencies);
        let aliases_to_replace = replacement_aliases(&aliases);
        let _global_bin_lock = discard_install_dir_on_error(
            install_dir,
            acquire_global_bin_lock(self.global_bin_dir),
        )?;

        let bins_to_skip = self.check_activation_conflicts(install_dir, &pkgs, |existing| {
            should_replace_existing_package(existing, &aliases, &aliases_to_replace)
        })?;

        let retained_bin_names = discard_install_dir_on_error(
            install_dir,
            get_actual_bin_names::<CmdShimHost>(&pkgs, &bins_to_skip),
        )?;
        let existing = discard_install_dir_on_error(
            install_dir,
            collect_existing_global_installs(
                self.global_pkg_dir,
                &aliases,
                &aliases_to_replace,
                &retained_bin_names,
            )
            .wrap_err("scan existing global installs"),
        )?;
        let cache_hash = create_global_cache_key(&aliases, &registries_with_default(config));
        self.activate_group::<Reporter>(
            &GroupActivation {
                install_dir,
                pkgs: &pkgs,
                dependencies: &dependencies,
                bins_to_skip: &bins_to_skip,
                retained_bin_names: &retained_bin_names,
                groups_to_replace: &existing.groups_to_replace,
                protected_bins: &existing.protected_bins,
                hash: &cache_hash,
            },
            config,
        )
    }

    fn check_activation_conflicts(
        &self,
        install_dir: &Path,
        pkgs: &[PackageBinSource],
        should_replace: impl Fn(&GlobalPackageInfo) -> bool,
    ) -> miette::Result<HashSet<String>> {
        discard_install_dir_on_error(
            install_dir,
            check_virtual_shim_conflicts(pkgs, self.global_bin_dir),
        )?;
        discard_install_dir_on_error(
            install_dir,
            super::crates::check_crate_bin_conflicts(self.global_pkg_dir, pkgs),
        )?;
        discard_install_dir_on_error(
            install_dir,
            check_global_bin_conflicts(
                self.global_pkg_dir,
                self.global_bin_dir,
                pkgs,
                should_replace,
            ),
        )
    }

    /// Link the group's bins into the global bin directory over the groups
    /// it replaces, then remove those groups.
    fn activate_group<Reporter: self::Reporter>(
        &self,
        activation: &GroupActivation<'_>,
        config: &Config,
    ) -> miette::Result<()> {
        let replacement_plan = self.replacement_plan(activation, activation.retained_bin_names)?;
        let other_links = discard_install_dir_on_error(
            activation.install_dir,
            prepare_skill_link_replacement(
                self.global_pkg_dir,
                activation.install_dir,
                activation.groups_to_replace,
            ),
        )?;
        let activated = self.activate_bins(activation, &replacement_plan)?;
        warn_on_leftover::<Reporter>(activated.leftover_backup.as_ref());
        let skills = pnpm_package_manager::resync_global_agent_skills(
            config,
            activation.install_dir,
            &other_links,
        );
        let leftover = cleanup_replaced_global_installs(
            self.global_pkg_dir,
            self.global_bin_dir,
            activation.groups_to_replace,
            activation.hash,
            &activated.activated_bins,
            activation.protected_bins,
            &replacement_plan.restored_bin_names(),
        )
        .wrap_err("remove existing global installs")?;
        warn_on_leftover::<Reporter>(leftover.as_ref());
        skills.wrap_err("reconcile skills of the activated global install")?;
        Ok(())
    }

    fn activate_bins(
        &self,
        activation: &GroupActivation<'_>,
        replacement_plan: &ReplacedGlobalBinPlan,
    ) -> miette::Result<super::activation::Activation> {
        let hash_link = get_hash_link(self.global_pkg_dir, activation.hash);
        let linked_pkgs = hash_linked_packages(activation.pkgs, activation.install_dir, &hash_link);
        activate_global_install_with_extra_bin_names::<CmdShimHost>(
            activation.install_dir,
            &hash_link,
            self.global_bin_dir,
            activation.pkgs,
            activation.bins_to_skip,
            ActivationBinSets {
                extra: &replacement_plan.affected_bin_names,
                required: activation.retained_bin_names,
            },
            || {
                link_global_bins(
                    self.base_config,
                    &hash_link,
                    &linked_pkgs,
                    activation.dependencies,
                    self.global_bin_dir,
                    activation.bins_to_skip,
                )?;
                restore_virtual_shims(&replacement_plan.shims_to_restore, self.global_bin_dir)
            },
        )
        .wrap_err("activate global install")
    }

    fn replacement_plan(
        &self,
        activation: &GroupActivation<'_>,
        prospective_bins: &HashSet<String>,
    ) -> miette::Result<ReplacedGlobalBinPlan> {
        discard_install_dir_on_error(
            activation.install_dir,
            plan_replaced_global_bins(
                activation.groups_to_replace,
                self.global_bin_dir,
                prospective_bins,
                activation.protected_bins,
                &crate::shim_dispatch::global_shims_setting(),
            ),
        )
    }
}

/// The modules manifest is what an install leaves behind, so it answers what
/// equal lockfiles cannot: whether the tree they describe is still on disk.
fn is_materialized(install_dir: &Path) -> bool {
    read_modules_manifest::<ModulesHost>(&install_dir.join("node_modules"))
        .is_ok_and(|manifest| manifest.is_some())
}

fn lockfiles_are_equal(active_dir: &Path, candidate_dir: &Path) -> bool {
    let Ok(Some(active)) = Lockfile::load_from_path(&active_dir.join(Lockfile::FILE_NAME)) else {
        return false;
    };
    let Ok(Some(candidate)) = Lockfile::load_from_path(&candidate_dir.join(Lockfile::FILE_NAME))
    else {
        return false;
    };
    active == candidate
}

fn warn_on_leftover<Reporter: self::Reporter>(leftover: Option<&ArtifactCleanupError>) {
    if let Some(leftover) = leftover {
        warn_global::<Reporter>(leftover.to_string());
    }
}

fn dependency_aliases(dependencies: &[(String, String)]) -> Vec<String> {
    dependencies
        .iter()
        .map(|(alias, _)| alias.clone())
        .collect()
}
