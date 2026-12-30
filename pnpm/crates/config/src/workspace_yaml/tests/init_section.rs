use super::super::settings::WorkspaceSettings;
use crate::{
    Config,
    InitType,
};
use pretty_assertions::assert_eq;
use std::path::Path;

#[test]
fn parses_init_section_from_yaml_and_applies() {
    let yaml = r"
init:
  type: commonjs
  packageManager: false
  version: 2.0.0
  license: MIT
  author:
    name: pnpm
    email: xxxxxx@pnpm.com
    url: https://www.github.com/pnpm
";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.init_type, InitType::Commonjs);
    assert!(!config.init_package_manager);
    assert_eq!(config.init_version.as_deref(), Some("2.0.0"));
    assert_eq!(config.init_license.as_deref(), Some("MIT"));
    assert_eq!(config.init_author_name.as_deref(), Some("pnpm"));
    assert_eq!(config.init_author_email.as_deref(), Some("xxxxxx@pnpm.com"));
    assert_eq!(config.init_author_url.as_deref(), Some("https://www.github.com/pnpm"));
}

#[test]
fn init_nested_fields_win_over_flat_counterparts() {
    let yaml = r"
init:
  type: commonjs
  version: 2.0.0
  author:
    name: Nested
initType: module
initVersion: 1.0.0
initLicense: ISC
initAuthorName: Flat
initAuthorEmail: flat@example.com
";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.init_type, InitType::Commonjs);
    assert_eq!(config.init_version.as_deref(), Some("2.0.0"));
    assert_eq!(config.init_license.as_deref(), Some("ISC"));
    assert_eq!(config.init_author_name.as_deref(), Some("Nested"));
    assert_eq!(config.init_author_email.as_deref(), Some("flat@example.com"));
}

#[test]
fn init_section_rejects_invalid_values() {
    for yaml in [
        "init:\n  type: unknown\n",
        "init:\n  packageManager: maybe\n",
        "init:\n  unknownField: true\n",
        "init:\n  author:\n    unknownField: true\n",
        "init: module\n",
    ] {
        assert!(serde_saphyr::from_str::<WorkspaceSettings>(yaml).is_err(), "{yaml}");
    }
}

#[test]
fn init_section_survives_global_config_clearing() {
    let mut settings: WorkspaceSettings =
        serde_saphyr::from_str("init:\n  version: 2.0.0\n  packageManager: false\n").unwrap();
    settings.clear_workspace_only_fields();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.init_version.as_deref(), Some("2.0.0"));
    assert!(!config.init_package_manager);
}

#[test]
fn init_hook_delta_expands_before_command_line_filtering() {
    let mut delta = serde_json::json!({
        "init": {
            "type": "commonjs",
            "packageManager": false,
            "version": "2.0.0",
            "license": "MIT",
            "author": {"name": "pnpm", "email": "dev@pnpm.com", "url": "https://pnpm.io"}
        },
        "initLicense": "ISC"
    });
    WorkspaceSettings::expand_grouped_settings_delta(&mut delta).unwrap();
    assert_eq!(
        delta,
        serde_json::json!({
            "initType": "commonjs",
            "initPackageManager": false,
            "initVersion": "2.0.0",
            "initLicense": "MIT",
            "initAuthorName": "pnpm",
            "initAuthorEmail": "dev@pnpm.com",
            "initAuthorUrl": "https://pnpm.io"
        }),
    );
}

#[test]
fn init_hook_resets_nested_nulls_only() {
    let mut delta = serde_json::json!({
        "init": {"license": null, "author": {"name": null, "email": "dev@pnpm.com"}},
        "initLicense": "ISC"
    });
    WorkspaceSettings::expand_grouped_settings_delta(&mut delta).unwrap();
    assert_eq!(
        delta,
        serde_json::json!({
            "initLicense": null,
            "initAuthorName": null,
            "initAuthorEmail": "dev@pnpm.com"
        }),
    );
}

#[test]
fn init_hook_whole_section_null_preserves_flat_key_from_same_hook() {
    let mut delta = serde_json::json!({"init": null, "initLicense": "ISC"});
    WorkspaceSettings::expand_grouped_settings_delta(&mut delta).unwrap();
    let expected = serde_json::json!({
        "initType": null,
        "initPackageManager": null,
        "initVersion": null,
        "initLicense": "ISC",
        "initAuthorName": null,
        "initAuthorEmail": null,
        "initAuthorUrl": null
    });
    assert_eq!(delta, expected);
}
