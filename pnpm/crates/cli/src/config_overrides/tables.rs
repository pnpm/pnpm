use super::{
    ConfigOverrides,
    parse_bool,
    tokens::{
        parse_bool_or_enum,
        parse_enum,
    },
};
use pnpm_config::ColorMode;
use pnpm_network::normalize_registry_url;

impl ConfigOverrides {
    pub(super) fn boolean_setting(&mut self, key: &str) -> Option<&mut Option<bool>> {
        Some(match key {
            "allow-unused-patches" => &mut self.allow_unused_patches,
            "dangerously-allow-all-builds" => &mut self.dangerously_allow_all_builds,
            "deploy-all-files" => &mut self.deploy_all_files,
            "force-ignores-platform" => &mut self.force_ignores_platform,
            "force-legacy-deploy" => &mut self.force_legacy_deploy,
            "frozen-store" => &mut self.frozen_store,
            "hoist" => &mut self.hoist,
            "ignore-workspace-root-check" => &mut self.ignore_workspace_root_check,
            "inject-workspace-packages" => &mut self.inject_workspace_packages,
            "lockfile" => &mut self.lockfile,
            "lockfile-include-tarball-url" => &mut self.lockfile_include_tarball_url,
            "merge-git-branch-lockfiles" => &mut self.merge_git_branch_lockfiles,
            "minimum-release-age-ignore-missing-time" => {
                &mut self.minimum_release_age_ignore_missing_time
            }
            "minimum-release-age-strict" => &mut self.minimum_release_age_strict,
            "offline" => &mut self.offline,
            "optimistic-repeat-install" => &mut self.optimistic_repeat_install,
            "optional" => &mut self.optional,
            "package-lock" => &mut self.package_lock,
            "prefer-frozen-lockfile" => &mut self.prefer_frozen_lockfile,
            "prefer-offline" => &mut self.prefer_offline,
            "prune-direct-dependencies" => &mut self.prune_direct_dependencies,
            "shamefully-hoist" => &mut self.shamefully_hoist,
            "shared-workspace-lockfile" => &mut self.shared_workspace_lockfile,
            "side-effects-cache" => &mut self.side_effects_cache,
            "strict-peer-dependencies" => &mut self.strict_peer_dependencies,
            "trust-lockfile" => &mut self.trust_lockfile,
            "verify-store-integrity" => &mut self.verify_store_integrity,
            "virtual-store-only" => &mut self.virtual_store_only,
            _ => return self.execution_setting(key),
        })
    }

    fn execution_setting(&mut self, key: &str) -> Option<&mut Option<bool>> {
        Some(match key {
            "bail" => &mut self.bail,
            "ci" => &mut self.ci,
            "embed-readme" => &mut self.embed_readme,
            "engine-strict" => &mut self.engine_strict,
            "ignore-pnpmfile" => &mut self.ignore_pnpmfile,
            "ignore-scripts" => &mut self.ignore_scripts,
            "pending" => &mut self.pending,
            "progress" => &mut self.progress,
            "reverse" => &mut self.reverse,
            "shell-emulator" => &mut self.shell_emulator,
            "skip-manifest-obfuscation" => &mut self.skip_manifest_obfuscation,
            "sort" => &mut self.sort,
            _ => return None,
        })
    }

    pub(super) fn set_mode(&mut self, key: &str, value: &str) -> bool {
        match key {
            "link-workspace-packages" => self.link_workspace_packages = parse_bool_or_enum(value),
            "save-workspace-protocol" => self.save_workspace_protocol = parse_bool_or_enum(value),
            "color" => {
                self.color = parse_bool(value)
                    .map(|enabled| if enabled { ColorMode::Always } else { ColorMode::Never })
                    .or_else(|| parse_enum(value.to_owned()));
            }
            _ => return false,
        }
        true
    }

    pub(super) fn set_network_option(&mut self, key: &str, value: &str) -> bool {
        match key {
            "registry" => {
                self.registry = Some(normalize_registry_url(value).into_owned());
            }
            "scope" => {
                self.scope = Some(value.to_string());
            }
            "https-proxy" => {
                self.https_proxy = Some(value.to_string());
            }
            "http-proxy" => {
                self.http_proxy = Some(value.to_string());
            }
            "no-proxy" => {
                self.no_proxy = Some(value.to_string());
            }
            "maxsockets" => {
                self.maxsockets = value.parse().ok();
            }
            "max-sockets" => {
                self.max_sockets = value.parse().ok();
            }
            _ => return false,
        }
        true
    }

    pub(super) fn set_dependency_policy_option(&mut self, key: &str, value: &str) -> bool {
        match key {
            "minimum-release-age" => {
                self.minimum_release_age = value.parse().ok();
            }
            "minimum-release-age-exclude" => {
                self.minimum_release_age_exclude.get_or_insert_default().push(value.to_string());
            }
            "pm-on-fail" => {
                self.pm_on_fail = parse_enum(value.to_owned());
            }
            "runtime-on-fail" => {
                self.runtime_on_fail = parse_enum(value.to_owned());
            }
            "verify-deps-before-run" => {
                self.verify_deps_before_run = value.parse().ok();
            }
            "trust-policy-exclude" => {
                self.trust_policy_exclude.get_or_insert_default().push(value.to_string());
            }
            "trust-policy-ignore-after" => {
                self.trust_policy_ignore_after = value.parse().ok();
            }
            _ => return false,
        }
        true
    }

    pub(super) fn set_layout_option(&mut self, key: &str, value: &str) -> bool {
        match key {
            "global-dir" => {
                self.global_dir = Some(value.to_string());
            }
            "hoist-pattern" => {
                self.hoist_pattern.get_or_insert_default().push(value.to_string());
            }
            "modules-dir" => {
                self.modules_dir = Some(value.to_string());
            }
            "node-linker" => {
                self.node_linker =
                    serde_json::from_str(value).ok().or_else(|| parse_enum(value.to_owned()));
            }
            "public-hoist-pattern" => {
                self.public_hoist_pattern.get_or_insert_default().push(value.to_string());
            }
            "virtual-store-dir" => {
                self.virtual_store_dir = Some(value.to_string());
            }
            _ => return false,
        }
        true
    }

    pub(super) fn set_install_execution_option(&mut self, key: &str, value: &str) -> bool {
        match key {
            "child-concurrency" => {
                self.child_concurrency = value.parse().ok();
            }
            "package-import-method" => {
                self.package_import_method = parse_enum(value.to_owned());
            }
            _ => return false,
        }
        true
    }
}
