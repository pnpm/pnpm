use super::{
    WorkspaceSettings,
    explicit_or_default,
    explicit_pattern,
};
use crate::{
    Config,
    api::{
        EnvVar,
        GetCurrentDir,
        GetHomeDir,
        LinkProbe,
    },
    naming_cases::to_camel_case,
};
use pnpm_workspace::{
    VIRTUAL_STORE_FIELD_ALIASES,
    WORKSPACE_FIELD_ALIASES,
};
use std::path::Path;

type Reset = fn(&mut Config, &Config);
fn apply_named_reset(
    config: &mut Config,
    defaults: &Config,
    selection: (&[(String, Reset)], &str),
) -> bool {
    let (resets, key) = selection;
    let Some((_, reset)) = resets
        .iter()
        .find(|(name, _)| name == key)
    else {
        return false;
    };
    reset(config, defaults);
    true
}

/// `nodePackageMap` and the deprecated spellings that land in the same fields.
fn reset_node_package_map(config: &mut Config, defaults: &Config, key: &str) -> bool {
    let (mode, map_type) = match key {
        "nodePackageMap" => (true, true),
        "nodeExperimentalPackageMap" => (true, false),
        "nodePackageMapType" => (false, true),
        _ => return false,
    };
    if mode {
        config.node_package_map_mode = defaults.node_package_map_mode;
    }
    if map_type {
        config.node_package_map_type = defaults.node_package_map_type;
    }
    true
}

/// The flat settings that a field of the `workspace` section says more than.
fn reset_workspace_setting(config: &mut Config, defaults: &Config, key: &str) -> bool {
    match key {
        "injectWorkspacePackages" => {
            config.inject_workspace_packages = defaults.inject_workspace_packages;
            config.ignore_injected_markers = defaults.ignore_injected_markers;
        }
        "ignoreWorkspaceRootCheck" => {
            config.ignore_workspace_root_check = defaults.ignore_workspace_root_check;
            config.warn_on_add_to_workspace_root = defaults.warn_on_add_to_workspace_root;
        }
        _ => return false,
    }
    true
}

fn reset_init(config: &mut Config, defaults: &Config) {
    config.init_package_manager = defaults.init_package_manager;
    config.init_type = defaults.init_type;
    config.init_author_name.clone_from(&defaults.init_author_name);
    config.init_author_email.clone_from(&defaults.init_author_email);
    config.init_author_url.clone_from(&defaults.init_author_url);
    config.init_license.clone_from(&defaults.init_license);
    config.init_version.clone_from(&defaults.init_version);
}

fn reset_fetch(config: &mut Config, defaults: &Config) {
    config.fetch_retries = defaults.fetch_retries;
    config.fetch_retry_factor = defaults.fetch_retry_factor;
    config.fetch_retry_mintimeout = defaults.fetch_retry_mintimeout;
    config.fetch_retry_maxtimeout = defaults.fetch_retry_maxtimeout;
    config.fetch_timeout = defaults.fetch_timeout;
    config.fetch_warn_timeout_ms = defaults.fetch_warn_timeout_ms;
    config.fetch_min_speed_ki_bps = defaults.fetch_min_speed_ki_bps;
}

fn reset_age_policy(config: &mut Config, defaults: &Config) {
    config.minimum_release_age = defaults.minimum_release_age;
    config.minimum_release_age_strict = defaults.minimum_release_age_strict;
    config.minimum_release_age_ignore_missing_time =
        defaults.minimum_release_age_ignore_missing_time;
    config.minimum_release_age_exclude.clone_from(&defaults.minimum_release_age_exclude);
    config.minimum_release_age_exclude_prune = defaults.minimum_release_age_exclude_prune;
}

fn reset_node_linker(config: &mut Config, defaults: &Config, key: &str) -> bool {
    if key != "nodeLinker" {
        return false;
    }
    config.node_linker = defaults.node_linker;
    config.node_linker_excluded.clone_from(&defaults.node_linker_excluded);
    config.hoisting_limits = config.explicit_settings
        .get("hoistingLimits")
        .cloned()
        .map(serde_json::from_value)
        .and_then(Result::ok)
        .unwrap_or(defaults.hoisting_limits);
    config.hoist = config.explicit_settings
        .get("hoist")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(defaults.hoist);
    // The `virtualStoreOnly` snapshot may hold the linker's patterns.
    config.hoist_patterns_before_virtual_store_only = None;
    config.hoist_pattern = config.hoist
        .then(|| explicit_or_default(config, "hoistPattern", defaults.hoist_pattern.as_deref()))
        .flatten();
    reset_public_hoist_pattern(config, defaults);
    config.apply_prefer_symlinked_executables_derivation();
    true
}

/// The paths anchored on the lockfile directory, re-anchored the way
/// pinning it does, so a `modulesDir` still set keeps its shape and a
/// pinned lockfile directory keeps its paths.
fn reanchor_lockfile_paths(config: &mut Config, base_dir: &Path) {
    let dir = config.lockfile_dir.clone().unwrap_or_else(|| base_dir.to_path_buf());
    config.anchor_lockfile_paths(&dir);
}

fn reset_lockfile_dir(config: &mut Config, base_dir: &Path) {
    config.configured_lockfile_dir = None;
    config.lockfile_dir = None;
    reanchor_lockfile_paths(config, base_dir);
}

/// `lockfile` follows `packageLock` while nothing sets it, as it does when
/// the config is built.
fn derive_lockfile(config: &mut Config) {
    if !config.explicit_settings.contains_key("lockfile") {
        config.lockfile = config.package_lock;
    }
}

fn reset_lockfile(config: &mut Config, defaults: &Config) {
    config.lockfile_include_resolution_settings = defaults.lockfile_include_resolution_settings;
    config.lockfile_integrity_target = defaults.lockfile_integrity_target;
    config.lockfile_format = defaults.lockfile_format;
    derive_lockfile(config);
}

/// The hoist pattern `hoist` allows: the one still set, or the default,
/// and none at all while hoisting is off. A `virtualStoreOnly` install
/// still in force keeps both patterns empty.
fn reset_hoist_pattern(config: &mut Config, defaults: &Config) {
    config.hoist_pattern = config.hoist
        .then(|| explicit_or_default(config, "hoistPattern", defaults.hoist_pattern.as_deref()))
        .flatten();
    config.apply_virtual_store_only_derivation();
}

/// The public hoist pattern still set, or the default, with an explicit
/// `shamefullyHoist` overriding it as it does when the config is built,
/// and a `virtualStoreOnly` install still in force keeping it empty.
fn reset_public_hoist_pattern(config: &mut Config, defaults: &Config) {
    config.public_hoist_pattern =
        explicit_or_default(config, "publicHoistPattern", defaults.public_hoist_pattern.as_deref());
    config.apply_shamefully_hoist_derivation();
    config.apply_virtual_store_only_derivation();
}

/// Restore one proxy key and re-resolve the cascade the keys feed.
fn reset_proxy_setting(config: &mut Config, defaults: &Config, key: &str) {
    let (keys, default_keys) = (&mut config.proxy_keys, &defaults.proxy_keys);
    match key {
        "httpsProxy" => keys.https_proxy = default_keys.https_proxy.clone(),
        "httpProxy" => keys.http_proxy = default_keys.http_proxy.clone(),
        "proxy" => keys.legacy_proxy = default_keys.legacy_proxy.clone(),
        "noProxy" => keys.no_proxy = default_keys.no_proxy.clone(),
        _ => keys.noproxy = default_keys.noproxy.clone(),
    }
    config.proxy = config.proxy_keys.resolve();
}

fn reset_audit_settings(config: &mut Config, defaults: &Config) {
    config.audit_level = defaults.audit_level;
    config.audit_config.clone_from(&defaults.audit_config);
    config.audit_cleanup = defaults.audit_cleanup;
}

fn reset_tls_setting(config: &mut Config, defaults: &Config, key: &str) {
    match key {
        "strictSsl" => config.tls.strict_ssl = defaults.tls.strict_ssl,
        _ => config.tls.local_address = defaults.tls.local_address,
    }
}

/// Leave `virtualStoreOnly` mode with the hoist patterns the mode
/// snapshotted, a pattern a source explicitly disabled included, unless a
/// source still sets a pattern, and with the derivations that read the
/// patterns re-run.
fn leave_virtual_store_only(config: &mut Config) {
    config.restore_hoist_patterns_after_virtual_store_only();
    if let Some(pattern) = explicit_pattern(config, "hoistPattern") {
        config.hoist_pattern = Some(pattern);
    }
    if !config.hoist {
        config.hoist_pattern = None;
    }
    if let Some(pattern) = explicit_pattern(config, "publicHoistPattern") {
        config.public_hoist_pattern = Some(pattern);
    }
    config.apply_shamefully_hoist_derivation();
}

impl WorkspaceSettings {
    /// Restore the setting `key` names to the value `defaults` holds for
    /// it, for a source that unset the setting. [`Self::apply_to`] has no
    /// value to apply for an unset setting, so this is its counterpart for
    /// deletion. The path settings `apply_to` anchors return to their
    /// default under `base_dir`, and a setting another is derived from
    /// carries the derivation with it. Reports whether `key` named a
    /// setting.
    pub fn reset_setting_to_default<Sys>(
        config: &mut Config,
        defaults: &Config,
        key: &str,
        base_dir: &Path,
    ) -> bool
    where
        Sys: EnvVar + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        macro_rules! same_named {
            ($($field:ident),* $(,)?) => {
                vec![$((
                    to_camel_case(stringify!($field)),
                    (|config: &mut Config, defaults: &Config| {
                        config.$field = defaults.$field.clone();
                    }) as Reset,
                ),)*]
            };
        }
        let mut resets: Vec<(String, Reset)> = identically_named_settings!(same_named);
        // The settings both structs name identically but hold at different
        // types, plus the ones `from_resolved` reports only when set.
        resets.extend(same_named! {
            ci, hoist_pattern, public_hoist_pattern, state_dir, lockfile_dir, npmrc_auth_file,
            global_pnpmfile, pnpmfile, global_dir, global_bin_dir, cache_dir, symlinked_lockfile_target_dirs,
            prefer_frozen_lockfile, lockfile, merge_git_branch_lockfiles,
            optimistic_repeat_install, minimum_release_age, global_shims, frozen_lockfile,
            provenance, access,
            registry, scope, pnpr_server, cargo, python, tools, remote_side_effects_cache, remote_cache,
            reporter_hide_prefix, loglevel, reporter, max_sockets, patched_dependencies, patches_dir,
            config_dependencies, dangerously_allow_all_builds, strict_dep_builds,
            ignore_scripts, ignore_pnpmfile, git_checks, git_tag_version, publish_branch, engine_strict, force_ignores_platform,
            node_version,
            runtime_on_fail, node_download_mirrors, script_shell, editor,
            node_options, unsafe_perm, supported_architectures, ignored_optional_dependencies,
            overrides, package_extensions, gh_release_tools, package_configs, minimum_release_age_exclude,
            minimum_release_age_ignore_missing_time, minimum_release_age_strict,
            reference_time,
            trust_lockfile, trust_policy, trust_policy_exclude,
            trust_policy_ignore_after, init_author_name, init_author_email, init_author_url,
            init_license, init_version, pm_on_fail, versioning, save_catalog_name, tag,
            save_prefix, tag_version_prefix, pipeline_base, child_concurrency, workspace_concurrency, catalogs,
            allow_builds, concurrency_groups, boot_config, global_packages_config,
        });
        if reset_node_package_map(config, defaults, key)
            || reset_node_linker(config, defaults, key)
            || Self::reset_derived_setting_to_default::<Sys>(config, defaults, key, base_dir)
        {
            return true;
        }
        apply_named_reset(config, defaults, (&resets, key))
    }

    /// Resets every flat setting that the section `key` groups. Any other key
    /// goes on to [`Self::reset_aliased_setting_to_default`].
    fn reset_section<Sys>(
        config: &mut Config,
        defaults: &Config,
        key: &str,
        base_dir: &Path,
    ) -> bool
    where
        Sys: EnvVar + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        let aliases = match key {
            "virtualStore" => VIRTUAL_STORE_FIELD_ALIASES.as_slice(),
            "workspace" => WORKSPACE_FIELD_ALIASES.as_slice(),
            _ => {
                return reset_workspace_setting(config, defaults, key)
                    || Self::reset_aliased_setting_to_default(config, defaults, key);
            }
        };
        for (_, flat_setting) in aliases {
            Self::reset_setting_to_default::<Sys>(config, defaults, flat_setting, base_dir);
        }
        true
    }

    /// [`Self::reset_setting_to_default`] for the settings another setting
    /// is derived from, the ones [`Config`] holds under another name or
    /// shape, and the deprecated spellings. A derivation reads the settings
    /// still set, so an explicit `hoistPattern` survives `hoist` being
    /// unset, and `lockfile` follows `packageLock` as it does when nothing
    /// set it.
    pub(super) fn reset_derived_setting_to_default<Sys>(
        config: &mut Config,
        defaults: &Config,
        key: &str,
        base_dir: &Path,
    ) -> bool
    where
        Sys: EnvVar + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        match key {
            "agePolicy" => reset_age_policy(config, defaults),
            "init" => reset_init(config, defaults),
            "trustPolicyExcludePrune" => {
                config.unused_trust_policy_exclusions = defaults.unused_trust_policy_exclusions;
            }
            "macosBackup" => config.macos_backup.clone_from(&defaults.macos_backup),
            "storeDir" => config.reset_store_dir_to_default::<Sys>(base_dir),
            "lockfileDir" => reset_lockfile_dir(config, base_dir),
            "modulesDir" | "virtualStoreDir" => reanchor_lockfile_paths(config, base_dir),
            "fetch" => reset_fetch(config, defaults),
            // Derived from the virtual store directory once that is settled.
            "globalVirtualStoreDir" => {}
            "packageLock" => {
                config.package_lock = defaults.package_lock;
                derive_lockfile(config);
            }
            "lockfile" => reset_lockfile(config, defaults),
            "hoist" => {
                config.hoist = defaults.hoist;
                reset_hoist_pattern(config, defaults);
            }
            "hoistPattern" => reset_hoist_pattern(config, defaults),
            "shamefullyHoist" => {
                config.shamefully_hoist = defaults.shamefully_hoist;
                reset_public_hoist_pattern(config, defaults);
            }
            "publicHoistPattern" => reset_public_hoist_pattern(config, defaults),
            "preferSymlinkedExecutables" => {
                config.prefer_symlinked_executables = None;
                config.apply_prefer_symlinked_executables_derivation();
            }
            "virtualStoreOnly" => {
                config.virtual_store_only = defaults.virtual_store_only;
                leave_virtual_store_only(config);
            }
            _ => return Self::reset_section::<Sys>(config, defaults, key, base_dir),
        }
        true
    }

    /// `permissions` decides builds too, so resetting it also resets
    /// `allowBuilds`.
    fn reset_permission_setting_to_default(
        config: &mut Config,
        defaults: &Config,
        key: &str,
    ) -> bool {
        match key {
            "permissions" => {
                config.unused_permissions_policy = defaults.unused_permissions_policy;
                config.allow_builds.clone_from(&defaults.allow_builds);
                config.allow_skills.clone_from(&defaults.allow_skills);
            }
            "skills" => {
                config.skills_dirs.clone_from(&defaults.skills_dirs);
                config.skills_gitignore = defaults.skills_gitignore;
            }
            _ => return false,
        }
        true
    }

    pub(super) fn reset_aliased_setting_to_default(
        config: &mut Config,
        defaults: &Config,
        key: &str,
    ) -> bool {
        match key {
            "packages" => {
                config.workspace_package_patterns.clone_from(&defaults.workspace_package_patterns);
            }
            "gitBranchLockfile" => {
                config.use_git_branch_lockfile = defaults.use_git_branch_lockfile;
                config.git_branch_lockfile_name = None;
                config.git_branch_lockfile_candidates.clear();
            }
            "sideEffectsCache" => {
                config.side_effects_cache_read_setting = defaults.side_effects_cache_read_setting;
                config.side_effects_cache_write_setting = defaults.side_effects_cache_write_setting;
                config.remote_side_effects_cache.clone_from(&defaults.remote_side_effects_cache);
                config.side_effects_cache_exclude.clone_from(&defaults.side_effects_cache_exclude);
                config.side_effects_cache_key.clone_from(&defaults.side_effects_cache_key);
            }
            "httpsProxy" | "httpProxy" | "proxy" | "noProxy" | "noproxy" => {
                reset_proxy_setting(config, defaults, key);
            }
            "strictSsl" | "localAddress" => reset_tls_setting(config, defaults, key),
            "audit" | "auditLevel" | "auditConfig" => reset_audit_settings(config, defaults),
            "update" | "updateConfig" => config.update_config.clone_from(&defaults.update_config),
            "cleanupUnusedCatalogs" => config.catalog_prune = defaults.catalog_prune,
            "virtualStoreType" => {
                config.enable_global_virtual_store = defaults.enable_global_virtual_store;
            }
            "maxsockets" => config.max_sockets = defaults.max_sockets,
            "runtime" => config.skip_runtimes = defaults.skip_runtimes,
            // Shapes only a file has, whose resolved form lives under the
            // keys above, or one nothing resolves from: nothing to restore.
            "registries"
            | "namedRegistries"
            | "catalog"
            | "onlyBuiltDependencies"
            | "neverBuiltDependencies"
            | "ignoredBuiltDependencies"
            | "_auth" => {}
            _ => return Self::reset_permission_setting_to_default(config, defaults, key),
        }
        true
    }
}
