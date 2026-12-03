use super::{
    install_rustup,
    rustup_bin_dir,
    rustup_home,
};
use crate::{
    RustToolchainError,
    host::host_triple,
};
use pnpm_config::{
    Config,
    Tool,
    ToolSettings,
};
use pnpm_network::ThrottledClient;
use pnpm_reporter::SilentReporter;
use sha2::{
    Digest,
    Sha256,
};
use std::{
    env::consts::EXE_SUFFIX,
    fs,
};

const EXECUTABLE: &[u8] = b"rustup";

fn config(store: &std::path::Path, mirror: &str) -> Config {
    let mut config = Config::new();
    config.store_dir = pnpm_store_dir::StoreDir::from(store.to_path_buf());
    config.fetch_retries = 0;
    config.tools.insert(
        Tool::Rust,
        ToolSettings { mirror: Some(mirror.to_string()), ..ToolSettings::default() },
    );
    config
}

/// Serve rustup `version` with `checksum` beside it.
async fn serve(server: &mut mockito::ServerGuard, version: &str, checksum: &str) {
    let host = host_triple().unwrap();
    let path = format!("/rustup/archive/{version}/{host}/rustup-init{EXE_SUFFIX}");
    server
        .mock("GET", path.as_str())
        .with_body(EXECUTABLE)
        .create_async()
        .await;
    server
        .mock("GET", format!("{path}.sha256").as_str())
        .with_body(format!("{checksum}  rustup-init\n"))
        .create_async()
        .await;
}

#[tokio::test]
async fn the_stable_rustup_is_installed_with_its_proxies() {
    let mut server = mockito::Server::new_async().await;
    server
        .mock("GET", "/rustup/release-stable.toml")
        .with_body("schema-version = '1'\nversion = '1.29.3'\n")
        .create_async()
        .await;
    serve(&mut server, "1.29.3", &format!("{:x}", Sha256::digest(EXECUTABLE))).await;
    let store = tempfile::tempdir().unwrap();
    let config = config(store.path(), &server.url());
    let client = ThrottledClient::new_for_installs();

    let rustup = install_rustup::<SilentReporter>(&config, &client, None).await.unwrap();

    assert_eq!(rustup.version, "1.29.3");
    let bin_dir = rustup_bin_dir(&rustup.dir);
    for name in ["rustup", "cargo", "rustc"] {
        let file = bin_dir.join(format!("{name}{EXE_SUFFIX}"));
        assert_eq!(fs::read(&file).unwrap(), EXECUTABLE, "{name}");
    }
    let rustups = rustup.dir.parent().unwrap();
    assert_eq!(rustup_home(&rustup.dir), rustups.join("home"));
    let settings = rustup_home(&rustup.dir).join("settings.toml");
    let has_default =
        || fs::read_to_string(&settings).unwrap().contains(r#"default_toolchain = "stable""#);
    assert!(has_default());

    // A home that lost its settings gets them back from the rustup in the store.
    fs::remove_file(&settings).unwrap();
    let again = install_rustup::<SilentReporter>(&config, &client, Some("1.29.3"))
        .await
        .unwrap();
    assert_eq!(again, rustup);
    assert!(has_default());
    // rustup owns the settings from here on.
    fs::write(&settings, "version = \"12\"\n").unwrap();

    // An install that lost a file is installed again.
    let cargo = bin_dir.join(format!("cargo{EXE_SUFFIX}"));
    fs::remove_file(&cargo).unwrap();
    let again = install_rustup::<SilentReporter>(&config, &client, Some("1.29.3"))
        .await
        .unwrap();
    assert_eq!(again, rustup);
    assert!(cargo.is_file());

    // The version in the store needs no server.
    drop(server);
    let again = install_rustup::<SilentReporter>(&config, &client, Some("1.29.3"))
        .await
        .unwrap();
    assert_eq!(again, rustup);
    assert_eq!(fs::read_to_string(&settings).unwrap(), "version = \"12\"\n");
}

#[tokio::test]
async fn a_rustup_that_does_not_match_its_checksum_is_refused() {
    let mut server = mockito::Server::new_async().await;
    serve(&mut server, "1.29.3", &"0".repeat(64)).await;
    let store = tempfile::tempdir().unwrap();
    let config = config(store.path(), &server.url());
    let client = ThrottledClient::new_for_installs();

    let error = install_rustup::<SilentReporter>(&config, &client, Some("1.29.3"))
        .await
        .unwrap_err();

    assert!(matches!(error, RustToolchainError::RustupChecksumMismatch { .. }), "{error}");
    let installs = fs::read_dir(store.path().join("rustup")).map_or(0, Iterator::count);
    assert_eq!(installs, 0);
}

#[tokio::test]
async fn a_version_that_is_not_a_release_is_refused() {
    let store = tempfile::tempdir().unwrap();
    let config = config(store.path(), "http://127.0.0.1:9");
    let client = ThrottledClient::new_for_installs();

    // A directory an invalid version would name is not an install of it.
    let host = host_triple().unwrap();
    fs::create_dir_all(
        store
            .path()
            .join(format!("escaped-{host}")),
    )
    .unwrap();
    for version in ["1.29", "../1.29.3", "../escaped", "latest"] {
        let error = install_rustup::<SilentReporter>(&config, &client, Some(version))
            .await
            .unwrap_err();
        assert!(matches!(error, RustToolchainError::InvalidRustupVersion { .. }), "{version}");
    }
}
