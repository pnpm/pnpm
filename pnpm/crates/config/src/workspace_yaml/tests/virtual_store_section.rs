use super::super::settings::WorkspaceSettings;
use crate::Config;
use pretty_assertions::assert_eq;
use std::path::Path;

const SECTION: &str = "virtualStore: {type: global, dir: nested, dirMaxLength: 50}\n";

fn apply(yaml: &str) -> Config {
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/workspace"));
    config
}

fn assert_section_applied(config: &Config) {
    assert!(config.enable_global_virtual_store);
    assert_eq!(
        config.configured_virtual_store_dir.as_deref(),
        Some(Path::new("/workspace").join("nested").as_path()),
    );
    assert_eq!(config.virtual_store_dir_max_length, 50);
}

#[test]
fn virtual_store_section_applies_every_field() {
    assert_section_applied(&apply(SECTION));
}

#[test]
fn virtual_store_fields_win_over_flat_settings() {
    for store_type in ["virtualStoreType: project", "enableGlobalVirtualStore: false"] {
        assert_section_applied(&apply(&format!(
            "{SECTION}{store_type}\nvirtualStoreDir: flat\nvirtualStoreDirMaxLength: 90\n",
        )));
    }
}

#[test]
fn unset_virtual_store_fields_keep_flat_settings() {
    let config = apply(
        "virtualStore: {dir: nested}\nvirtualStoreType: global\nvirtualStoreDirMaxLength: 90\n",
    );
    assert!(config.enable_global_virtual_store);
    assert_eq!(config.virtual_store_dir_max_length, 90);
}

#[test]
fn virtual_store_section_survives_global_config_clearing() {
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(SECTION).unwrap();
    settings.clear_workspace_only_fields();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/workspace"));
    assert_section_applied(&config);
}

#[test]
fn virtual_store_section_rejects_invalid_values() {
    for value in [
        "shared",
        "true",
        "[global, store]",
        "{type: shared}",
        "{dirMaxLength: -1}",
        "{globalDir: x}",
    ] {
        assert!(
            serde_saphyr::from_str::<WorkspaceSettings>(&format!("virtualStore: {value}")).is_err(),
            "{value}",
        );
    }
}

#[test]
fn virtual_store_hook_delta_expands_into_flat_settings() {
    let mut delta = serde_json::json!({
        "virtualStore": {"type": "global", "dir": null, "dirMaxLength": 50},
        "virtualStoreDir": "flat",
        "virtualStoreDirMaxLength": 90
    });
    WorkspaceSettings::expand_grouped_settings_delta(&mut delta).unwrap();
    assert_eq!(
        delta,
        serde_json::json!({
            "virtualStoreType": "global",
            "virtualStoreDir": null,
            "virtualStoreDirMaxLength": 50
        }),
    );
}

#[test]
fn virtual_store_hook_null_section_keeps_flat_values_from_the_same_hook() {
    let mut delta = serde_json::json!({"virtualStore": null, "virtualStoreDir": "flat"});
    WorkspaceSettings::expand_grouped_settings_delta(&mut delta).unwrap();
    assert_eq!(
        delta,
        serde_json::json!({
            "virtualStoreType": null,
            "virtualStoreDir": "flat",
            "virtualStoreDirMaxLength": null
        }),
    );
}

#[test]
fn virtual_store_dir_places_the_store_that_type_selects() {
    for (store_type, is_global) in [("global", true), ("project", false)] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("pnpm-workspace.yaml"),
            format!("virtualStore: {{type: {store_type}, dir: store}}\n"),
        )
        .unwrap();
        let config = Config::default().current::<crate::Host>(dir.path()).unwrap();
        assert_eq!(config.enable_global_virtual_store, is_global);
        assert_eq!(config.virtual_store_dir(), dir.path().join("store"), "{store_type}");
    }
}

#[test]
fn a_scalar_virtual_store_sets_only_the_type() {
    let config =
        apply("virtualStore: global\nvirtualStoreType: project\nvirtualStoreDirMaxLength: 90\n");
    assert!(config.enable_global_virtual_store);
    assert_eq!(config.virtual_store_dir_max_length, 90);
    let config = apply("virtualStore: project\nenableGlobalVirtualStore: true\n");
    assert!(!config.enable_global_virtual_store);

    let mut delta = serde_json::json!({"virtualStore": "global", "virtualStoreDir": "flat"});
    WorkspaceSettings::expand_grouped_settings_delta(&mut delta).unwrap();
    let expected = serde_json::json!({"virtualStoreType": "global", "virtualStoreDir": "flat"});
    assert_eq!(delta, expected);
}

#[test]
fn virtual_store_hook_null_section_keeps_the_boolean_type_from_the_same_hook() {
    let mut delta = serde_json::json!({"virtualStore": null, "enableGlobalVirtualStore": true});
    WorkspaceSettings::expand_grouped_settings_delta(&mut delta).unwrap();
    assert_eq!(delta.get("virtualStoreType"), None);
    assert_eq!(delta["enableGlobalVirtualStore"], true);
}
