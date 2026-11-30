//! Isolated [`Config`] builders for installing and locating package-manager
//! engines.
//!
//! Both self-update installs and pinned-engine installs build their config from
//! [`Config::default`] using only the store, bootstrap registry/auth/network,
//! supply-chain policy, and reporting fields the engine install needs, so
//! project-scoped settings cannot alter the install result or its slot path.

use pnpm_config::{
    Config,
    NodeLinker,
};
use pnpm_package_is_installable::SupportedArchitectures;
use pnpm_store_dir::StoreDir;
use std::{
    path::Path,
    sync::Arc,
};

/// Build the baseline engine [`Config`] from scratch, carrying only the store,
/// trusted bootstrap registry/auth/network, supply-chain policy, and reporting
/// settings from `source`.
pub(crate) fn build_engine_base_config(source: &Config, store_dir: StoreDir) -> Config {
    let mut cfg = Config { ignore_pnpmfile: true, ..Config::default() };
    apply_store_settings(&mut cfg, source, store_dir);
    apply_bootstrap_network_settings(&mut cfg, source);
    apply_supply_chain_settings(&mut cfg, source);
    apply_output_settings(&mut cfg, source);
    cfg
}

/// Build the [`Config`] that installs a package-manager engine into
/// `install_dir`.
///
/// When `shared_engine_packages` is `Some`, configures the shared
/// global-virtual-store layout through [`configure_shared_engine_store`] so
/// install and cache lookup compute identical slot paths.
pub(crate) fn build_engine_install_config(
    base_config: &Config,
    install_dir: &Path,
    supported_architectures: Option<SupportedArchitectures>,
    shared_engine_packages: Option<&[&str]>,
) -> Config {
    let mut cfg = build_engine_base_config(base_config, base_config.store_dir.clone());
    cfg.modules_dir = install_dir.join("node_modules");
    cfg.install_state_dir = install_dir.join("node_modules").join(".pnpm");
    cfg.enable_global_virtual_store = false;
    cfg.lockfile = true;
    cfg.workspace_dir = Some(install_dir.to_path_buf());
    cfg.supported_architectures = supported_architectures;
    cfg.ignore_scripts = true;
    cfg.dangerously_allow_all_builds = false;
    cfg.strict_dep_builds = false;
    cfg.allow_builds.clear();
    cfg.disable_agent_skills();
    cfg.node_linker = NodeLinker::Isolated;
    if let Some(packages) = shared_engine_packages {
        configure_shared_engine_store(&mut cfg, packages);
    }
    cfg
}

/// Build the [`Config`] used to compute an engine's global-virtual-store slot
/// path, sharing [`build_engine_base_config`] and
/// [`configure_shared_engine_store`] with [`build_engine_install_config`].
pub(crate) fn shared_engine_slot_config(base_config: &Config, packages: &[&str]) -> Config {
    let mut cfg = build_engine_base_config(base_config, base_config.store_dir.clone());
    configure_shared_engine_store(&mut cfg, packages);
    cfg
}

fn configure_shared_engine_store(cfg: &mut Config, packages: &[&str]) {
    cfg.enable_global_virtual_store = true;
    cfg.global_virtual_store_dir = cfg.store_dir.links();
    cfg.ignore_scripts = true;
    cfg.dangerously_allow_all_builds = false;
    cfg.strict_dep_builds = false;
    cfg.allow_builds.clear();
    cfg.disable_agent_skills();
    for name in packages {
        cfg.allow_builds.insert((*name).to_string(), true);
    }
}

fn apply_store_settings(cfg: &mut Config, source: &Config, store_dir: StoreDir) {
    cfg.store_dir = store_dir;
    cfg.global_virtual_store_dir = cfg.store_dir.links();
    cfg.cache_dir.clone_from(&source.cache_dir);
    cfg.state_dir.clone_from(&source.state_dir);
    cfg.global_pkg_dir.clone_from(&source.global_pkg_dir);
    cfg.target_workspace_dir.clone_from(&source.target_workspace_dir);
    cfg.macos_backup.clone_from(&source.macos_backup);
    cfg.store_index_format = source.store_index_format;
    cfg.verify_store_integrity = source.verify_store_integrity;
    cfg.strict_store_pkg_content_check = source.strict_store_pkg_content_check;
    cfg.package_import_method = source.package_import_method;
    cfg.frozen_store = source.frozen_store;
}

fn apply_bootstrap_network_settings(cfg: &mut Config, source: &Config) {
    let bootstrap = &source.package_manager_bootstrap;
    cfg.package_manager_bootstrap = bootstrap.clone();
    cfg.registry.clone_from(&bootstrap.registry);
    cfg.registries_by_scope.clone_from(&bootstrap.registries);
    cfg.proxy.clone_from(&bootstrap.proxy);
    cfg.tls.clone_from(&bootstrap.tls);
    cfg.tls_by_uri.clone_from(&bootstrap.tls_by_uri);
    cfg.auth_headers = Arc::clone(&bootstrap.auth_headers);
    cfg.registry_options_by_url.clone_from(&source.registry_options_by_url);
    cfg.registry_supports_time_field = source.registry_supports_time_field;
    cfg.offline = source.offline;
    cfg.prefer_offline = source.prefer_offline;
    cfg.fetch_retries = source.fetch_retries;
    cfg.fetch_retry_factor = source.fetch_retry_factor;
    cfg.fetch_retry_mintimeout = source.fetch_retry_mintimeout;
    cfg.fetch_retry_maxtimeout = source.fetch_retry_maxtimeout;
    cfg.network_concurrency = source.network_concurrency;
    cfg.network_concurrency_by_registry.clone_from(&source.network_concurrency_by_registry);
    cfg.max_sockets = source.max_sockets;
    cfg.fetch_timeout = source.fetch_timeout;
    cfg.fetch_warn_timeout_ms = source.fetch_warn_timeout_ms;
    cfg.fetch_min_speed_ki_bps = source.fetch_min_speed_ki_bps;
    cfg.max_tarball_unpacked_size = source.max_tarball_unpacked_size;
    cfg.user_agent.clone_from(&source.user_agent);
}

fn apply_supply_chain_settings(cfg: &mut Config, source: &Config) {
    cfg.minimum_release_age = source.minimum_release_age;
    cfg.minimum_release_age_exclude.clone_from(&source.minimum_release_age_exclude);
    cfg.minimum_release_age_ignore_missing_time = source.minimum_release_age_ignore_missing_time;
    cfg.minimum_release_age_strict = source.minimum_release_age_strict;
    cfg.reference_time = source.reference_time;
    cfg.trust_policy = source.trust_policy;
    cfg.trust_policy_exclude.clone_from(&source.trust_policy_exclude);
    cfg.trust_policy_ignore_after = source.trust_policy_ignore_after;
    cfg.trust_lockfile = source.trust_lockfile;
}

fn apply_output_settings(cfg: &mut Config, source: &Config) {
    cfg.ci = source.ci;
    cfg.color = source.color;
    cfg.loglevel = source.loglevel;
    cfg.reporter = source.reporter;
    cfg.use_stderr = source.use_stderr;
    cfg.progress = source.progress;
    cfg.source_date_epoch = source.source_date_epoch;
}
