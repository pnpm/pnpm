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
        last_write,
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
    const PRIOR: &str = "//registry.npmjs.org/:_authToken=old\n";
    set_ini_read(Box::new(|path| {
        if path.starts_with("/mock/cargo") {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no legacy credentials file"));
        }
        if path.ends_with("auth.ini") {
            // The rollback re-reads the file, so a read must see what the
            // login has written so far.
            let current = last_write(&login_writes(), "auth.ini").unwrap_or(PRIOR).to_owned();
            return Ok(current);
        }
        Ok(String::new())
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
    assert_eq!(restored.1, PRIOR);
}

#[test]
fn a_failed_cargo_write_after_pnpm_persistence_removes_an_absent_auth_ini() {
    web_auth_fake!(FakeHost, RecordingReporter);
    login_fake!(FakeHost, set_ini_read, fail_writes_to, login_writes);
    reset();
    reset_login();
    set_ini_read(Box::new(|path| {
        if path.starts_with("/mock/cargo") {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no legacy credentials file"));
        }
        if path.ends_with("auth.ini") {
            return match last_write(&login_writes(), "auth.ini") {
                Some(text) => Ok(text.to_owned()),
                None => Err(io::Error::new(io::ErrorKind::NotFound, "absent before login")),
            };
        }
        Ok(String::new())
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

/// An `auth.ini` that existed before the login but was empty is restored to
/// empty: the file holds only this login's token after a failed Cargo write,
/// and rewriting it to empty keeps the failed login from leaving a token
/// behind.
#[test]
fn an_empty_prior_auth_ini_is_restored_to_empty() {
    web_auth_fake!(FakeHost, RecordingReporter);
    login_fake!(FakeHost, set_ini_read, fail_writes_to, login_writes);
    reset();
    reset_login();
    set_ini_read(Box::new(|path| {
        if path.starts_with("/mock/cargo") {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no legacy credentials file"));
        }
        if path.ends_with("auth.ini") {
            return Ok(last_write(&login_writes(), "auth.ini").unwrap_or("").to_owned());
        }
        Ok(String::new())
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
        auth_ini_writes.last().map(|(_, text)| text.as_str()),
        Some(""),
        "the rollback must empty the file the login filled: {auth_ini_writes:?}",
    );
}

/// A command that saves `auth.ini` between the login and the failed Cargo
/// write keeps its contents: the rollback restores only this login's entry,
/// leaving everything the concurrent command saved in place.
#[test]
fn a_concurrent_write_between_login_and_rollback_is_not_erased() {
    web_auth_fake!(FakeHost, RecordingReporter);
    login_fake!(FakeHost, set_ini_read, fail_writes_to, login_writes);
    reset();
    reset_login();
    const PRIOR: &str = "//registry.npmjs.org/:_authToken=old\n";
    const SAVED_BY_ANOTHER_COMMAND: &str = "//registry.npmjs.org/:registry-config=theirs\n";
    let auth_ini_reads = Cell::new(0);
    set_ini_read(Box::new(move |path| {
        if path.starts_with("/mock/cargo") {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no legacy credentials file"));
        }
        if !path.ends_with("auth.ini") {
            return Ok(String::new());
        }
        // The first two reads see the pre-login file; from the third on, the
        // file is the one a concurrent command has since saved.
        let read = auth_ini_reads.get();
        auth_ini_reads.set(read + 1);
        match read {
            0 | 1 => Ok(PRIOR.to_owned()),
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
        auth_ini_writes.last().map(|(_, text)| text.as_str()),
        Some(
            "//registry.npmjs.org/:registry-config=theirs\n//registry.npmjs.org/:_authToken=old\n"
        ),
        "the rollback must keep the concurrent save and restore only the token: {auth_ini_writes:?}",
    );
}

/// A token a concurrent login writes between this login's snapshot and its
/// edit read survives the rollback: the snapshot predates the write, but the
/// rollback restores only the entry this login wrote.
#[test]
fn a_token_a_concurrent_login_wrote_before_the_edit_survives_the_rollback() {
    web_auth_fake!(FakeHost, RecordingReporter);
    login_fake!(FakeHost, set_ini_read, fail_writes_to, login_writes);
    reset();
    reset_login();
    const PRIOR: &str = "//registry.npmjs.org/:_authToken=old\n";
    const AFTER_THE_OTHER_LOGIN: &str =
        "//registry.npmjs.org/:_authToken=old\n//registry.another.com/:_authToken=theirs\n";
    let auth_ini_reads = Cell::new(0);
    set_ini_read(Box::new(move |path| {
        if path.starts_with("/mock/cargo") {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no legacy credentials file"));
        }
        if !path.ends_with("auth.ini") {
            return Ok(String::new());
        }
        // The first read snapshots the pre-login file; by the second, the
        // concurrent login has saved its own token; later reads see what this
        // login wrote on top of it.
        let read = auth_ini_reads.get();
        auth_ini_reads.set(read + 1);
        match read {
            0 => Ok(PRIOR.to_owned()),
            1 => Ok(AFTER_THE_OTHER_LOGIN.to_owned()),
            _ => {
                let current = last_write(&login_writes(), "auth.ini")
                    .unwrap_or(AFTER_THE_OTHER_LOGIN)
                    .to_owned();
                Ok(current)
            }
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
        auth_ini_writes.last().map(|(_, text)| text.as_str()),
        Some("//registry.npmjs.org/:_authToken=old\n//registry.another.com/:_authToken=theirs\n"),
        "the rollback must keep the concurrent login's token: {auth_ini_writes:?}",
    );
}

/// A scoped login that fails its Cargo write rolls only its own `registries`
/// route back: a key a concurrent command saved into `config.yaml` in the
/// meantime stays.
#[test]
fn a_concurrent_config_yaml_key_survives_the_rollback() {
    web_auth_fake!(FakeHost, RecordingReporter);
    login_fake!(FakeHost, set_ini_read, fail_writes_to, login_writes);
    reset();
    reset_login();
    const PRIOR: &str = "cache-dir: /cache\n";
    let config_reads = Cell::new(0);
    set_ini_read(Box::new(move |path| {
        if path.starts_with("/mock/cargo") {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no legacy credentials file"));
        }
        if path.ends_with("auth.ini") {
            return Ok(last_write(&login_writes(), "auth.ini").unwrap_or_default().to_owned());
        }
        if !path.ends_with("config.yaml") {
            return Ok(String::new());
        }
        // The first two reads see the pre-login file; the rollback read sees
        // the login's write plus what a concurrent command has since saved.
        let read = config_reads.get();
        config_reads.set(read + 1);
        if read < 2 {
            return Ok(PRIOR.to_owned());
        }
        let mut saved = last_write(&login_writes(), "config.yaml")
            .expect("the login wrote config.yaml")
            .to_owned();
        saved.push_str("new-key: theirs\n");
        Ok(saved)
    }));
    fail_writes_to("credentials.toml");

    let config_dir = Path::new("/mock/config");
    let cargo_home = Path::new("/mock/cargo");
    let mut options = opts("https://registry.npmjs.org/", config_dir);
    options.scope = Some("@acme");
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
        .rev()
        .find(|(path, _)| path.ends_with("config.yaml"))
        .map(|(_, text)| text.as_str())
        .expect("the rollback rewrote config.yaml");
    let document: serde_json::Value =
        serde_saphyr::from_str(restored).expect("the rollback writes valid YAML");
    assert_eq!(
        document,
        serde_json::json!({ "cache-dir": "/cache", "new-key": "theirs" }),
        "the rollback must drop only the login's route: {restored}",
    );
}

/// A token a concurrent login writes for the same registry after this login's
/// write survives the rollback: the rollback sees a token that is not the one
/// this login wrote, and leaves the file alone.
#[test]
fn a_concurrent_login_token_for_the_same_registry_survives_the_rollback() {
    web_auth_fake!(FakeHost, RecordingReporter);
    login_fake!(FakeHost, set_ini_read, fail_writes_to, login_writes);
    reset();
    reset_login();
    const PRIOR: &str = "//registry.npmjs.org/:_authToken=old\n";
    const WRITTEN_BY_THE_OTHER_LOGIN: &str = "//registry.npmjs.org/:_authToken=newer\n";
    let auth_ini_reads = Cell::new(0);
    set_ini_read(Box::new(move |path| {
        if path.starts_with("/mock/cargo") {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no legacy credentials file"));
        }
        if !path.ends_with("auth.ini") {
            return Ok(String::new());
        }
        // The first read snapshots the pre-login file; by the second, the
        // concurrent login has replaced the token with its own; later reads
        // see it again, the concurrent login having written over this login's
        // write too.
        let read = auth_ini_reads.get();
        auth_ini_reads.set(read + 1);
        match read {
            0 => Ok(PRIOR.to_owned()),
            _ => Ok(WRITTEN_BY_THE_OTHER_LOGIN.to_owned()),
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
        auth_ini_writes.len(),
        1,
        "the rollback must not rewrite the file the concurrent login owns: {auth_ini_writes:?}",
    );
    assert_eq!(
        auth_ini_writes.last().map(|(_, text)| text.as_str()),
        Some("//registry.npmjs.org/:_authToken=tok\n"),
        "the only write must be the login's own: {auth_ini_writes:?}",
    );
}

/// A concurrent login's token that landed between this login's snapshot and
/// its edit read survives the failed Cargo write: the rollback restores the
/// edit read's contents, not the older snapshot's.
#[test]
fn a_concurrent_login_write_before_the_edit_read_survives_the_rollback() {
    web_auth_fake!(FakeHost, RecordingReporter);
    login_fake!(FakeHost, set_ini_read, fail_writes_to, login_writes);
    reset();
    reset_login();
    const AFTER_THE_OTHER_LOGIN: &str = "//registry.npmjs.org/:_authToken=newer\n";
    let auth_ini_reads = Cell::new(0);
    set_ini_read(Box::new(move |path| {
        if path.starts_with("/mock/cargo") {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no legacy credentials file"));
        }
        if !path.ends_with("auth.ini") {
            return Ok(String::new());
        }
        // The first read is this login's edit read, and the concurrent login
        // has already saved its token. Later reads see what this login wrote
        // on top of it.
        let read = auth_ini_reads.get();
        auth_ini_reads.set(read + 1);
        match read {
            0 => Ok(AFTER_THE_OTHER_LOGIN.to_owned()),
            _ => Ok(last_write(&login_writes(), "auth.ini")
                .unwrap_or(AFTER_THE_OTHER_LOGIN)
                .to_owned()),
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
    assert_eq!(
        last_write(
            &login_writes()
                .into_iter()
                .filter(|(path, _)| path.ends_with("auth.ini"))
                .collect(),
            "auth.ini"
        ),
        Some("//registry.npmjs.org/:_authToken=newer\n"),
        "the rollback must restore the edit read's token, not the older snapshot's",
    );
}
