//! pnpm's tests inject a `_config` / `_context`; pacquet builds a [`Config`]
//! and sets the public fields the command reads ([`Config::config_dir`],
//! [`Config::explicit_settings`], [`Config::raw_auth_config`]), the same
//! injection, expressed against pacquet's loaded-config shape.

use super::{
    ConfigFlags,
    ConfigLocation,
    config_get,
    config_list,
    config_set,
    ini,
};
use indexmap::IndexMap;
use pnpm_config::{
    Config,
    Host,
};
use serde_json::{
    Value,
    json,
};
use std::path::{
    Path,
    PathBuf,
};
use tempfile::TempDir;

fn config_with_dir(config_dir: &Path) -> Config {
    Config { config_dir: Some(config_dir.to_path_buf()), ..Config::default() }
}

fn flags(global: bool, location: Option<ConfigLocation>, json: bool) -> ConfigFlags {
    ConfigFlags { global, location, json }
}

fn read_yaml(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(serde_saphyr::from_str(&text).expect("parse yaml"))
}

fn read_ini(path: &Path) -> IndexMap<String, String> {
    let doc = ini::read(path).expect("read ini");
    let mut map = IndexMap::new();
    for (key, value) in doc.entries() {
        map.insert(key.to_string(), value.to_string());
    }
    map
}

// --- config set: INI routing -----------------------------------------------

#[test]
fn set_registry_global_writes_auth_ini() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    let config = config_with_dir(&config_dir);

    config_set(
        &config,
        tmp.path(),
        flags(true, None, false),
        "registry".to_owned(),
        Some("https://npm-registry.example.com/".to_string()),
    )
    .unwrap();

    let ini = read_ini(&config_dir.join("auth.ini"));
    assert_eq!(ini.get("registry").map(String::as_str), Some("https://npm-registry.example.com/"));
}

#[test]
fn set_cafile_global_writes_auth_ini() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    let config = config_with_dir(&config_dir);

    config_set(
        &config,
        tmp.path(),
        flags(true, None, false),
        "cafile".to_owned(),
        Some("some-cafile".into()),
    )
    .unwrap();

    assert_eq!(
        read_ini(&config_dir.join("auth.ini")).get("cafile").map(String::as_str),
        Some("some-cafile"),
    );
}

#[test]
fn token_helper_can_only_be_written_to_global_auth_config() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    let config = config_with_dir(&config_dir);
    let key = "//registry.example/:tokenHelper";
    config_set(
        &config,
        tmp.path(),
        flags(true, None, false),
        key.to_owned(),
        Some("helper".into()),
    )
    .unwrap();
    assert_eq!(read_ini(&config_dir.join("auth.ini")).get(key).map(String::as_str), Some("helper"));
    let error = config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        key.to_owned(),
        Some("helper".into()),
    )
    .unwrap_err();
    assert!(error.to_string().contains("tokenHelper must not be configured"));
    assert!(!tmp.path().join(".npmrc").exists());
}

#[test]
fn set_refuses_unscoped_auth_keys_but_deletes_them() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    let config = config_with_dir(&config_dir);
    let auth_ini = config_dir.join("auth.ini");
    for key in ["_authToken", "_auth", "username", "_password", "tokenHelper", "cert", "key"] {
        let error = config_set(
            &config,
            tmp.path(),
            flags(true, None, false),
            key.to_owned(),
            Some("value".into()),
        )
        .unwrap_err();
        let expected = format!(
            "{key} in {} must be renamed to //registry.npmjs.org/:{key}",
            auth_ini.display(),
        );
        assert!(
            matches!(
                error.downcast_ref::<pnpm_config::LoadWorkspaceYamlError>(),
                Some(pnpm_config::LoadWorkspaceYamlError::UnscopedAuth { problems })
                    if *problems == expected,
            ),
            "{error:?}",
        );
        assert!(!auth_ini.exists());
    }

    for key in ["Cert", "Key"] {
        let error = config_set(
            &config,
            tmp.path(),
            flags(true, None, false),
            key.to_owned(),
            Some("value".into()),
        )
        .unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<pnpm_config::LoadWorkspaceYamlError>(),
                Some(pnpm_config::LoadWorkspaceYamlError::UnscopedAuth { .. }),
            ),
            "{error:?}",
        );
    }
    assert!(!auth_ini.exists());

    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(&auth_ini, "_authToken=old\n").unwrap();
    config_set(&config, tmp.path(), flags(true, None, false), "_authToken".to_owned(), None)
        .unwrap();
    assert_eq!(read_ini(&auth_ini).get("_authToken"), None);
}

#[test]
fn set_scoped_registry_project_creates_npmrc() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "@myorg:registry".to_owned(),
        Some("https://test-registry.example.com/".to_string()),
    )
    .unwrap();

    assert_eq!(
        read_ini(&tmp.path().join(".npmrc")).get("@myorg:registry").map(String::as_str),
        Some("https://test-registry.example.com/"),
    );
    assert!(
        !tmp.path()
            .join("pnpm-workspace.yaml")
            .exists(),
    );
}

#[test]
fn set_per_registry_auth_project_creates_npmrc() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "//registry.example.com/:_auth".to_owned(),
        Some("test-auth-value".to_string()),
    )
    .unwrap();

    assert_eq!(
        read_ini(&tmp.path().join(".npmrc"))
            .get("//registry.example.com/:_auth")
            .map(String::as_str),
        Some("test-auth-value"),
    );
}

// --- config set: YAML routing ----------------------------------------------

#[test]
fn set_pnpm_key_global_writes_config_yaml_as_number() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config = config_with_dir(&config_dir);

    config_set(
        &config,
        tmp.path(),
        flags(true, None, false),
        "fetch-retries".to_owned(),
        Some("1".into()),
    )
    .unwrap();

    assert_eq!(read_yaml(&config_dir.join("config.yaml")).unwrap(), json!({ "fetchRetries": 1 }));
}

#[test]
fn set_registries_global_writes_config_yaml() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config = config_with_dir(&config_dir);

    let registries = json!({
        "default": "https://registry.example.com/",
        "@scope": "https://scope.example.com/",
    });
    config_set(
        &config,
        tmp.path(),
        flags(true, None, true),
        "registries".to_owned(),
        Some(registries.to_string()),
    )
    .unwrap();

    assert_eq!(
        read_yaml(&config_dir.join("config.yaml")).unwrap(),
        json!({ "registries": registries }),
    );
}

#[test]
fn set_macos_backup_requires_a_json_object() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    let config = config_with_dir(&config_dir);

    let err = config_set(
        &config,
        tmp.path(),
        flags(true, None, false),
        "macos-backup".to_owned(),
        Some("false".into()),
    )
    .unwrap_err();
    assert_eq!(err.code().unwrap().to_string(), "ERR_PNPM_CONFIG_SET_STRUCTURED_VALUE");
    assert!(!config_dir.join("config.yaml").exists());

    for value in [
        r#"{"excludeModulesDir":"invalid"}"#,
        r#"{"excludeStoreDir":"invalid"}"#,
        r#"{"excludeStoreDirectory":false}"#,
    ] {
        let err = config_set(
            &config,
            tmp.path(),
            flags(true, None, true),
            "macos-backup".to_owned(),
            Some(value.into()),
        )
        .unwrap_err();
        assert_eq!(err.code().unwrap().to_string(), "ERR_PNPM_CONFIG_SET_STRUCTURED_VALUE");
        assert!(!config_dir.join("config.yaml").exists());
    }

    config_set(
        &config,
        tmp.path(),
        flags(true, None, true),
        "macos-backup".to_owned(),
        Some(r#"{"excludeModulesDir":false,"excludeStoreDir":true}"#.into()),
    )
    .unwrap();
    assert_eq!(
        read_yaml(&config_dir.join("config.yaml")).unwrap(),
        json!({ "macosBackup": { "excludeModulesDir": false, "excludeStoreDir": true } }),
    );
}

#[test]
fn set_camel_key_location_global() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config = config_with_dir(&config_dir);

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Global), false),
        "fetchRetries".to_owned(),
        Some("1".into()),
    )
    .unwrap();

    assert_eq!(read_yaml(&config_dir.join("config.yaml")).unwrap(), json!({ "fetchRetries": 1 }));
}

#[test]
fn set_pnpm_key_project_writes_workspace_yaml() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "virtual-store-dir".to_owned(),
        Some(".pnpm".into()),
    )
    .unwrap();

    assert_eq!(
        read_yaml(&tmp.path().join("pnpm-workspace.yaml")).unwrap(),
        json!({ "virtualStoreDir": ".pnpm" }),
    );
}

/// <https://github.com/pnpm/pnpm/issues/13757>
#[test]
fn set_pnpm_key_project_from_sub_package_writes_workspace_root_yaml() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n").unwrap();
    let sub_package_dir = tmp.path().join("packages/a");
    std::fs::create_dir_all(&sub_package_dir).unwrap();
    let config = Config {
        workspace_dir: Some(tmp.path().to_path_buf()),
        ..config_with_dir(&tmp.path().join("global-config"))
    };

    config_set(
        &config,
        &sub_package_dir,
        flags(false, Some(ConfigLocation::Project), false),
        "virtual-store-dir".to_owned(),
        Some(".pnpm".into()),
    )
    .unwrap();

    assert_eq!(
        read_yaml(&tmp.path().join("pnpm-workspace.yaml")).unwrap(),
        json!({ "packages": ["packages/*"], "virtualStoreDir": ".pnpm" }),
    );
    assert!(!sub_package_dir.join("pnpm-workspace.yaml").exists());
}

/// <https://github.com/pnpm/pnpm/issues/13757>
#[test]
fn set_ini_key_project_from_sub_package_keeps_npmrc_in_current_dir() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n").unwrap();
    let sub_package_dir = tmp.path().join("packages/a");
    std::fs::create_dir_all(&sub_package_dir).unwrap();
    let config = Config {
        workspace_dir: Some(tmp.path().to_path_buf()),
        ..config_with_dir(&tmp.path().join("global-config"))
    };

    config_set(
        &config,
        &sub_package_dir,
        flags(false, Some(ConfigLocation::Project), false),
        "registry".to_owned(),
        Some("https://npm-registry.example.com/".into()),
    )
    .unwrap();

    assert_eq!(
        read_ini(&sub_package_dir.join(".npmrc")).get("registry").map(String::as_str),
        Some("https://npm-registry.example.com/"),
    );
    assert!(!sub_package_dir.join("pnpm-workspace.yaml").exists());
}

#[test]
fn set_global_https_proxy_writes_config_yaml_not_auth_ini() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    let config = config_with_dir(&config_dir);

    config_set(
        &config,
        tmp.path(),
        flags(true, None, false),
        "https-proxy".to_owned(),
        Some("http://proxy.example.com:8443".into()),
    )
    .unwrap();

    assert_eq!(
        read_yaml(&config_dir.join("config.yaml")).unwrap(),
        json!({ "httpsProxy": "http://proxy.example.com:8443" }),
    );
    assert!(!config_dir.join("auth.ini").exists());
}

#[test]
fn set_global_http_proxy_writes_config_yaml() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    let config = config_with_dir(&config_dir);

    config_set(
        &config,
        tmp.path(),
        flags(true, None, false),
        "httpProxy".to_owned(),
        Some("http://proxy.example.com:8080".into()),
    )
    .unwrap();

    assert_eq!(
        read_yaml(&config_dir.join("config.yaml")).unwrap(),
        json!({ "httpProxy": "http://proxy.example.com:8080" }),
    );
}

#[test]
fn set_global_no_proxy_writes_config_yaml() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    let config = config_with_dir(&config_dir);

    config_set(
        &config,
        tmp.path(),
        flags(true, None, false),
        "no-proxy".to_owned(),
        Some("localhost,127.0.0.1".into()),
    )
    .unwrap();

    assert_eq!(
        read_yaml(&config_dir.join("config.yaml")).unwrap(),
        json!({ "noProxy": "localhost,127.0.0.1" }),
    );
}

#[test]
fn set_key_equals_value_form() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));

    // value with an embedded `=` keeps everything after the first `=`.
    super::split_set_params(Some("lockfile-dir=foo=bar".into()), None, "set")
        .map(|(k, v)| {
            config_set(
                &config,
                tmp.path(),
                flags(false, Some(ConfigLocation::Project), false),
                k,
                Some(v),
            )
        })
        .unwrap()
        .unwrap();

    assert_eq!(
        read_yaml(&tmp.path().join("pnpm-workspace.yaml")).unwrap(),
        json!({ "lockfileDir": "foo=bar" }),
    );
}

#[test]
fn set_dot_leading_and_subscripted_keys() {
    for key in [".fetchRetries", r#"["fetch-retries"]"#] {
        let tmp = TempDir::new().unwrap();
        let config_dir = tmp.path().join("global-config");
        std::fs::create_dir_all(&config_dir).unwrap();
        let config = config_with_dir(&config_dir);

        config_set(&config, tmp.path(), flags(true, None, false), key.to_owned(), Some("1".into()))
            .unwrap();

        assert_eq!(
            read_yaml(&config_dir.join("config.yaml")).unwrap(),
            json!({ "fetchRetries": 1 }),
            "key {key}",
        );
    }
}

#[test]
fn set_object_value_with_json_writes_workspace_yaml() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));

    let extensions = json!({
        "@babel/parser": { "peerDependencies": { "@babel/types": "*" } },
        "jest-circus": { "dependencies": { "slash": "3" } },
    });
    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), true),
        "packageExtensions".to_owned(),
        Some(extensions.to_string()),
    )
    .unwrap();

    assert_eq!(
        read_yaml(&tmp.path().join("pnpm-workspace.yaml")).unwrap(),
        json!({ "packageExtensions": extensions }),
    );
}

// --- config set: validation errors -----------------------------------------

#[test]
fn set_rejects_array_index_in_property_path() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    let err = config_set(
        &config,
        tmp.path(),
        flags(true, None, false),
        "catalog[0]".to_owned(),
        Some("19".into()),
    )
    .unwrap_err();
    assert_eq!(err.code().unwrap().to_string(), "ERR_PNPM_CONFIG_SET_DEEP_KEY");
}

#[test]
fn set_refuses_workspace_key_in_global_config() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    let config = config_with_dir(&config_dir);
    let err = config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Global), true),
        "catalog".to_owned(),
        Some(r#"{"react":"19"}"#.into()),
    )
    .unwrap_err();
    assert_eq!(err.code().unwrap().to_string(), "ERR_PNPM_CONFIG_SET_UNSUPPORTED_YAML_CONFIG_KEY");
}

/// A one-time password lasts one invocation, so writing it to either file
/// would produce an entry the loader ignores. Both locations refuse it and
/// point at the channels that do work.
#[test]
fn set_refuses_a_per_invocation_key_in_either_location() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    for location in [ConfigLocation::Global, ConfigLocation::Project] {
        let err = config_set(
            &config,
            tmp.path(),
            flags(false, Some(location), true),
            "otp".to_owned(),
            Some("123456".into()),
        )
        .unwrap_err();
        assert_eq!(
            err.code().unwrap().to_string(),
            "ERR_PNPM_CONFIG_SET_NOT_A_FILE_SETTING",
            "{location:?} must refuse otp",
        );
    }
}

#[test]
fn set_refuses_kebab_workspace_key() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    let err = config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), true),
        "package-extensions".to_owned(),
        Some("{}".into()),
    )
    .unwrap_err();
    assert_eq!(err.code().unwrap().to_string(), "ERR_PNPM_CONFIG_SET_UNSUPPORTED_WORKSPACE_KEY");
}

/// A project's `pnpm-workspace.yaml` carries no machine-level state, so
/// writing one there would leave behind a key pnpm ignores. The documented
/// error names the key, and the file is left as it was.
#[test]
fn set_refuses_a_machine_level_key_in_the_project_manifest() {
    for key in ["stateDir", "pnpm-home-dir", "config-dir", "scope"] {
        let tmp = TempDir::new().unwrap();
        let config = config_with_dir(&tmp.path().join("global-config"));
        std::fs::write(tmp.path().join("pnpm-workspace.yaml"), "storeDir: ~/store\n").unwrap();

        let err = config_set(
            &config,
            tmp.path(),
            flags(false, Some(ConfigLocation::Project), false),
            key.to_owned(),
            Some("/tmp/somewhere".into()),
        )
        .unwrap_err();

        assert_eq!(
            err.code().unwrap().to_string(),
            "ERR_PNPM_CONFIG_SET_NOT_A_PROJECT_SETTING",
            "{key}",
        );
        assert!(
            err.to_string().contains("cannot be set in a project's pnpm-workspace.yaml"),
            "{key}: {err}",
        );
        assert_eq!(
            read_yaml(&tmp.path().join("pnpm-workspace.yaml")),
            Some(json!({ "storeDir": "~/store" })),
            "{key} must not be written",
        );
    }
}

/// Deleting is how a user clears a manifest that already carries a
/// machine-level key, so the write-side refusal must not block it.
#[test]
fn delete_clears_a_machine_level_key_from_the_project_manifest() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    std::fs::write(
        tmp.path().join("pnpm-workspace.yaml"),
        "configDir: /tmp/somewhere\nstoreDir: ~/store\n",
    )
    .unwrap();

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "config-dir".to_owned(),
        None,
    )
    .unwrap();

    assert_eq!(
        read_yaml(&tmp.path().join("pnpm-workspace.yaml")),
        Some(json!({ "storeDir": "~/store" })),
    );
}

/// The write-side refusal of a per-invocation key must not stop a user from
/// clearing one a hand-edited manifest already carries.
#[test]
fn delete_clears_a_per_invocation_key_from_the_project_manifest() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    std::fs::write(tmp.path().join("pnpm-workspace.yaml"), "otp: '123456'\nstoreDir: ~/store\n")
        .unwrap();

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "otp".to_owned(),
        None,
    )
    .unwrap();

    assert_eq!(
        read_yaml(&tmp.path().join("pnpm-workspace.yaml")),
        Some(json!({ "storeDir": "~/store" })),
    );
}

/// The reader refuses a machine-level key under any spelling, so a delete
/// clears the kebab-case spelling a hand-edited manifest may carry too.
#[test]
fn delete_clears_every_spelling_of_a_machine_level_key() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    std::fs::write(
        tmp.path().join("pnpm-workspace.yaml"),
        "state-dir: /tmp/kebab\nstateDir: /tmp/camel\nstoreDir: ~/store\n",
    )
    .unwrap();

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "stateDir".to_owned(),
        None,
    )
    .unwrap();

    assert_eq!(
        read_yaml(&tmp.path().join("pnpm-workspace.yaml")),
        Some(json!({ "storeDir": "~/store" })),
    );
}

// --- config delete ---------------------------------------------------------

#[test]
fn delete_last_yaml_key_removes_file() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "virtual-store-dir".to_owned(),
        Some(".pnpm".into()),
    )
    .unwrap();
    assert!(
        tmp.path()
            .join("pnpm-workspace.yaml")
            .exists(),
    );

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "virtual-store-dir".to_owned(),
        None,
    )
    .unwrap();
    assert!(
        !tmp.path()
            .join("pnpm-workspace.yaml")
            .exists(),
    );
}

#[test]
fn delete_auth_key_set_and_unset() {
    let tmp = TempDir::new().unwrap();
    let config_dir = tmp.path().join("global-config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config = config_with_dir(&config_dir);

    // set, not present → file untouched (no registry key)
    std::fs::write(
        config_dir.join("auth.ini"),
        "@my-company:registry=https://registry.my-company.example.com/\n",
    )
    .unwrap();
    config_set(&config, tmp.path(), flags(true, None, false), "registry".to_owned(), None).unwrap();
    assert_eq!(
        read_ini(&config_dir.join("auth.ini")).get("@my-company:registry").map(String::as_str),
        Some("https://registry.my-company.example.com/"),
    );

    // set present → removed
    std::fs::write(
        config_dir.join("auth.ini"),
        "registry=https://registry.my-company.example.com/\n",
    )
    .unwrap();
    config_set(&config, tmp.path(), flags(true, None, false), "registry".to_owned(), None).unwrap();
    assert!(read_ini(&config_dir.join("auth.ini")).is_empty());
}

#[test]
fn set_unrelated_key_preserves_repeated_ca_and_comments() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    let npmrc_path = tmp.path().join(".npmrc");

    let initial = "# Corporate CA certificates\nca=certificate-A\nca=certificate-B\n\n; Registry config\nregistry=https://registry.npmjs.org/\n";
    std::fs::write(&npmrc_path, initial).unwrap();

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "registry".to_owned(),
        Some("https://registry.example.com/".to_string()),
    )
    .unwrap();

    let text = std::fs::read_to_string(&npmrc_path).unwrap();
    assert!(text.contains("# Corporate CA certificates"));
    assert!(text.contains("; Registry config"));
    assert!(text.contains("ca=certificate-A"));
    assert!(text.contains("ca=certificate-B"));
    assert!(text.contains("registry=https://registry.example.com/"));
    assert!(!text.contains("registry=https://registry.npmjs.org/"));

    let doc = ini::read(&npmrc_path).unwrap();
    assert_eq!(doc.get_all("ca"), vec!["certificate-A", "certificate-B"]);
    assert_eq!(doc.get("registry"), Some("https://registry.example.com/"));
}

#[test]
fn delete_key_preserves_repeated_ca_and_comments() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    let npmrc_path = tmp.path().join(".npmrc");

    let initial = "# Corporate CA certificates\nca=certificate-A\nca=certificate-B\n\n; Registry config\nregistry=https://registry.npmjs.org/\n";
    std::fs::write(&npmrc_path, initial).unwrap();

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "registry".to_owned(),
        None,
    )
    .unwrap();

    let text = std::fs::read_to_string(&npmrc_path).unwrap();
    assert!(text.contains("# Corporate CA certificates"));
    assert!(text.contains("; Registry config"));
    assert!(text.contains("ca=certificate-A"));
    assert!(text.contains("ca=certificate-B"));
    assert!(!text.contains("registry="));

    let doc = ini::read(&npmrc_path).unwrap();
    assert_eq!(doc.get_all("ca"), vec!["certificate-A", "certificate-B"]);
    assert_eq!(doc.get("registry"), None);
}

#[test]
fn delete_repeated_key_removes_all_occurrences_and_preserves_comments() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    let npmrc_path = tmp.path().join(".npmrc");

    let initial = "# Corporate CA certificates\nca=certificate-A\nca=certificate-B\n\nregistry=https://registry.npmjs.org/\n";
    std::fs::write(&npmrc_path, initial).unwrap();

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "ca".to_owned(),
        None,
    )
    .unwrap();

    let text = std::fs::read_to_string(&npmrc_path).unwrap();
    assert!(text.contains("# Corporate CA certificates"));
    assert!(!text.contains("ca="));
    assert!(text.contains("registry=https://registry.npmjs.org/"));

    let doc = ini::read(&npmrc_path).unwrap();
    assert_eq!(doc.get_all("ca"), Vec::<&str>::new());
    assert_eq!(doc.get("registry"), Some("https://registry.npmjs.org/"));
}

#[test]
fn set_ca_array_json_writes_repeated_keys_preserving_comments() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    let npmrc_path = tmp.path().join(".npmrc");

    let initial =
        "# Corporate CA certificates\nca=old-cert\n\nregistry=https://registry.npmjs.org/\n";
    std::fs::write(&npmrc_path, initial).unwrap();

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), true),
        "ca".to_owned(),
        Some(r#"["cert-1", "cert-2"]"#.to_string()),
    )
    .unwrap();

    let text = std::fs::read_to_string(&npmrc_path).unwrap();
    assert!(text.contains("# Corporate CA certificates"));
    assert!(text.contains("ca=cert-1"));
    assert!(text.contains("ca=cert-2"));
    assert!(!text.contains("ca=old-cert"));
    assert!(text.contains("registry=https://registry.npmjs.org/"));

    let doc = ini::read(&npmrc_path).unwrap();
    assert_eq!(doc.get_all("ca"), vec!["cert-1", "cert-2"]);

    let runtime_config = load_isolated_project_config(config, tmp.path());
    assert_eq!(runtime_config.tls.ca, vec!["cert-1", "cert-2"]);
}

#[test]
fn set_ca_array_json_appends_unbracketed_ca_to_file_without_existing_ca() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    let npmrc_path = tmp.path().join(".npmrc");

    let initial = "# Registry config\nregistry=https://registry.npmjs.org/\n";
    std::fs::write(&npmrc_path, initial).unwrap();

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), true),
        "ca".to_owned(),
        Some(r#"["cert-x", "cert-y"]"#.to_string()),
    )
    .unwrap();

    let text = std::fs::read_to_string(&npmrc_path).unwrap();
    assert!(text.contains("# Registry config"));
    assert!(text.contains("ca=cert-x"));
    assert!(text.contains("ca=cert-y"));
    assert!(!text.contains("ca[]="));
    assert!(text.contains("registry=https://registry.npmjs.org/"));

    let doc = ini::read(&npmrc_path).unwrap();
    assert_eq!(doc.get_all("ca"), vec!["cert-x", "cert-y"]);

    let runtime_config = load_isolated_project_config(config, tmp.path());
    assert_eq!(runtime_config.tls.ca, vec!["cert-x", "cert-y"]);
}

#[test]
fn set_ca_replaces_existing_bracketed_ca_lines() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));
    let npmrc_path = tmp.path().join(".npmrc");

    let initial = "# Corporate CA certificates\nca[]=certificate-A\nca[]=certificate-B\n\nregistry=https://registry.npmjs.org/\n";
    std::fs::write(&npmrc_path, initial).unwrap();

    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "ca".to_owned(),
        Some("certificate-C".to_string()),
    )
    .unwrap();

    let text = std::fs::read_to_string(&npmrc_path).unwrap();
    assert!(text.contains("# Corporate CA certificates"));
    assert!(text.contains("ca=certificate-C"));
    assert!(!text.contains("ca[]="));
    assert!(text.contains("registry=https://registry.npmjs.org/"));

    let doc = ini::read(&npmrc_path).unwrap();
    assert_eq!(doc.get_all("ca"), vec!["certificate-C"]);

    let runtime_config = load_isolated_project_config(config, tmp.path());
    assert_eq!(runtime_config.tls.ca, vec!["certificate-C"]);
}

fn load_isolated_project_config(config: Config, dir: &Path) -> Config {
    std::fs::write(dir.join("pnpm-workspace.yaml"), "packages: []\n").unwrap();
    let user_npmrc = dir.join("user.npmrc");
    std::fs::write(&user_npmrc, "").unwrap();
    Config { npmrc_auth_file: Some(user_npmrc), ..config }
        .current::<Host>(dir)
        .expect("load runtime config")
}

#[test]
fn delete_missing_params_errors() {
    // No key → NoParams. Exercised through the param-splitting shape the
    // dispatch uses.
    let (key, value) = (None::<String>, None::<String>);
    let err = super::split_set_params(key, value, "set").unwrap_err();
    assert_eq!(miette::Diagnostic::code(&err).unwrap().to_string(), "ERR_PNPM_CONFIG_NO_PARAMS");
}

// --- config get / list -----------------------------------------------------

fn config_for_get(explicit: &[(&str, Value)], auth: &[(&str, &str)]) -> Config {
    let mut config = Config { config_dir: Some(PathBuf::from("/config")), ..Config::default() };
    for (key, value) in explicit {
        config.explicit_settings.insert((*key).to_string(), value.clone());
    }
    for (key, value) in auth {
        config.raw_auth_config.insert((*key).to_string(), json!(value));
    }
    config
}

#[test]
fn get_scalar_string_and_camel() {
    let config = config_for_get(&[("storeDir", json!("~/store"))], &[]);
    assert_eq!(config_get(&config, flags(true, None, false), "store-dir").unwrap(), "~/store");
    assert_eq!(config_get(&config, flags(true, None, false), "storeDir").unwrap(), "~/store");
}

/// `virtualStoreType` is a `types` key, so `get` answers it from the
/// explicit-settings record instead of falling through to the config record,
/// which does not carry the name.
#[test]
fn get_virtual_store_type() {
    let config = config_for_get(&[("virtualStoreType", json!("global"))], &[]);
    assert_eq!(
        config_get(&config, flags(true, None, false), "virtual-store-type").unwrap(),
        "global",
    );
    assert_eq!(
        config_get(&config, flags(true, None, false), "virtualStoreType").unwrap(),
        "global",
    );
}

#[test]
fn get_boolean_and_array_and_object() {
    let config = config_for_get(
        &[
            ("updateNotifier", json!(true)),
            ("publicHoistPattern", json!(["*eslint*", "*prettier*"])),
            ("packageExtensions", json!({ "a": { "dependencies": { "b": "1" } } })),
        ],
        &[],
    );
    assert_eq!(config_get(&config, flags(true, None, false), "update-notifier").unwrap(), "true");
    assert_eq!(
        serde_json::from_str::<Value>(
            &config_get(&config, flags(true, None, false), "public-hoist-pattern").unwrap()
        )
        .unwrap(),
        json!(["*eslint*", "*prettier*"]),
    );
    assert_eq!(
        serde_json::from_str::<Value>(
            &config_get(&config, flags(true, None, false), "package-extensions").unwrap()
        )
        .unwrap(),
        json!({ "a": { "dependencies": { "b": "1" } } }),
    );
}

#[test]
fn get_unknown_key_is_undefined() {
    let config = config_for_get(&[], &[]);
    assert_eq!(
        config_get(&config, flags(true, None, false), "no-such-setting").unwrap(),
        "undefined",
    );
    // prototype-chain names must not resolve
    for key in ["constructor", "__proto__", "hasOwnProperty"] {
        assert_eq!(
            config_get(&config, flags(true, None, false), key).unwrap(),
            "undefined",
            "{key}",
        );
    }
}

#[test]
fn get_ca_prints_every_configured_ca() {
    let mut config = config_for_get(&[], &[]);
    config.raw_auth_config.insert("ca".to_string(), json!(["first-ca", "second-ca"]));
    assert_eq!(
        serde_json::from_str::<Value>(
            &config_get(&config, flags(false, None, false), "ca").unwrap()
        )
        .unwrap(),
        json!(["first-ca", "second-ca"]),
    );
}

#[test]
fn get_scoped_registry_from_auth_and_merged() {
    let from_auth =
        config_for_get(&[], &[("@scope:registry", "https://custom-registry.example.com/")]);
    assert_eq!(
        config_get(&from_auth, flags(false, None, false), "@scope:registry").unwrap(),
        "https://custom-registry.example.com/",
    );

    // merged `registries` block wins over the raw .npmrc value (pnpm/pnpm#11492)
    let mut merged = config_for_get(&[], &[("@scope:registry", "https://from-npmrc.example.com/")]);
    merged.registries_by_scope.insert(
        "@scope".to_string(),
        "https://from-workspace-yaml.example.com/".to_string(),
    );
    assert_eq!(
        config_get(&merged, flags(false, None, false), "@scope:registry").unwrap(),
        "https://from-workspace-yaml.example.com/",
    );

    let absent = config_for_get(&[], &[]);
    assert_eq!(
        config_get(&absent, flags(false, None, false), "@scope:registry").unwrap(),
        "undefined",
    );
}

/// A registry's `networkConcurrency` is part of the resolved `registries` view.
#[test]
fn list_shows_a_registry_network_concurrency() {
    let mut config = config_for_get(&[], &[]);
    config.network_concurrency_by_registry.insert(
        "https://npm.corp.example/".to_string(),
        std::num::NonZeroUsize::new(4).unwrap(),
    );
    let listed: Value = serde_json::from_str(&config_list(&config)).unwrap();
    assert_eq!(
        listed["registries"]["https://npm.corp.example/"],
        json!({ "networkConcurrency": 4 }),
    );
}

/// `registry` and `@jsr:registry` answer the merged routes (the built-in
/// defaults when nothing routes them elsewhere) rather than `undefined`.
#[test]
fn get_registry_and_jsr_answer_the_merged_routes() {
    let config = config_for_get(&[], &[]);
    assert_eq!(
        config_get(&config, flags(false, None, false), "registry").unwrap(),
        "https://registry.npmjs.org/",
    );
    assert_eq!(
        config_get(&config, flags(false, None, false), "@jsr:registry").unwrap(),
        "https://npm.jsr.io/",
    );

    let listed: Value = serde_json::from_str(&config_list(&config)).unwrap();
    assert_eq!(listed["registry"], json!("https://registry.npmjs.org/"));
    assert_eq!(listed["@jsr:registry"], json!("https://npm.jsr.io/"));

    // The resolved default (wherever it was routed from) wins over a raw
    // `.npmrc` row, so `get` and `list` cannot contradict the `registries`
    // view.
    let mut routed = config_for_get(&[], &[("registry", "https://from-npmrc.example.com/")]);
    routed.registry = "https://from-workspace-yaml.example.com/".to_string();
    assert_eq!(
        config_get(&routed, flags(false, None, false), "registry").unwrap(),
        "https://from-workspace-yaml.example.com/",
    );
    let listed: Value = serde_json::from_str(&config_list(&routed)).unwrap();
    assert_eq!(listed["registry"], json!("https://from-workspace-yaml.example.com/"));
}

#[test]
fn get_registries_returns_resolved_declarations() {
    let mut config = config_for_get(&[], &[]);
    config.registry = "https://registry.example.com/".to_string();
    config.registries_by_scope.insert("@corp".to_string(), "https://work.example.com/".to_string());
    config.registries_by_prefix.insert("work".to_string(), "https://work.example.com/".to_string());
    config.registry_options_by_url.insert(
        "https://work.example.com/".to_string(),
        pnpm_lockfile::RegistryOptions {
            server_type: Some(pnpm_lockfile::RegistryServerType::Artifactory),
            ..Default::default()
        },
    );
    assert_eq!(
        serde_json::from_str::<Value>(
            &config_get(&config, flags(false, None, false), "registries").unwrap()
        )
        .unwrap(),
        json!({
            "https://npm.jsr.io/": { "scopes": ["@jsr"] },
            "https://npm.pkg.github.com/": { "prefix": "gh" },
            "https://registry.example.com/": { "scopes": ["@"] },
            "https://registry.npmjs.org/": { "prefix": "npmjs" },
            "https://work.example.com/": {
                "serverType": "artifactory",
                "scopes": ["@corp"],
                "prefix": "work",
            },
        }),
    );

    // The npm-compat rows agree with the resolved view.
    let listed: Value = serde_json::from_str(&config_list(&config)).unwrap();
    assert_eq!(listed["registry"], json!("https://registry.example.com/"));
    assert_eq!(listed["@corp:registry"], json!("https://work.example.com/"));
}

/// The record shows the resolved registries view in place of the raw
/// `registries` value a source set.
#[test]
fn list_rejoins_registry_lookups_under_registries() {
    let mut config = config_for_get(
        &[("registries", json!({ "default": "https://registry.example.com/" }))],
        &[],
    );
    config.registry = "https://registry.example.com/".to_string();
    config.registries_by_prefix.insert("work".to_string(), "https://work.example.com/".to_string());
    let listed: Value = serde_json::from_str(&config_list(&config)).unwrap();
    assert_eq!(
        listed["registries"],
        json!({
            "https://npm.jsr.io/": { "scopes": ["@jsr"] },
            "https://npm.pkg.github.com/": { "prefix": "gh" },
            "https://registry.example.com/": { "scopes": ["@"] },
            "https://registry.npmjs.org/": { "prefix": "npmjs" },
            "https://work.example.com/": { "prefix": "work" },
        }),
    );
}

#[test]
fn get_update_and_audit_return_resolved_settings() {
    let mut config = config_for_get(
        &[
            ("update", json!({ "ignoreDeps": ["webpack"], "changeset": true })),
            ("audit", json!({ "level": "high", "ignore": ["GHSA-xxxx-yyyy-zzzz"] })),
        ],
        &[],
    );
    config.update_config.ignore_dependencies = Some(vec!["webpack".to_string()]);
    config.update_config.changeset = Some(true);
    config.audit_level = Some(pnpm_config::AuditLevel::High);
    config.audit_config.ignore_ghsas = vec!["GHSA-xxxx-yyyy-zzzz".to_string()];

    assert_eq!(
        serde_json::from_str::<Value>(
            &config_get(&config, flags(false, None, false), "update").unwrap()
        )
        .unwrap(),
        json!({ "ignoreDeps": ["webpack"], "changeset": true }),
    );
    assert_eq!(
        serde_json::from_str::<Value>(
            &config_get(&config, flags(false, None, false), "audit").unwrap()
        )
        .unwrap(),
        json!({ "level": "high", "ignore": ["GHSA-xxxx-yyyy-zzzz"] }),
    );
}

#[test]
fn list_merges_the_default_catalog_into_catalogs() {
    let config = config_for_get(
        &[
            ("packages", json!(["."])),
            ("catalog", json!({ "react": "^19.0.0" })),
            ("catalogs", json!({ "react17": { "react": "^17.0.0" } })),
        ],
        &[],
    );
    let listed: Value = serde_json::from_str(&config_list(&config)).unwrap();
    assert_eq!(listed["packages"], json!(["."]));
    assert_eq!(listed["catalog"], json!({ "react": "^19.0.0" }));
    assert_eq!(
        listed["catalogs"],
        json!({
            "default": { "react": "^19.0.0" },
            "react17": { "react": "^17.0.0" },
        }),
    );
}

/// The resolved `catalogs` view answers whichever spelling declared a
/// catalog: the singular `catalog` block alone still shows up as `default`.
#[test]
fn catalogs_resolve_from_the_singular_catalog_alone() {
    let config = config_for_get(&[("catalog", json!({ "react": "^19.0.0" }))], &[]);
    assert_eq!(
        serde_json::from_str::<Value>(
            &config_get(&config, flags(false, None, false), "catalogs").unwrap()
        )
        .unwrap(),
        json!({ "default": { "react": "^19.0.0" } }),
    );

    let empty = config_for_get(&[], &[]);
    assert_eq!(config_get(&empty, flags(false, None, false), "catalogs").unwrap(), "undefined");
}

#[test]
fn get_globalconfig_path() {
    let config = config_for_get(&[], &[]);
    assert_eq!(
        config_get(&config, flags(true, None, false), "globalconfig").unwrap(),
        Path::new("/config").join("config.yaml").to_string_lossy(),
    );
}

#[test]
fn get_property_path_into_object() {
    let config = config_for_get(
        &[
            ("trustPolicyExclude", json!(["foo", "bar"])),
            (
                "packageExtensions",
                json!({ "@babel/parser": { "peerDependencies": { "@babel/types": "*" } } }),
            ),
        ],
        &[],
    );
    assert_eq!(
        config_get(&config, flags(false, None, false), "trustPolicyExclude[0]").unwrap(),
        "foo",
    );
    assert_eq!(
        config_get(
            &config,
            flags(false, None, false),
            r#"packageExtensions["@babel/parser"].peerDependencies["@babel/types"]"#
        )
        .unwrap(),
        "*",
    );
    assert_eq!(
        serde_json::from_str::<Value>(
            &config_get(&config, flags(false, None, false), "package-extensions").unwrap()
        )
        .unwrap(),
        json!({ "@babel/parser": { "peerDependencies": { "@babel/types": "*" } } }),
    );
}

#[test]
fn list_includes_settings_and_censors_protected() {
    let config = config_for_get(
        &[("storeDir", json!("~/store")), ("fetchRetries", json!(2))],
        &[
            ("username", "general-username"),
            ("@my-org:registry", "https://my-org.example.com/registry"),
            ("//my-org.example.com:username", "my-username-in-my-org"),
        ],
    );
    let listed: Value = serde_json::from_str(&config_list(&config)).unwrap();
    assert_eq!(listed["storeDir"], json!("~/store"));
    assert_eq!(listed["fetchRetries"], json!(2));
    assert_eq!(listed["@my-org:registry"], json!("https://my-org.example.com/registry"));
    assert_eq!(listed["username"], json!("(protected)"));
    assert_eq!(listed["//my-org.example.com:username"], json!("(protected)"));

    // `get` with no key equals `list`.
    let got = config_get(&config, flags(false, None, false), "").unwrap();
    // empty key is a property path → whole record
    let got_value: Value = serde_json::from_str(&got).unwrap();
    assert_eq!(got_value["storeDir"], json!("~/store"));
}

// --- security hardening for the INI write path -----------------------------

#[test]
fn set_ini_value_with_control_char_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let config = config_with_dir(&tmp.path().join("global-config"));

    let err = config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "//registry.example.com/:_authToken".to_owned(),
        Some("token\ninjected=evil".to_string()),
    )
    .unwrap_err();

    assert_eq!(
        err.code().unwrap().to_string(),
        "ERR_PNPM_CLI_CONFIG_SET_INVALID_CONTROL_CHARACTER",
    );
    // The file must not have been written.
    assert!(!tmp.path().join(".npmrc").exists());
}

#[cfg(unix)]
#[test]
fn set_preserves_existing_npmrc_mode() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = TempDir::new().unwrap();
    let npmrc = tmp.path().join(".npmrc");
    std::fs::write(&npmrc, "@local:registry=https://localhost/\n").unwrap();
    std::fs::set_permissions(&npmrc, std::fs::Permissions::from_mode(0o644)).unwrap();

    let config = config_with_dir(&tmp.path().join("global-config"));
    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "registry".to_owned(),
        Some("https://example.com/".to_string()),
    )
    .unwrap();

    let mode = std::fs::metadata(&npmrc)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o644, "existing .npmrc mode must be preserved, got {mode:o}");
}

#[cfg(unix)]
#[test]
fn set_does_not_follow_symlinked_npmrc_mode() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = TempDir::new().unwrap();
    // A repo-controlled symlinked `.npmrc` pointing at a permissive (0644) file.
    let target = tmp.path().join("target-npmrc");
    std::fs::write(&target, "@local:registry=https://localhost/\n").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
    let npmrc = tmp.path().join(".npmrc");
    std::os::unix::fs::symlink(&target, &npmrc).unwrap();

    let config = config_with_dir(&tmp.path().join("global-config"));
    config_set(
        &config,
        tmp.path(),
        flags(false, Some(ConfigLocation::Project), false),
        "//registry.example.com/:_authToken".to_owned(),
        Some("secret-token".to_string()),
    )
    .unwrap();

    // The rename replaced the symlink with a fresh regular file that must keep
    // the conservative 0600 default, not the link target's 0644.
    let meta = std::fs::symlink_metadata(&npmrc).unwrap();
    assert!(!meta.file_type().is_symlink(), "symlink should be replaced by a regular file");
    let mode = meta.permissions().mode() & 0o777;
    assert_eq!(
        mode, 0o600,
        "credentials written through a symlinked .npmrc must stay 0600, got {mode:o}",
    );
}

#[test]
fn global_flag_and_global_location_are_the_same_scope() {
    assert!(flags(true, None, false).is_global());
    assert!(flags(false, Some(ConfigLocation::Global), false).is_global());
    assert!(flags(true, Some(ConfigLocation::Global), false).is_global());
    assert!(!flags(true, Some(ConfigLocation::Project), false).is_global());
    assert!(!flags(false, None, false).is_global());
}

mod nested;
mod scope_routing;
