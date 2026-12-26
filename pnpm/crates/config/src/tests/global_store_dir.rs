use super::write_file;
use crate::{
    Config,
    EnvVar,
    EnvVarOs,
    GetCurrentDir,
    GetHomeDir,
    LinkProbe,
    LoadWorkspaceYamlError,
    SettingsRead,
};
use pnpm_store_dir::StoreDir;
use pretty_assertions::assert_eq;
use std::{
    ffi::OsString,
    io,
    path::{
        Path,
        PathBuf,
    },
};
use tempfile::tempdir;

fake_env!();

/// Load the configuration of an empty project with `global_yaml` as the
/// global `config.yaml`.
fn load_with_global_yaml(
    global_yaml: &str,
    settings_read: SettingsRead,
) -> Result<Config, LoadWorkspaceYamlError> {
    let config_dir = tempdir().expect("config tempdir");
    write_file(&config_dir.path().join("config.yaml"), global_yaml);
    let project = tempdir().expect("project tempdir");
    Config { config_dir: Some(config_dir.path().to_path_buf()), settings_read, ..Config::default() }
        .current::<FakeEnv>(project.path())
}

#[test]
fn relative_global_store_dir_fails_the_load() {
    set_fake_env(&[]);

    let error = load_with_global_yaml("storeDir: ../store\n", SettingsRead::All).unwrap_err();

    assert!(
        matches!(
            &error,
            LoadWorkspaceYamlError::RelativeGlobalStoreDir { path, store_dir }
                if path.ends_with("config.yaml") && store_dir == "../store"
        ),
        "unexpected error: {error:?}",
    );
}

#[test]
fn global_store_dir_made_absolute_by_an_env_placeholder_is_accepted() {
    let store_root = tempdir().expect("store tempdir");
    let store_root = store_root
        .path()
        .to_str()
        .expect("UTF-8 path");
    set_fake_env(&[("PNPM_TEST_STORE_ROOT", store_root)]);

    let config =
        load_with_global_yaml("storeDir: ${PNPM_TEST_STORE_ROOT}/store\n", SettingsRead::All)
            .expect("load config");

    assert_eq!(config.store_dir, StoreDir::from(Path::new(store_root).join("store")));
}

#[test]
fn readable_load_leaves_out_a_relative_global_store_dir() {
    set_fake_env(&[]);

    let store_dir = |global_yaml| {
        load_with_global_yaml(global_yaml, SettingsRead::Readable).expect("load config").store_dir
    };

    assert_eq!(store_dir("storeDir: ../store\n"), store_dir("cacheDir: /cache\n"));
}

#[test]
fn global_home_store_dir_without_a_home_directory_fails_the_load() {
    set_fake_env(&[]);

    let error = load_with_global_yaml("storeDir: ~/store\n", SettingsRead::All).unwrap_err();

    assert!(
        matches!(&error, LoadWorkspaceYamlError::RelativeGlobalStoreDir { .. }),
        "unexpected error: {error:?}",
    );
}

#[test]
fn writable_global_store_dir_forms() {
    use crate::is_writable_global_store_dir;

    assert!(is_writable_global_store_dir("~/store"));
    assert!(is_writable_global_store_dir(r"~\store"));
    assert!(is_writable_global_store_dir("${PNPM_STORE_ROOT}/store"));
    assert!(!is_writable_global_store_dir("store"));
    assert!(!is_writable_global_store_dir("../store"));
    assert!(!is_writable_global_store_dir(""));
    assert!(!is_writable_global_store_dir("~"));
    if cfg!(windows) {
        assert!(is_writable_global_store_dir(r"C:\store"));
        assert!(!is_writable_global_store_dir(r"\store"));
    } else {
        assert!(is_writable_global_store_dir("/store"));
    }
}
