use std::{
    cell::RefCell,
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Mutex,
};

use pnpm_config::GLOBAL_CONFIG_YAML_FILENAME;
use pnpm_network_web_auth_testing::web_auth_fake;

use super::{
    CargoLogin,
    Host,
    LoginError,
    persist_login,
    support::{
        PromptScript,
        ReadScript,
        login_fake,
        opts,
    },
};

/// A `credentials.toml` that cannot be read (here: it is a directory) fails
/// the Cargo step at the read, before any write, and the rollback removes the
/// `auth.ini` login created.
#[test]
fn an_unreadable_cargo_credentials_file_removes_an_auth_ini_that_did_not_exist_before() {
    let dir = tempfile::TempDir::new().unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir(&config_dir).unwrap();
    let cargo_home = dir.path().join("cargo");
    std::fs::create_dir(&cargo_home).unwrap();
    std::fs::create_dir(cargo_home.join("credentials.toml")).unwrap();
    let mut options = opts("https://registry.npmjs.org/", &config_dir);
    options.cargo = Some(CargoLogin { registry: "crates-io", home: &cargo_home });

    let error = persist_login::<Host>(&options, "https://registry.npmjs.org/", "tok").unwrap_err();
    assert!(
        matches!(error, LoginError::ReadCargoCredentials { .. }),
        "the directory fixture fails the read, not the write: {error:?}",
    );
    assert!(!config_dir.join("auth.ini").exists());
    assert!(!config_dir.join(GLOBAL_CONFIG_YAML_FILENAME).exists());
}

/// The same read failure with a pre-existing `auth.ini` restores its contents.
#[test]
fn an_unreadable_cargo_credentials_file_restores_the_prior_auth_ini_contents() {
    let dir = tempfile::TempDir::new().unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir(&config_dir).unwrap();
    std::fs::write(config_dir.join("auth.ini"), "//registry.npmjs.org/:_authToken=old\n").unwrap();
    let cargo_home = dir.path().join("cargo");
    std::fs::create_dir(&cargo_home).unwrap();
    std::fs::create_dir(cargo_home.join("credentials.toml")).unwrap();
    let mut options = opts("https://registry.npmjs.org/", &config_dir);
    options.cargo = Some(CargoLogin { registry: "crates-io", home: &cargo_home });

    let error = persist_login::<Host>(&options, "https://registry.npmjs.org/", "tok").unwrap_err();
    assert!(matches!(error, LoginError::ReadCargoCredentials { .. }), "got {error:?}");
    assert_eq!(
        std::fs::read_to_string(config_dir.join("auth.ini")).unwrap(),
        "//registry.npmjs.org/:_authToken=old\n",
    );
}

#[test]
fn a_failed_cargo_write_after_pnpm_persistence_restores_the_prior_auth_ini() {
    web_auth_fake!(FakeHost, RecordingReporter);
    login_fake!(FakeHost, set_ini_read, fail_writes_to, login_writes);
    reset();
    reset_login();
    set_ini_read(Box::new(|path| {
        if path.ends_with("auth.ini") {
            Ok("//registry.npmjs.org/:_authToken=old\n".to_owned())
        } else if path.starts_with("/mock/cargo") {
            Err(io::Error::new(io::ErrorKind::NotFound, "no legacy credentials file"))
        } else {
            Ok(String::new())
        }
    }));
    fail_writes_to("credentials.toml");

    let config_dir = Path::new("/mock/config");
    let cargo_home = Path::new("/mock/cargo");
    let mut options = opts("https://registry.npmjs.org/", config_dir);
    options.cargo = Some(CargoLogin { registry: "crates-io", home: cargo_home });

    let error =
        persist_login::<FakeHost>(&options, "https://registry.npmjs.org/", "tok").unwrap_err();
    assert!(
        matches!(error, LoginError::WriteCargoCredentials { .. }),
        "the write failure must surface, not a read error: {error:?}",
    );
    let writes = login_writes();
    let restored = writes
        .iter()
        .rfind(|(path, _)| path.ends_with("auth.ini"))
        .expect("the rollback restored auth.ini");
    assert_eq!(restored.1, "//registry.npmjs.org/:_authToken=old\n");
}

#[test]
fn a_failed_cargo_write_after_pnpm_persistence_removes_an_absent_auth_ini() {
    web_auth_fake!(FakeHost, RecordingReporter);
    login_fake!(FakeHost, set_ini_read, fail_writes_to, login_writes);
    reset();
    reset_login();
    set_ini_read(Box::new(|path| {
        if path.ends_with("auth.ini") || path.starts_with("/mock/cargo") {
            Err(io::Error::new(io::ErrorKind::NotFound, "absent before login"))
        } else {
            Ok(String::new())
        }
    }));
    fail_writes_to("credentials.toml");

    let config_dir = Path::new("/mock/config");
    let cargo_home = Path::new("/mock/cargo");
    let mut options = opts("https://registry.npmjs.org/", config_dir);
    options.cargo = Some(CargoLogin { registry: "crates-io", home: cargo_home });

    let error =
        persist_login::<FakeHost>(&options, "https://registry.npmjs.org/", "tok").unwrap_err();
    assert!(matches!(error, LoginError::WriteCargoCredentials { .. }), "got {error:?}");
    assert!(
        !login_writes()
            .iter()
            .any(|(path, _)| path.ends_with("auth.ini")),
        "the rollback removed the created auth.ini: {:?}",
        login_writes(),
    );
}
