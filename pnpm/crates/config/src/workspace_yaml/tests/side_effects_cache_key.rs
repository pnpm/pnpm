use super::super::{
    SideEffectsCacheSetting,
    WorkspaceSettings,
};
use crate::{
    Config,
    TrustedSettings,
    api::EnvVar,
};
use pretty_assertions::assert_eq;
use std::path::Path;

fn apply_yaml(config: &mut Config, yaml: &str) {
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    settings.apply_to(config, Path::new("/workspace"));
}

#[test]
fn side_effects_cache_key_is_read_resolved_and_reset() {
    let mut config = Config::default();
    apply_yaml(
        &mut config,
        "sideEffectsCache:\n  key:\n    env:\n      - npm_config_runtime\n      - NIX_CC\n    excludeNodeVersion: true\n",
    );
    assert_eq!(
        config.side_effects_cache_key_env(),
        ["npm_config_runtime".to_string(), "NIX_CC".to_string()],
    );
    assert!(config.side_effects_cache_exclude_node_version());
    assert!(config.side_effects_cache_read() && config.side_effects_cache_write());

    let resolved = WorkspaceSettings::from_resolved(&config);
    let Some(SideEffectsCacheSetting::Settings(settings)) = resolved
        .side_effects_cache
        .as_ref()
    else {
        panic!("a configured key keeps the object form: {:?}", resolved.side_effects_cache);
    };
    assert_eq!(settings.key, config.side_effects_cache_key);

    assert!(WorkspaceSettings::reset_setting_to_default::<crate::Host>(
        &mut config,
        &Config::default(),
        "sideEffectsCache",
        Path::new("/workspace"),
    ));
    assert_eq!(config.side_effects_cache_key, None);
}

#[test]
fn a_source_that_sets_one_field_of_key_keeps_the_other() {
    let mut config = Config::default();
    apply_yaml(&mut config, "sideEffectsCache:\n  key:\n    env:\n      - NIX_CC\n");
    apply_yaml(&mut config, "sideEffectsCache:\n  key:\n    excludeNodeVersion: true\n");
    assert_eq!(config.side_effects_cache_key_env(), ["NIX_CC".to_string()]);
    assert!(config.side_effects_cache_exclude_node_version());
}

#[test]
fn the_per_package_form_is_not_supported_yet() {
    for yaml in [
        "sideEffectsCache:\n  key:\n    env:\n      node-pty: [CC]\n",
        "sideEffectsCache:\n  key:\n    excludeNodeVersion:\n      node-pty: true\n",
    ] {
        let error = serde_saphyr::from_str::<WorkspaceSettings>(yaml).unwrap_err().to_string();
        assert!(error.contains("not supported yet"), "{error}");
    }
}

/// An object from the environment that sets only `key` must not turn a
/// disabled cache back on, nor drop the `exclude` of the workspace file.
#[test]
fn an_environment_object_with_only_key_keeps_the_rest() {
    struct Env;
    impl EnvVar for Env {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_CONFIG_SIDE_EFFECTS_CACHE").then(|| {
                r#"{"key":{"excludeNodeVersion":true}}"#.to_owned()
            })
        }
    }
    let mut config = Config::default();
    apply_yaml(
        &mut config,
        "sideEffectsCache:\n  read: false\n  write: false\n  exclude: [java]\n  key:\n    env: [NIX_CC]\n",
    );
    let mut env_settings = TrustedSettings::from_pnpm_config_env::<Env>();
    env_settings.keep_omitted_side_effects_cache_gates();
    env_settings.apply_to(&mut config, Path::new("/workspace"));

    assert!(!config.side_effects_cache_read());
    assert!(!config.side_effects_cache_write());
    assert_eq!(config.side_effects_cache_exclude, Some(vec!["java".to_string()]));
    assert_eq!(config.side_effects_cache_key_env(), ["NIX_CC".to_string()]);
    assert!(config.side_effects_cache_exclude_node_version());
}

#[test]
fn an_omitted_gate_in_a_configuration_file_is_on() {
    let mut config = Config::default();
    config.apply_side_effects_cache_shorthand(false);
    apply_yaml(&mut config, "sideEffectsCache:\n  key:\n    env: [NIX_CC]\n");
    assert!(config.side_effects_cache_read() && config.side_effects_cache_write());
}
