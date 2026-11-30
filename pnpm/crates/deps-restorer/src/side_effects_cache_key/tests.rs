use super::{
    SideEffectsCacheKey,
    SideEffectsCacheKeyError,
};
use pnpm_config::{
    Config,
    ForEveryPackage,
    SideEffectsCacheKeySettings,
};
use pretty_assertions::{
    assert_eq,
    assert_ne,
};

/// Variables no test environment sets, so a value comes from `extraEnv`
/// or nowhere.
const FIRST: &str = "PNPM_TEST_SIDE_EFFECTS_CACHE_KEY_FIRST";
const SECOND: &str = "PNPM_TEST_SIDE_EFFECTS_CACHE_KEY_SECOND";

fn config_listing(names: &[&str], extra_env: &[(&str, &str)]) -> Config {
    let mut config = Config::new();
    config.side_effects_cache_key = Some(SideEffectsCacheKeySettings {
        env: Some(ForEveryPackage(
            names
                .iter()
                .map(ToString::to_string)
                .collect(),
        )),
        exclude_node_version: None,
    });
    config.extra_env = extra_env
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    config
}

#[test]
fn unset_fields_change_no_key() {
    assert_eq!(SideEffectsCacheKey::from_config(&Config::new()), SideEffectsCacheKey::default());
}

#[test]
fn an_unset_variable_differs_from_an_empty_one() {
    let unset = SideEffectsCacheKey::from_config(&config_listing(&[FIRST], &[]));
    let empty = SideEffectsCacheKey::from_config(&config_listing(&[FIRST], &[(FIRST, "")]));
    assert!(unset.env_hash.is_some());
    assert_ne!(unset.env_hash, empty.env_hash);
}

#[test]
fn the_order_of_the_list_does_not_change_the_hash() {
    let values = [(FIRST, "electron"), (SECOND, "43.8.6")];
    assert_eq!(
        SideEffectsCacheKey::from_config(&config_listing(&[FIRST, SECOND], &values)),
        SideEffectsCacheKey::from_config(&config_listing(&[SECOND, FIRST], &values)),
    );
}

#[test]
fn a_value_from_extra_env_takes_part_in_the_hash() {
    assert_ne!(
        SideEffectsCacheKey::from_config(&config_listing(&[FIRST], &[(FIRST, "electron")])),
        SideEffectsCacheKey::from_config(&config_listing(&[FIRST], &[(FIRST, "node")])),
    );
}

#[test]
fn exclude_node_version_drops_the_node_major_without_detecting_it() {
    let mut config = Config::new();
    config.side_effects_cache_key = Some(SideEffectsCacheKeySettings {
        env: None,
        exclude_node_version: Some(ForEveryPackage(true)),
    });
    let key = SideEffectsCacheKey::from_config(&config);
    let host = key.engine_name(|| unreachable!("the Node.js major is not detected"));
    assert_eq!(
        host,
        Some(format!("{};{}", pnpm_graph_hasher::host_platform(), pnpm_graph_hasher::host_arch())),
    );
    assert_eq!(
        SideEffectsCacheKey::default().engine_name(|| Some(22)),
        Some(pnpm_graph_hasher::engine_name(22, None, None)),
    );
}

#[test]
fn a_variable_pnpm_sets_for_a_script_is_rejected() {
    let error = SideEffectsCacheKey::check(&config_listing(&["CC", "NODE"], &[])).unwrap_err();
    let SideEffectsCacheKeyError::ReservedEnvName { name } = error;
    assert_eq!(name, "NODE");
    let error = SideEffectsCacheKey::check(&config_listing(&["NODE_OPTIONS"], &[])).unwrap_err();
    let SideEffectsCacheKeyError::ReservedEnvName { name } = error;
    assert_eq!(name, "NODE_OPTIONS");
    SideEffectsCacheKey::check(&config_listing(&["CC", "PATH", "npm_config_node_gyp"], &[]))
        .unwrap();
}
