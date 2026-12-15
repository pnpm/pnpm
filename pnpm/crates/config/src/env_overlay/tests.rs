use super::{
    TrustedSettings,
    WorkspaceSettings,
    parse_json_or_string,
    parse_tri_array,
};
use crate::{
    ColorMode,
    Config,
    LinkWorkspacePackages,
    NodeLinker,
    NodePackageMapType,
    SaveWorkspaceProtocol,
    TrustPolicy,
    VirtualStoreType,
    api::EnvVar,
};
use pnpm_store_dir::StoreIndexFormat;
use pretty_assertions::assert_eq;
use std::path::Path;

#[test]
fn bool_env_var_only_accepts_lowercase_true_false() {
    struct EnvBadBool;
    impl EnvVar for EnvBadBool {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_ENABLE_GLOBAL_VIRTUAL_STORE").then(|| "yes".to_owned())
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvBadBool>().settings;
    assert_eq!(settings.enable_global_virtual_store, None);
}

#[test]
fn materialization_settings_read_from_the_environment() {
    struct EnvMaterialization;
    impl EnvVar for EnvMaterialization {
        fn var(name: &str) -> Option<String> {
            match name {
                "PNPM_CONFIG_VIRTUAL_STORE_ONLY" => Some("true".to_owned()),
                "PNPM_CONFIG_ENABLE_MODULES_DIR" => Some("false".to_owned()),
                _ => None,
            }
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvMaterialization>().settings;
    assert_eq!(settings.virtual_store_only, Some(true));
    assert_eq!(settings.enable_modules_dir, Some(false));
}

#[test]
fn allow_unused_patches_reads_from_the_environment() {
    struct EnvAllowUnusedPatches;
    impl EnvVar for EnvAllowUnusedPatches {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_ALLOW_UNUSED_PATCHES").then(|| "true".to_owned())
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvAllowUnusedPatches>().settings;
    assert_eq!(settings.allow_unused_patches, Some(true));
}

#[test]
fn parity_settings_read_from_the_environment() {
    struct EnvParity;
    impl EnvVar for EnvParity {
        fn var(name: &str) -> Option<String> {
            match name {
                "PNPM_CONFIG_BAIL"
                | "PNPM_CONFIG_OPTIONAL"
                | "PNPM_CONFIG_PACKAGE_LOCK"
                | "PNPM_CONFIG_RECURSIVE_INSTALL"
                | "PNPM_CONFIG_SORT" => Some("false".to_owned()),
                "PNPM_CONFIG_EMBED_README"
                | "PNPM_CONFIG_IGNORE_WORKSPACE_ROOT_CHECK"
                | "PNPM_CONFIG_PENDING"
                | "PNPM_CONFIG_REVERSE"
                | "PNPM_CONFIG_SHELL_EMULATOR"
                | "PNPM_CONFIG_SKIP_MANIFEST_OBFUSCATION"
                | "PNPM_CONFIG_USE_BETA_CLI" => Some("true".to_owned()),
                "PNPM_CONFIG_COLOR" => Some("always".to_owned()),
                _ => None,
            }
        }
    }

    let settings = TrustedSettings::from_pnpm_config_env::<EnvParity>().settings;
    assert_eq!(settings.bail, Some(false));
    assert_eq!(settings.color, Some(ColorMode::Always));
    assert_eq!(settings.embed_readme, Some(true));
    assert_eq!(settings.ignore_workspace_root_check, Some(true));
    assert_eq!(settings.optional, Some(false));
    assert_eq!(settings.package_lock, Some(false));
    assert_eq!(settings.pending, Some(true));
    assert_eq!(settings.recursive_install, Some(false));
    assert_eq!(settings.reverse, Some(true));
    assert_eq!(settings.shell_emulator, Some(true));
    assert_eq!(settings.skip_manifest_obfuscation, Some(true));
    assert_eq!(settings.sort, Some(false));
    assert_eq!(settings.use_beta_cli, Some(true));
}

#[test]
fn progress_reads_from_the_environment() {
    struct EnvProgress;
    impl EnvVar for EnvProgress {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_PROGRESS").then(|| "false".to_owned())
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvProgress>().settings;
    assert_eq!(settings.progress, Some(false));
}

/// An exported-but-empty `PNPM_CONFIG_STORE_DIR=` shouldn't clobber
/// the configured store path.
#[test]
fn empty_env_var_is_treated_as_unset() {
    struct EnvEmpty;
    impl EnvVar for EnvEmpty {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_STORE_DIR").then(String::new)
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvEmpty>().settings;
    assert_eq!(settings.store_dir, None);
}

#[test]
fn empty_node_options_env_vars_override_lower_layers() {
    struct UppercaseEmptyNodeOptions;
    impl EnvVar for UppercaseEmptyNodeOptions {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_NODE_OPTIONS").then(String::new)
        }
    }
    struct LowercaseEmptyNodeOptions;
    impl EnvVar for LowercaseEmptyNodeOptions {
        fn var(name: &str) -> Option<String> {
            (name == "pnpm_config_node_options").then(String::new)
        }
    }

    for settings in [
        TrustedSettings::from_pnpm_config_env::<UppercaseEmptyNodeOptions>().settings,
        TrustedSettings::from_pnpm_config_env::<LowercaseEmptyNodeOptions>().settings,
    ] {
        assert_eq!(settings.node_options.as_ref().map(Option::as_deref), Some(Some("")));
        let mut config =
            Config { node_options: Some("--trace-warnings".to_string()), ..Config::default() };

        settings.apply_to(&mut config, Path::new("/workspace"));

        assert_eq!(config.node_options.as_deref(), Some(""));
    }
}

/// `savePrefix` is the exception to [`empty_env_var_is_treated_as_unset`]:
/// `""` is the value that pins an exact version, so
/// `PNPM_CONFIG_SAVE_PREFIX=` must reach the config as `Some("")`, the
/// same state `savePrefix: ""` in `pnpm-workspace.yaml` produces.
#[test]
fn empty_save_prefix_env_var_survives() {
    struct EnvEmptySavePrefix;
    impl EnvVar for EnvEmptySavePrefix {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_SAVE_PREFIX").then(String::new)
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvEmptySavePrefix>().settings;
    assert_eq!(settings.save_prefix.as_deref(), Some(""));
}

/// `saveWorkspaceProtocol` is `boolean | "rolling"`, so its env var has
/// to accept both JSON booleans and the bare identifier.
#[test]
fn save_workspace_protocol_env_var_accepts_all_three_shapes() {
    for (value, expected) in [
        ("true", SaveWorkspaceProtocol::On),
        ("false", SaveWorkspaceProtocol::Off),
        ("rolling", SaveWorkspaceProtocol::Rolling),
    ] {
        assert_eq!(parse_json_or_string::<SaveWorkspaceProtocol>(value), Some(expected));
    }
    assert_eq!(parse_json_or_string::<SaveWorkspaceProtocol>("nonsense"), None);
}

/// The binding is wired to the `PNPM_CONFIG_*` name pnpm uses, not just
/// parseable in isolation.
#[test]
fn save_workspace_protocol_reads_from_the_environment() {
    struct EnvPinned;
    impl EnvVar for EnvPinned {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_SAVE_WORKSPACE_PROTOCOL").then(|| "true".to_owned())
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvPinned>().settings;
    assert_eq!(settings.save_workspace_protocol, Some(SaveWorkspaceProtocol::On));
}

#[test]
fn resolution_settings_read_from_the_environment() {
    struct EnvResolution;
    impl EnvVar for EnvResolution {
        fn var(name: &str) -> Option<String> {
            match name {
                "PNPM_CONFIG_LINK_WORKSPACE_PACKAGES"
                | "PNPM_CONFIG_INJECT_WORKSPACE_PACKAGES"
                | "PNPM_CONFIG_FROZEN_STORE" => Some("true".to_owned()),
                "PNPM_CONFIG_EXTEND_NODE_PATH" | "PNPM_CONFIG_OPTIMISTIC_REPEAT_INSTALL" => {
                    Some("false".to_owned())
                }
                _ => None,
            }
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvResolution>().settings;
    assert_eq!(settings.link_workspace_packages, Some(LinkWorkspacePackages::DirectOnly));
    assert_eq!(settings.inject_workspace_packages, Some(true));
    assert_eq!(settings.frozen_store, Some(true));
    assert_eq!(settings.extend_node_path, Some(false));
    assert_eq!(settings.optimistic_repeat_install, Some(false));
}

#[test]
fn enum_env_var_accepts_bare_identifier() {
    assert_eq!(parse_json_or_string::<NodeLinker>("hoisted"), Some(NodeLinker::Hoisted));
    assert_eq!(parse_json_or_string::<TrustPolicy>("no-downgrade"), Some(TrustPolicy::NoDowngrade));
    assert_eq!(
        parse_json_or_string::<NodePackageMapType>("loose"),
        Some(NodePackageMapType::Loose),
    );
}

#[test]
fn workspace_concurrency_env_var_parses_signed_number() {
    struct EnvPositive;
    impl EnvVar for EnvPositive {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_WORKSPACE_CONCURRENCY").then(|| "6".to_owned())
        }
    }
    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<EnvPositive>().settings.workspace_concurrency,
        Some(6),
    );

    struct EnvNegative;
    impl EnvVar for EnvNegative {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_WORKSPACE_CONCURRENCY").then(|| "-2".to_owned())
        }
    }
    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<EnvNegative>().settings.workspace_concurrency,
        Some(-2),
    );
}

#[test]
fn network_settings_parse_from_env() {
    struct EnvNetwork;
    impl EnvVar for EnvNetwork {
        fn var(name: &str) -> Option<String> {
            match name {
                "PNPM_CONFIG_NETWORK_CONCURRENCY" => Some("12".to_owned()),
                "PNPM_CONFIG_FETCH_TIMEOUT" => Some("90000".to_owned()),
                "PNPM_CONFIG_FETCH_WARN_TIMEOUT_MS" => Some("15000".to_owned()),
                "PNPM_CONFIG_FETCH_MIN_SPEED_KI_BPS" => Some("75".to_owned()),
                "PNPM_CONFIG_USER_AGENT" => Some("custom-ua/1.0".to_owned()),
                _ => None,
            }
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvNetwork>().settings;
    assert_eq!(settings.network_concurrency, Some(12));
    assert_eq!(settings.fetch_timeout, Some(90_000));
    assert_eq!(settings.fetch_warn_timeout_ms, Some(15_000));
    assert_eq!(settings.fetch_min_speed_ki_bps, Some(75));
    assert_eq!(settings.user_agent.as_deref(), Some("custom-ua/1.0"));
}

#[test]
fn scope_parses_from_env() {
    struct EnvScope;
    impl EnvVar for EnvScope {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_SCOPE").then(|| "@my-org".to_owned())
        }
    }
    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<EnvScope>().machine.scope.as_deref(),
        Some("@my-org"),
    );
}

/// `scope`, like `savePrefix`, is an exception to
/// [`empty_env_var_is_treated_as_unset`]: `PNPM_CONFIG_SCOPE=` must reach the
/// config as `Some("")`, not `None`, so it clobbers a scope set by a
/// lower-priority layer and yields an unscoped `pnpm login`, matching the
/// TypeScript CLI, whose env pass keeps the empty value.
#[test]
fn empty_scope_env_var_survives_to_clobber_lower_layers() {
    struct EnvEmptyScope;
    impl EnvVar for EnvEmptyScope {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_SCOPE").then(String::new)
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvEmptyScope>().machine;
    assert_eq!(settings.scope.as_deref(), Some(""));
}

#[test]
fn access_reads_from_environment() {
    struct Env;
    impl EnvVar for Env {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_ACCESS").then(|| "restricted".to_owned())
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<Env>().settings;
    assert_eq!(settings.access.as_deref(), Some("restricted"));
}

#[test]
fn an_access_env_var_outside_the_closed_set_is_ignored() {
    struct Env;
    impl EnvVar for Env {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_ACCESS").then(|| "Public".to_owned())
        }
    }
    assert_eq!(TrustedSettings::from_pnpm_config_env::<Env>().settings.access, None);
}

#[test]
fn provenance_env_var_parses_false() {
    struct Env;
    impl EnvVar for Env {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_PROVENANCE").then(|| "false".to_owned())
        }
    }
    assert_eq!(TrustedSettings::from_pnpm_config_env::<Env>().settings.provenance, Some(false));
}

#[test]
fn tri_array_env_var_parses_arrays_and_rejects_null() {
    assert_eq!(parse_tri_array(r#"["a","b"]"#), Some(vec!["a".to_owned(), "b".to_owned()]));
    assert_eq!(parse_tri_array("null"), None);
    assert_eq!(parse_tri_array("not-json"), None);
}

#[test]
fn store_index_format_env_var_parses_its_two_values() {
    macro_rules! env_with_store_index_format {
        ($name:ident, $value:expr) => {
            struct $name;
            impl EnvVar for $name {
                fn var(name: &str) -> Option<String> {
                    (name == "PNPM_CONFIG_STORE_INDEX_FORMAT").then(|| $value.to_owned())
                }
            }
        };
    }

    env_with_store_index_format!(EnvFiles, "files");
    env_with_store_index_format!(EnvSqlite, "sqlite");
    env_with_store_index_format!(EnvNonsense, "postgres");

    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<EnvFiles>().settings.store_index_format,
        Some(StoreIndexFormat::Files),
    );
    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<EnvSqlite>().settings.store_index_format,
        Some(StoreIndexFormat::Sqlite),
    );
    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<EnvNonsense>().settings.store_index_format,
        None,
    );
}

#[test]
fn virtual_store_type_env_var_parses_its_two_values() {
    macro_rules! env_with_virtual_store_type {
        ($name:ident, $value:expr) => {
            struct $name;
            impl EnvVar for $name {
                fn var(name: &str) -> Option<String> {
                    (name == "PNPM_CONFIG_VIRTUAL_STORE_TYPE").then(|| $value.to_owned())
                }
            }
        };
    }

    env_with_virtual_store_type!(EnvGlobal, "global");
    env_with_virtual_store_type!(EnvProject, "project");
    env_with_virtual_store_type!(EnvNonsense, "shared");

    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<EnvGlobal>().settings.virtual_store_type,
        Some(VirtualStoreType::Global),
    );
    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<EnvProject>().settings.virtual_store_type,
        Some(VirtualStoreType::Project),
    );
    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<EnvNonsense>().settings.virtual_store_type,
        None,
    );
}

/// The environment can only spell the boolean, so it reaches the same
/// shorthand arm a yaml layer's boolean does: the object form's gates give way
/// to it and the remote tier it says nothing about survives.
#[test]
fn a_side_effects_cache_env_var_replaces_the_object_form() {
    struct EnvSideEffectsCacheOff;
    impl EnvVar for EnvSideEffectsCacheOff {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_SIDE_EFFECTS_CACHE").then(|| "false".to_owned())
        }
    }
    let declared: WorkspaceSettings = serde_saphyr::from_str(
        r"
sideEffectsCache:
  read: true
  write: true
  remote:
    org: acme
",
    )
    .unwrap();

    let mut config = Config::new();
    declared.apply_to(&mut config, Path::new("/workspace"));
    TrustedSettings::from_pnpm_config_env::<EnvSideEffectsCacheOff>().settings
        .apply_to(&mut config, Path::new("/workspace"));

    assert!(!config.side_effects_cache_read());
    assert!(!config.side_effects_cache_write());
    assert_eq!(config.remote_side_effects_cache.expect("shared cache config").org, "acme");
}

#[test]
fn tag_version_prefix_reads_from_the_environment() {
    struct EnvPrefix;
    impl EnvVar for EnvPrefix {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_TAG_VERSION_PREFIX").then(|| "release-".to_owned())
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvPrefix>().settings;
    assert_eq!(settings.tag_version_prefix.as_deref(), Some("release-"));

    struct EnvEmptyPrefix;
    impl EnvVar for EnvEmptyPrefix {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_TAG_VERSION_PREFIX").then(String::new)
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvEmptyPrefix>().settings;
    assert_eq!(settings.tag_version_prefix.as_deref(), Some(""));
}

#[test]
fn git_tag_version_reads_from_the_environment() {
    struct Env;
    impl EnvVar for Env {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_GIT_TAG_VERSION").then(|| "false".to_owned())
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<Env>().settings;
    assert_eq!(settings.git_tag_version, Some(false));
}

#[test]
fn publish_branch_reads_from_environment() {
    struct Env;
    impl EnvVar for Env {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_PUBLISH_BRANCH").then(|| "production".to_owned())
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<Env>().settings;
    assert_eq!(settings.publish_branch.as_deref(), Some("production"));
}

#[test]
fn publish_wait_timeout_reads_from_environment() {
    struct Env;
    impl EnvVar for Env {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_PUBLISH_WAIT_TIMEOUT").then(|| "600000".to_owned())
        }
    }
    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<Env>().settings.publish_wait_timeout,
        Some(600_000),
    );
}

#[test]
fn skills_settings_parse_from_env() {
    struct Env;
    impl EnvVar for Env {
        fn var(name: &str) -> Option<String> {
            match name {
                "PNPM_CONFIG_SKILLS_DIRS" => Some("[]".to_owned()),
                "PNPM_CONFIG_SKILLS_GITIGNORE" => Some("false".to_owned()),
                _ => None,
            }
        }
    }
    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<Env>().settings.skills,
        Some(crate::SkillsSettings { dirs: Some(Vec::new()), gitignore: Some(false) }),
    );
}

#[test]
fn tag_parses_from_env() {
    struct EnvTag;
    impl EnvVar for EnvTag {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_TAG").then(|| "next".to_owned())
        }
    }
    assert_eq!(
        TrustedSettings::from_pnpm_config_env::<EnvTag>().settings.tag.as_deref(),
        Some("next"),
    );
}

/// Every setting has a `PNPM_CONFIG_*` read or is listed in
/// [`SETTINGS_NOT_READ_FROM_ENV`] with the reason it has none.
#[test]
fn every_setting_is_read_from_the_environment() {
    let requested = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let record = |suffix: &str| {
        requested
            .borrow_mut()
            .insert(crate::naming_cases::to_camel_case(&suffix.to_lowercase()));
        None
    };
    TrustedSettings::from_reader(&super::StringReader { read: &record, read_allow_empty: &record });
    let requested = requested.into_inner();

    let Ok(serde_json::Value::Object(settings)) =
        TrustedSettings::from_resolved(&Config::default()).to_json()
    else {
        panic!("the projected settings serialize to a JSON object");
    };
    let unread: Vec<&str> = settings
        .keys()
        .map(String::as_str)
        .filter(|key| !requested.contains(*key))
        .filter(|key| !SETTINGS_NOT_READ_FROM_ENV.contains(key))
        .collect();
    assert_eq!(unread, Vec::<&str>::new(), "settings with no PNPM_CONFIG_* read");

    let stale: Vec<&str> = SETTINGS_NOT_READ_FROM_ENV
        .iter()
        .copied()
        .filter(|key| requested.contains(*key) || !settings.contains_key(*key))
        .collect();
    assert_eq!(stale, Vec::<&str>::new(), "listed settings that are read or no longer exist");
}

const SETTINGS_NOT_READ_FROM_ENV: &[&str] = &[
    // Read under the nested key's suffix, such as `NODE_PACKAGE_MAP_MODE`.
    "nodePackageMap",
    "macosBackup",
    "skills",
    // A section of the global `config.yaml`, which `PNPM_CONFIG_*` overrides
    // setting by setting.
    "globalPackagesConfig",
    // Read with the auth files, not through the overlay.
    "_auth",
    "npmrcAuthFile",
    // Not in the schema pnpm v11 reads `PNPM_CONFIG_*` against.
    "audit",
    "bootConfig",
    "cargo",
    "catalog",
    "catalogPrune",
    "catalogs",
    "cleanupUnusedCatalogs",
    "configDependencies",
    "ignoredBuiltDependencies",
    "namedRegistries",
    "neverBuiltDependencies",
    "onlyBuiltDependencies",
    "packageConfigs",
    "packages",
    "permissions",
    "pipelineBase",
    "pipelines",
    "python",
    "registries",
    "remoteCache",
    "remoteSideEffectsCache",
    "requiredScripts",
    "tasks",
    "update",
    "versioning",
];

#[test]
fn lowercase_env_var_wins_over_uppercase() {
    struct EnvBoth;
    impl EnvVar for EnvBoth {
        fn var(name: &str) -> Option<String> {
            match name {
                "pnpm_config_store_dir" => Some("/lower".to_owned()),
                "PNPM_CONFIG_STORE_DIR" => Some("/upper".to_owned()),
                "pnpm_config_save_prefix" => Some("~".to_owned()),
                "PNPM_CONFIG_SAVE_PREFIX" => Some("^".to_owned()),
                _ => None,
            }
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvBoth>().settings;
    assert_eq!(settings.store_dir.as_deref(), Some("/lower"));
    assert_eq!(settings.save_prefix.as_deref(), Some("~"));
}

#[test]
fn empty_env_var_falls_back_to_the_other_spelling() {
    struct EnvEmptyUpper;
    impl EnvVar for EnvEmptyUpper {
        fn var(name: &str) -> Option<String> {
            match name {
                "pnpm_config_store_dir" => Some("/lower".to_owned()),
                "PNPM_CONFIG_STORE_DIR" => Some(String::new()),
                _ => None,
            }
        }
    }
    struct EnvEmptyLower;
    impl EnvVar for EnvEmptyLower {
        fn var(name: &str) -> Option<String> {
            match name {
                "pnpm_config_store_dir" => Some(String::new()),
                "PNPM_CONFIG_STORE_DIR" => Some("/upper".to_owned()),
                _ => None,
            }
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvEmptyUpper>().settings;
    assert_eq!(settings.store_dir.as_deref(), Some("/lower"));
    let settings = TrustedSettings::from_pnpm_config_env::<EnvEmptyLower>().settings;
    assert_eq!(settings.store_dir.as_deref(), Some("/upper"));
}

#[test]
fn empty_uppercase_env_var_does_not_override_lowercase_allow_empty_setting() {
    struct EnvEmptyUpperSavePrefix;
    impl EnvVar for EnvEmptyUpperSavePrefix {
        fn var(name: &str) -> Option<String> {
            match name {
                "pnpm_config_save_prefix" => Some("~".to_owned()),
                "PNPM_CONFIG_SAVE_PREFIX" => Some(String::new()),
                _ => None,
            }
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvEmptyUpperSavePrefix>().settings;
    assert_eq!(settings.save_prefix.as_deref(), Some("~"));
}

#[test]
fn empty_lowercase_env_var_overrides_uppercase_allow_empty_setting() {
    struct EnvEmptyLowerSavePrefix;
    impl EnvVar for EnvEmptyLowerSavePrefix {
        fn var(name: &str) -> Option<String> {
            match name {
                "pnpm_config_save_prefix" => Some(String::new()),
                "PNPM_CONFIG_SAVE_PREFIX" => Some("^".to_owned()),
                _ => None,
            }
        }
    }
    let settings = TrustedSettings::from_pnpm_config_env::<EnvEmptyLowerSavePrefix>().settings;
    assert_eq!(settings.save_prefix.as_deref(), Some(""));
}
