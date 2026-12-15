use std::{
    cell::{
        Cell,
        RefCell,
    },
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

/// A command that saves `auth.ini` between the login and the failed Cargo
/// write keeps its contents: the rollback restores the pre-login file only
/// while it still holds what this login wrote.
#[test]
fn a_concurrent_write_between_login_and_rollback_is_not_erased() {
    web_auth_fake!(FakeHost, RecordingReporter);
    login_fake!(FakeHost, set_ini_read, fail_writes_to, login_writes);
    reset();
    reset_login();
    const LOGGED_IN: &str = "//registry.npmjs.org/:_authToken=tok\n";
    const SAVED_BY_ANOTHER_COMMAND: &str = "//registry.npmjs.org/:registry-config=theirs\n";
    let auth_ini_reads = Cell::new(0);
    set_ini_read(Box::new(move |path| {
        if path.starts_with("/mock/cargo") {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no legacy credentials file"));
        }
        if !path.ends_with("auth.ini") {
            return Ok(String::new());
        }
        // The first two reads snapshot the pre-login file and feed the edit;
        // the third is the login's own applied state, the rest see the file
        // a concurrent command has since saved.
        let read = auth_ini_reads.get();
        auth_ini_reads.set(read + 1);
        match read {
            0 | 1 => Ok("//registry.npmjs.org/:_authToken=old\n".to_owned()),
            2 => Ok(LOGGED_IN.to_owned()),
            _ => Ok(SAVED_BY_ANOTHER_COMMAND.to_owned()),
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
    let auth_ini_writes: Vec<_> = login_writes()
        .into_iter()
        .filter(|(path, _)| path.ends_with("auth.ini"))
        .collect();
    assert_eq!(
        auth_ini_writes.as_slice(),
        [(config_dir.join("auth.ini"), LOGGED_IN.to_owned())].as_slice(),
        "the rollback must not overwrite the concurrent write: {auth_ini_writes:?}",
    );
}
