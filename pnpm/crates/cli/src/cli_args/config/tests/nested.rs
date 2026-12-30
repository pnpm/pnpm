use super::{
    super::{
        ConfigFlags,
        ConfigLocation,
        config_delete,
        config_set,
    },
    config_with_dir,
    flags,
    read_yaml,
};
use serde_json::json;
use tempfile::TempDir;

#[test]
fn dotted_set_edits_only_the_named_global_field() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(tmp.path());
    let path = tmp.path().join("config.yaml");
    std::fs::write(
        &path,
        "globalPackagesConfig:\n  trustPolicy: no-downgrade # keep this comment\n",
    )
    .unwrap();
    config_set(
        &config,
        tmp.path(),
        flags(true, None, false),
        "globalPackagesConfig.virtual-store-type".into(),
        "project".into(),
    )
    .unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains("# keep this comment"));
    assert_eq!(
        read_yaml(&path).unwrap(),
        json!({"globalPackagesConfig":{"trustPolicy":"no-downgrade","virtualStoreType":"project"}}),
    );
    config_set(
        &config,
        tmp.path(),
        flags(true, None, true),
        "globalPackagesConfig".into(),
        r#"{"virtualStoreType":"global"}"#.into(),
    )
    .unwrap();
    assert_eq!(
        read_yaml(&path).unwrap(),
        json!({"globalPackagesConfig":{"virtualStoreType":"global"}}),
    );
}

#[test]
fn dotted_set_accepts_an_unquoted_scoped_package() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "overrides.@example/foo".into(),
        "^1.0.0".into(),
    )
    .unwrap();
    assert_eq!(
        read_yaml(&tmp.path().join("pnpm-workspace.yaml")).unwrap(),
        json!({"overrides":{"@example/foo":"^1.0.0"}}),
    );
}

#[test]
fn set_rejects_an_unquoted_key_with_a_space() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    let error = config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "store dir".into(),
        "x".into(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("Unexpected identifier dir"), "{error}");
    assert!(
        !tmp.path()
            .join("pnpm-workspace.yaml")
            .exists(),
    );
}

#[test]
fn package_name_punctuation_in_a_setting_name_does_not_reach_another_setting() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(tmp.path());
    let path = tmp.path().join("config.yaml");
    let original = "storeDir: /store\nglobalPackagesConfig:\n  trustPolicy: no-downgrade\n";
    std::fs::write(&path, original).unwrap();
    for key in ["store:dir", "store/dir", "store@dir", "global:packages:config.trustPolicy"] {
        config_set(&config, tmp.path(), flags(true, None, false), key.into(), "x".into())
            .expect_err(key);
        config_delete(
            &config,
            tmp.path(),
            ConfigFlags { global: true, ..ConfigFlags::default() },
            key.into(),
        )
        .expect_err(key);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original, "{key}");
    }
}

#[test]
fn dotted_delete_removes_only_the_named_global_field() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(tmp.path());
    let path = tmp.path().join("config.yaml");
    std::fs::write(
        &path,
        "globalPackagesConfig:\n  trustPolicy: no-downgrade # keep this comment\n  virtualStoreType: project\n",
    )
    .unwrap();
    config_delete(
        &config,
        tmp.path(),
        ConfigFlags { global: true, ..ConfigFlags::default() },
        "globalPackagesConfig.virtualStoreType".into(),
    )
    .unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains("# keep this comment"));
    assert_eq!(
        read_yaml(&path).unwrap(),
        json!({"globalPackagesConfig":{"trustPolicy":"no-downgrade"}}),
    );
}

#[test]
fn dotted_delete_of_a_missing_field_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.yaml");
    let original = "globalPackagesConfig:\n  trustPolicy: no-downgrade\n";
    std::fs::write(&path, original).unwrap();
    config_delete(
        &config_with_dir(tmp.path()),
        tmp.path(),
        ConfigFlags { global: true, ..ConfigFlags::default() },
        "globalPackagesConfig.virtualStoreType".into(),
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

    let missing_dir = tmp.path().join("missing-config");
    config_delete(
        &config_with_dir(&missing_dir),
        tmp.path(),
        ConfigFlags { global: true, ..ConfigFlags::default() },
        "globalPackagesConfig.virtualStoreType".into(),
    )
    .unwrap();
    assert!(!missing_dir.join("config.yaml").exists());
}

#[test]
fn dotted_delete_removes_a_project_field() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("pnpm-workspace.yaml");
    std::fs::write(&path, "catalog:\n  example: '1.0.0'\n  other: '2.0.0'\n").unwrap();
    config_delete(
        &config_with_dir(tmp.path()),
        tmp.path(),
        ConfigFlags { location: Some(ConfigLocation::Project), ..ConfigFlags::default() },
        "catalog.example".into(),
    )
    .unwrap();
    assert_eq!(read_yaml(&path).unwrap(), json!({"catalog":{"other":"2.0.0"}}));
}

#[test]
fn dotted_delete_removes_a_field_of_a_refused_project_setting() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("pnpm-workspace.yaml");
    std::fs::write(
        &path,
        "globalPackagesConfig:\n  trustPolicy: no-downgrade\n  virtualStoreType: project\n",
    )
    .unwrap();
    config_delete(
        &config_with_dir(tmp.path()),
        tmp.path(),
        ConfigFlags { location: Some(ConfigLocation::Project), ..ConfigFlags::default() },
        "globalPackagesConfig.virtualStoreType".into(),
    )
    .unwrap();
    assert_eq!(
        read_yaml(&path).unwrap(),
        json!({"globalPackagesConfig":{"trustPolicy":"no-downgrade"}}),
    );
}

#[test]
fn dotted_delete_under_a_setting_that_is_not_a_mapping_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.yaml");
    for original in ["globalPackagesConfig:\n", "globalPackagesConfig: false\n"] {
        std::fs::write(&path, original).unwrap();
        config_delete(
            &config_with_dir(tmp.path()),
            tmp.path(),
            ConfigFlags { global: true, ..ConfigFlags::default() },
            "globalPackagesConfig.virtualStoreType".into(),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
}

#[test]
fn dotted_project_delete_under_a_setting_that_is_not_a_mapping_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("pnpm-workspace.yaml");
    let original = "catalog:\n";
    std::fs::write(&path, original).unwrap();
    config_delete(
        &config_with_dir(tmp.path()),
        tmp.path(),
        ConfigFlags { location: Some(ConfigLocation::Project), ..ConfigFlags::default() },
        "catalog.example".into(),
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn dotted_delete_removes_a_field_from_the_file_that_owns_the_catalog() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("pnpm-workspace.yaml");
    let include = tmp.path().join("settings/catalog.yaml");
    std::fs::create_dir(include.parent().unwrap()).unwrap();
    let index = "include:\n  ./settings/catalog.yaml: [catalogs.tools]\n";
    std::fs::write(&root, index).unwrap();
    std::fs::write(&include, "catalogs:\n  tools:\n    existing: '2'\n    keep: '3'\n").unwrap();
    config_delete(
        &config_with_dir(tmp.path()),
        tmp.path(),
        ConfigFlags { location: Some(ConfigLocation::Project), ..ConfigFlags::default() },
        "catalogs.tools.existing".into(),
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&root).unwrap(), index);
    assert_eq!(read_yaml(&include).unwrap(), json!({"catalogs":{"tools":{"keep":"3"}}}));
}

#[test]
fn dotted_set_creates_a_project_mapping() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(tmp.path());
    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "catalog.example".into(),
        "1.0.0".into(),
    )
    .unwrap();
    assert_eq!(
        read_yaml(&tmp.path().join("pnpm-workspace.yaml")).unwrap(),
        json!({"catalog":{"example":"1.0.0"}}),
    );
}

#[test]
fn dotted_set_updates_the_file_that_owns_the_catalog() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("pnpm-workspace.yaml");
    let include = tmp.path().join("settings/catalog.yaml");
    std::fs::create_dir(include.parent().unwrap()).unwrap();
    let index = "include:\n  ./settings/catalog.yaml: [catalogs.tools]\n";
    std::fs::write(&root, index).unwrap();
    std::fs::write(&include, "catalogs:\n  tools:\n    existing: '2'\n").unwrap();
    config_set(
        &config_with_dir(tmp.path()),
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "catalogs.tools.example".into(),
        "link:./local".into(),
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(root).unwrap(), index);
    assert_eq!(
        read_yaml(&include).unwrap(),
        json!({"catalogs":{"tools":{"example":"link:../local","existing":"2"}}}),
    );
}

#[test]
fn dotted_set_edits_and_validates_init_fields() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(tmp.path());
    let project = flags(false, Some(ConfigLocation::Project), false);
    config_set(&config, tmp.path(), project, "init.type".into(), "commonjs".into()).unwrap();
    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), true),
        "init.packageManager".into(),
        "false".into(),
    )
    .unwrap();
    config_set(&config, tmp.path(), project, "init.author.name".into(), "pnpm".into()).unwrap();
    let path = tmp.path().join("pnpm-workspace.yaml");
    assert_eq!(
        read_yaml(&path).unwrap(),
        json!({"init":{"type":"commonjs","packageManager":false,"author":{"name":"pnpm"}}}),
    );
    let before = std::fs::read_to_string(&path).unwrap();
    assert!(config_set(&config, tmp.path(), project, "init.type".into(), "bogus".into()).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
}

#[test]
fn dotted_set_refuses_to_turn_a_scalar_setting_into_a_mapping() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(tmp.path());
    assert!(
        config_set(
            &config,
            tmp.path(),
            flags(true, None, false),
            "storeDir.example".into(),
            "value".into()
        )
        .is_err(),
    );
    assert!(!tmp.path().join("config.yaml").exists());
}

#[test]
fn dotted_set_keeps_delegated_settings_with_their_owner() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("pnpm-workspace.yaml");
    let include = tmp.path().join("catalog.yaml");
    let index = "include:\n  ./catalog.yaml: [catalog]\n";
    std::fs::write(&root, index).unwrap();
    let original = "catalog:\n  entries: {}\n";
    std::fs::write(&include, original).unwrap();
    let result = config_set(
        &config_with_dir(tmp.path()),
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "catalog.mode".into(),
        "strict".into(),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("catalogMode"),
    );
    assert_eq!(std::fs::read_to_string(include).unwrap(), original);
}

#[test]
fn dotted_set_refuses_a_second_spelling_of_the_default_catalog() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("pnpm-workspace.yaml");
    let config = config_with_dir(tmp.path());
    for (original, key) in [
        ("catalog: {example: '1'}\n", "catalogs.default.other"),
        ("catalogs: {default: {example: '1'}}\n", "catalog.other"),
    ] {
        std::fs::write(&path, original).unwrap();
        let err = config_set(
            &config,
            tmp.path(),
            flags(false, Some(ConfigLocation::Project), false),
            key.into(),
            "1".into(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("default catalog"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
}

#[test]
fn dotted_set_uses_the_field_type_for_plain_numbers() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(tmp.path());
    let project = flags(false, Some(ConfigLocation::Project), false);
    for (key, raw) in [("tasks.compile.priority", "1"), ("catalog.priority", "1")] {
        config_set(&config, tmp.path(), project, key.into(), raw.into()).unwrap();
    }
    let yaml = read_yaml(&tmp.path().join("pnpm-workspace.yaml")).unwrap();
    assert_eq!(yaml["tasks"]["compile"]["priority"], json!(1));
    assert_eq!(yaml["catalog"]["priority"], json!("1"));
}

#[test]
fn dotted_set_records_build_decisions_and_preserves_explicit_strings() {
    for (key, global, json_input, raw, expected) in [
        ("allowBuilds.example", false, false, "true", json!(true)),
        ("permissions.example.build", false, false, "false", json!(false)),
        ("permissions.rules.example.build", false, false, "true", json!(true)),
        ("globalPackagesConfig.allowBuilds.example", true, false, "true", json!(true)),
        ("allowBuilds.example", false, true, r#""true""#, json!("true")),
        ("catalog.example", false, false, "true", json!("true")),
    ] {
        let tmp = TempDir::new().unwrap();
        let location = if global { None } else { Some(ConfigLocation::Project) };
        config_set(
            &config_with_dir(tmp.path()),
            tmp.path(),
            flags(global, location, json_input),
            key.into(),
            raw.into(),
        )
        .unwrap();
        let filename = if global { "config.yaml" } else { "pnpm-workspace.yaml" };
        let document = read_yaml(&tmp.path().join(filename)).unwrap();
        let value = key
            .split('.')
            .fold(&document, |node, field| &node[field]);
        assert_eq!(value, &expected, "{key}");
    }
}
