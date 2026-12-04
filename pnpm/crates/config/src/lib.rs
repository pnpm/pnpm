#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

pub mod config_types;
pub mod esm_node_path_loader;
pub mod known_settings;
pub mod naming_cases;
pub mod property_path;
pub mod protected_settings;
pub mod proxy_keys;
pub mod refused_keys;
pub use crate::{
    api::{
        EnvVar,
        EnvVarOs,
        GetCurrentDir,
        GetHomeDir,
        Host,
        LinkProbe,
    },
    ci_detection::{
        CI_ENV_VARS,
        is_ci,
    },
    defaults::{
        GLOBAL_LAYOUT_VERSION,
        PNPM_VERSION,
        available_parallelism,
        default_cache_dir,
        default_config_dir,
        default_git_shallow_hosts,
        default_peers_suffix_max_length,
        default_pnpm_home_dir,
        default_registry,
        default_state_dir,
        default_unsafe_perm,
        default_virtual_store_dir_max_length,
        default_workspace_concurrency,
        install_command_for,
        is_unsafe_perm_posix,
        resolve_child_concurrency,
        resolve_configured_state_dir,
        standalone_install_command,
    },
    global_bin_check::{
        CheckGlobalBinDirError,
        check_global_bin_dir,
    },
    npmrc_auth::{
        BasicAuth,
        RegistryCreds,
        is_json_auth_scope,
        json_auth_credential_key,
        validate_json_auth_registry,
    },
    source_date_epoch::source_date_epoch,
    store_path::StoreRelocation,
    windows_path_env::{
        UnexpandedWindowsEnvVar,
        ensure_windows_dir_envs,
        ensure_windows_home_dir_env,
    },
};
pub use boot_config::BootConfig;
pub use cas::{
    CAS_LOADER_FILENAME,
    CAS_MANIFEST_FILENAME,
};
pub use cli_layer::{
    CliLayer,
    CommandTarget,
};
pub use deployed_manifests::{
    DeployedManifest,
    DeployedManifests,
};
pub use global_packages::GLOBAL_PACKAGES_UNSUPPORTED_KEYS;
pub use loading::ConfigLoadFailure;
pub use macos_backup::MacosBackupConfig;
pub use node_linker::{
    HoistSetting,
    NodeLinkerHoistPatterns,
    NodeLinkerOptions,
    NodeLinkerSetting,
};
pub use override_version_references::resolve_version_references as resolve_override_version_references;
pub use pnpm_matcher as matcher;
pub use pnpm_resolving_resolver_base::{
    BUILTIN_REGISTRIES_BY_PREFIX,
    DEFAULT_JSR_REGISTRY,
    NeedsFullMetadataFn,
    NeedsFullMetadataFor,
    NetworkPolicy,
};
pub use pnpm_version_policy as version_policy;
pub use setting_types::{
    AuditConfig,
    AuditLevel,
    CatalogMode,
    ColorMode,
    FilterSource,
    HoistingLimits,
    InitType,
    LinkWorkspacePackages,
    LogLevel,
    NodeLinker,
    NodePackageMapMode,
    NodePackageMapType,
    PackageImportMethod,
    PmOnFail,
    ReporterType,
    ResolutionMode,
    RuntimeOnFail,
    SaveWorkspaceProtocol,
    TrustPolicy,
    VerifyDepsBeforeRun,
    VirtualStoreType,
};
pub use settings::{
    Config,
    HoistPatterns,
    ordered_filter_entries,
};
pub use settings_read::{
    PIN_DECISION_SETTINGS,
    SettingsRead,
};
pub use shim_policy::{
    GlobalShims,
    GlobalShimsSetting,
    NamedShimPolicy,
    ShimPolicy,
    ShimPolicyValue,
};
pub use workspace_yaml::{
    AllowBuild,
    AuditSettings,
    CargoSettings,
    DEFAULT_CARGO_INDEX_URL,
    DEFAULT_PYPI_INDEX_URL,
    DEFAULT_PYTHON_DOWNLOAD_URL,
    DEFAULT_RUST_DIST_SERVER,
    ForEveryPackage,
    GLOBAL_CONFIG_YAML_FILENAME,
    LoadWorkspaceYamlError,
    MachineSettings,
    MacosBackupSettings,
    NAMED_UNRECOGNIZED_SETTINGS,
    NodePackageMapSettings,
    PackageExtension,
    PackagePermissions,
    PeerDependencyMeta,
    PeerDependencyRules,
    PermissionCapability,
    PnpmfileSetting,
    PythonSettings,
    ReleaseToolEntry,
    RemoteCacheSettings,
    RemoteSideEffectsCacheSettings,
    SideEffectsCacheKeySettings,
    SkillsPermission,
    SkillsSettings,
    TaskSettings,
    Tool,
    ToolSettings,
    TrustedSettings,
    UnrecognizedSettings,
    UpdateConfig,
    UpdateSettings,
    WORKSPACE_MANIFEST_FILENAME,
    WorkspaceKeyIssues,
    WorkspaceSettings,
    YamlConfigTarget,
    decided_allow_builds,
    decided_permissions,
    deserialize_permissions,
    is_writable_global_store_dir,
    package_configs::{
        self,
        PackageConfigsSetting,
        ProjectConfig,
        ProjectConfigMultiMatch,
    },
    registries::{
        self,
        Ecosystem,
        EcosystemIndex,
        PythonRegistryRoute,
        RegistryDeclaration,
        RegistryEntry,
        RegistryLookups,
        RegistryPrefixes,
    },
    render_yaml_top_level_field,
    validate_nested_setting,
    validate_structured_setting,
    workspace_root_or,
};

mod api;
mod boot_config;
mod cas;
mod ci_detection;
mod cli_layer;
mod defaults;
mod env_overlay;
mod global_bin_check;
mod global_packages;
mod node_linker;
mod npmrc_auth;
mod override_version_references;
mod source_date_epoch;
mod store_path;
mod windows_path_env;
mod workspace_yaml;

use crate::{
    defaults::{
        default_child_concurrency,
        default_enable_global_virtual_store,
        default_fetch_min_speed_ki_bps,
        default_fetch_retries,
        default_fetch_retry_factor,
        default_fetch_retry_maxtimeout,
        default_fetch_retry_mintimeout,
        default_fetch_timeout,
        default_fetch_warn_timeout_ms,
        default_hoist_pattern,
        default_install_state_dir,
        default_max_tarball_unpacked_size,
        default_modules_cache_max_age,
        default_modules_dir,
        default_public_hoist_pattern,
        default_store_dir,
        default_tag_version_prefix,
        default_user_agent,
    },
    npmrc_auth::NpmrcAuth,
};
use indexmap::IndexMap;
use pipe_trait::Pipe;
use pnpm_git_utils::{
    Host as GitHost,
    get_branches_containing_head,
    get_current_branch,
};
use pnpm_lockfile::{
    Lockfile,
    RegistryOptions,
    SymlinkedLockfile,
    WantedLockfileSelection,
};
use pnpm_matcher::create_matcher;
use pnpm_patching_config::{
    CalcPatchHashError,
    PatchGroupRecord,
    PatchInput,
    ResolvePatchedDependenciesError,
    create_hex_hash_from_file,
    group_patched_dependencies,
    resolve_and_group,
};
use pnpm_store_dir::{
    StoreDir,
    StoreIndexFormat,
};
use pnpm_workspace_state::ConfigDependency;
use serde::{
    Deserialize,
    Serialize,
};
use smart_default::SmartDefault;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
    time::SystemTime,
};

/// Which path-valued settings the user pinned somewhere in the cascade, as
/// opposed to letting a `SmartDefault` fill them in. The derivations that
/// re-point these paths must not clobber a value the user chose.
#[derive(Debug, Default, Clone, Copy)]
struct ExplicitPaths {
    virtual_store_dir: bool,
    global_virtual_store_dir: bool,
    store_dir: bool,
}

impl ExplicitPaths {
    /// Record what one settings layer pinned.
    fn note(&mut self, settings: &WorkspaceSettings) {
        self.virtual_store_dir |= settings.virtual_store_dir.is_some();
        self.global_virtual_store_dir |= settings.global_virtual_store_dir.is_some();
        self.store_dir |= settings.store_dir.is_some();
    }
}

/// Registry + network configuration for resolving the package manager pnpm
/// auto-switches to. Built only from sources outside the repository's
/// control (builtin default, user `.npmrc`, `auth.ini`, URL-scoped env), so
/// a malicious `pnpm-workspace.yaml` or project `.npmrc` cannot redirect the
/// package-manager bytes to an attacker registry or proxy. See
/// GHSA-j2hc-m6cf-6jm8.
#[derive(Debug, Clone, SmartDefault)]
pub struct PackageManagerBootstrap {
    /// Defaults to the public npm registry so a [`Config`] built without
    /// [`Config::current`] never resolves against an empty registry.
    #[default(_code = "default_registry()")]
    pub registry: String,
    /// Scoped registry routes (keyed by `@scope`), excluding `default`.
    pub registries: BTreeMap<String, String>,
    pub proxy: pnpm_network::ProxyConfig,
    /// The trusted layers' merged proxy keys, of which [`Self::proxy`]
    /// is the resolution; see [`crate::proxy_keys`].
    pub proxy_keys: crate::proxy_keys::ProxyKeys,
    pub tls: pnpm_network::TlsConfig,
    pub tls_by_uri: pnpm_network::PerRegistryTls,
    pub auth_headers: std::sync::Arc<pnpm_network::AuthHeaders>,
}

impl PackageManagerBootstrap {
    /// Registry map in pnpm's `Registries` shape: `default` plus the
    /// configured scoped routes.
    ///
    /// The built-in `@jsr` route [`Config::resolved_registries`] carries is
    /// left out: this map resolves the package manager alone, which is never
    /// a JSR package.
    #[must_use]
    pub fn resolved_registries(&self) -> BTreeMap<String, String> {
        let mut registries = self.registries.clone();
        registries.insert("default".to_string(), self.registry.clone());
        registries
    }
}

/// Fold a source's explicitly-set settings into the running record, later
/// sources overriding earlier ones. The `_auth` key is dropped: it carries
/// credentials and never belongs in `pnpm config list` output.
///
/// `virtualStoreType` and `enableGlobalVirtualStore` are two spellings of one
/// setting, so a source that sets either one decides both, or `pnpm config
/// get` would answer one of the two with the value the install did not use.
/// `nodePackageMap` supersedes the deprecated spellings; mirror it there so
/// `config get` answers for them as well.
fn mirror_node_package_map(
    target: &mut serde_json::Map<String, serde_json::Value>,
    section: NodePackageMapSettings,
) {
    if let Some(mode) = section.mode {
        target.insert("nodeExperimentalPackageMap".to_string(), mode.loads().into());
    }
    if let Some(map_type) = section.map_type
        && let Ok(map_type) = serde_json::to_value(map_type)
    {
        target.insert("nodePackageMapType".to_string(), map_type);
    }
}

fn collect_explicit_trusted_settings(
    target: &mut serde_json::Map<String, serde_json::Value>,
    settings: &TrustedSettings,
) {
    collect_explicit_settings(target, &settings.settings);
    insert_set_fields(target, &settings.machine);
}

fn insert_set_fields(
    target: &mut serde_json::Map<String, serde_json::Value>,
    settings: &impl serde::Serialize,
) {
    let Ok(serde_json::Value::Object(map)) = serde_json::to_value(settings) else {
        return;
    };
    for (key, value) in map {
        if key == "_auth" || value.is_null() {
            continue;
        }
        target.insert(key, value);
    }
}

fn collect_explicit_settings(
    target: &mut serde_json::Map<String, serde_json::Value>,
    settings: &WorkspaceSettings,
) {
    insert_set_fields(target, settings);
    settings.mirror_map_policies(target);
    let virtual_store_type = settings.virtual_store_type.or_else(|| {
        settings.enable_global_virtual_store.map(VirtualStoreType::from_enable_global)
    });
    if let Some(virtual_store_type) = virtual_store_type {
        let Ok(named) = serde_json::to_value(virtual_store_type) else { return };
        target.insert("virtualStoreType".to_string(), named);
        target.insert(
            "enableGlobalVirtualStore".to_string(),
            serde_json::Value::Bool(virtual_store_type.is_global()),
        );
    }
    if let Some(section) = settings.node_package_map {
        mirror_node_package_map(target, section);
    }
    if let Some(node_linker) = &settings.node_linker {
        node_linker.mirror_flat_aliases(target);
    }
    // `audit.level` supersedes the deprecated `auditLevel` spelling; mirror it
    // there so `config get audit-level` answers the way pnpm does.
    if let Some(level) = settings.audit.as_ref().and_then(|audit| audit.level) {
        let Ok(level) = serde_json::to_value(level) else { return };
        target.insert("auditLevel".to_string(), level);
    }
    if let Some(max_sockets) = settings.max_sockets.or(settings.maxsockets) {
        target.insert("maxSockets".to_string(), max_sockets.into());
        target.insert("maxsockets".to_string(), max_sockets.into());
    }
}

/// Build the [`PackageManagerBootstrap`] from the already-folded trusted
/// sources, running them through the same registry/proxy/TLS/auth steps the
/// full config uses so the bootstrap cascade matches the project cascade
/// minus the repository-controlled sources.
fn build_package_manager_bootstrap<Sys: EnvVar>(
    mut trusted_auth: NpmrcAuth,
    global_settings: Option<&TrustedSettings>,
) -> Result<PackageManagerBootstrap, LoadWorkspaceYamlError> {
    // The full-config fold already surfaced these sources' `${VAR}` warnings;
    // drop the duplicates this second pass would log.
    trusted_auth.warnings.clear();
    let mut config = Config::default();
    // The trusted `.npmrc` files and the global `config.yaml` are the config
    // files that reach the bootstrap cascade, so only what they declare picks
    // among the `_auth` env var's default registry candidates here.
    let mut declared_registries = crate::npmrc_auth::DeclaredRegistries::default();
    trusted_auth.apply_registry_and_warn(&mut config, &mut declared_registries);
    if let Some(global) = global_settings {
        note_declared_registries(&mut declared_registries, &global.settings);
        global.apply_registry_routes_to(&mut config);
    }
    trusted_auth.apply_json_env_registries(&mut config, &declared_registries);
    trusted_auth.proxy.apply_proxy_cascade::<Sys>(&mut config);
    trusted_auth.tls.apply_tls_and_local_address(&mut config);
    trusted_auth.build_auth_headers(&mut config)?;
    Ok(PackageManagerBootstrap {
        registry: config.registry,
        registries: config.registries_by_scope,
        proxy: config.proxy,
        proxy_keys: config.proxy_keys,
        tls: config.tls,
        tls_by_uri: config.tls_by_uri,
        auth_headers: config.auth_headers,
    })
}

/// Read a `.npmrc` the way pnpm does: a missing file, or a directory in its
/// place, reads as `Ok(None)`, and invalid UTF-8 is decoded lossily. Any
/// other failure comes back as the warning to print, so the caller surfaces
/// it rather than silently dropping every setting the file holds.
fn read_npmrc_file<Sys: api::FsReadFile>(path: &Path) -> Result<Option<String>, String> {
    match Sys::read_file(path) {
        Ok(mut bytes) => {
            if bytes.starts_with(b"\xEF\xBB\xBF") {
                bytes.drain(..3);
            }
            match String::from_utf8(bytes) {
                Ok(text) => Ok(Some(text)),
                Err(error) => Ok(Some(String::from_utf8_lossy(error.as_bytes()).into_owned())),
            }
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::IsADirectory,
            ) =>
        {
            Ok(None)
        }
        // Windows reports reading a directory as `PermissionDenied`.
        Err(_) if path.is_dir() => Ok(None),
        Err(error) => Err(format!(r#"Issue while reading "{}". {error}"#, path.display())),
    }
}

/// Read `pnpm_config_<lower>`, falling back to `PNPM_CONFIG_<UPPER>`,
/// treating an empty value as unset. Used for the env vars that have to
/// be resolved before `.npmrc` is loaded (they decide *which*
/// user-level `.npmrc` gets read).
fn read_pnpm_env<Sys: EnvVar>(lower: &str, upper: &str) -> Option<String> {
    Sys::var(&format!("pnpm_config_{lower}"))
        .or_else(|| Sys::var(&format!("PNPM_CONFIG_{upper}")))
        .filter(|value| !value.is_empty())
}

/// The `npm_config_<key>` / `NPM_CONFIG_<KEY>` compatibility shim, so an
/// `npm_config_userconfig` / `NPM_CONFIG_USERCONFIG` pointing at a custom
/// `.npmrc` (e.g. `actions/setup-node`) keeps working.
fn read_npm_env<Sys: EnvVar>(lower: &str, upper: &str) -> Option<String> {
    Sys::var(&format!("npm_config_{lower}"))
        .or_else(|| Sys::var(&format!("NPM_CONFIG_{upper}")))
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod pnpm_default_parity;
#[cfg(test)]
mod tests;

/// Whether a resolution has to read full packument metadata: optional
/// dependencies (`libc`) and trust evidence (`_npmUser`, `dist.attestations`)
/// are omitted from standard npm abbreviated metadata (though included by
/// `pnpr`), and a time-based resolution needs `time`, which a registry may or
/// may not carry there.
fn full_metadata_policy(
    trust_policy: TrustPolicy,
    time_based: bool,
    supports_time_field: bool,
    optional: bool,
    server_type: Option<pnpm_lockfile::RegistryServerType>,
) -> bool {
    let is_pnpr = server_type == Some(pnpm_lockfile::RegistryServerType::Pnpr);
    (!is_pnpr && (optional || trust_policy == TrustPolicy::NoDowngrade))
        || (time_based && !supports_time_field)
}

/// Reads one field of the remote tier from the environment, under the name
/// that matches the setting and under the one that matched its older spelling.
///
/// A machine configured for `remoteSideEffectsCache` keeps working; a machine
/// setting both gets the name that matches the setting it is configuring.
/// The name comes back with the value because a malformed one is reported by
/// name, and naming a variable the user did not set sends them looking for it.
fn side_effects_cache_remote_env<Sys: EnvVar>(suffix: &str) -> Option<(String, String)> {
    for variable in [
        format!("PNPM_SIDE_EFFECTS_CACHE_REMOTE_{suffix}"),
        format!("PNPM_REMOTE_SIDE_EFFECTS_CACHE_{suffix}"),
    ] {
        if let Some(value) = Sys::var(&variable) {
            return Some((value, variable));
        }
    }
    None
}

mod shim_policy;

mod setting_types;

mod registry_options;

mod layout;

mod loading;

mod network_policy;
mod settings_read;

mod derive_layout;

mod workspace_settings;

mod auth_sources;

mod deployed_manifests;
mod macos_backup;
mod settings;

use auth_sources::{
    AuthSources,
    note_declared_registries,
};

#[cfg(not(target_family = "wasm"))]
pub use home::home_dir;

#[cfg(target_family = "wasm")]
pub use pnpm_fs::home_dir;

mod architecture_policy;
