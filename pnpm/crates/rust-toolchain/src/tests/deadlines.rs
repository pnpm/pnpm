use super::{
    super::{
        Channel,
        InstalledToolchain,
        RustToolchainError,
        download::install_for_host_with_timeout,
        install::toolchain_dir,
    },
    HOST,
    config,
    request,
    stream_chunks,
};
use pnpm_network::ThrottledClient;
use pnpm_reporter::SilentReporter;
use std::{
    fs,
    time::Duration,
};

#[tokio::test]
async fn manifest_requests_share_the_install_deadline() {
    let mut server = mockito::Server::new_async().await;
    let manifest = server
        .mock("GET", "/dist/channel-rust-1.8.0.toml")
        .with_chunked_body(|writer| {
            std::thread::sleep(Duration::from_millis(150));
            writer.write_all(include_bytes!("../fixtures/channel-rust-1.8.0.toml"))
        })
        .create_async()
        .await;
    let signature = server
        .mock("GET", "/dist/channel-rust-1.8.0.toml.asc")
        .with_chunked_body(|writer| {
            std::thread::sleep(Duration::from_millis(200));
            writer.write_all(include_bytes!("../fixtures/channel-rust-1.8.0.toml.asc"))
        })
        .create_async()
        .await;
    let store = tempfile::tempdir().unwrap();
    let config = config(store.path(), &server.url());
    let timeout = Duration::from_millis(350);

    let error = tokio::time::timeout(
        Duration::from_secs(2),
        install_for_host_with_timeout::<SilentReporter>(
            &config,
            &ThrottledClient::new_for_installs(),
            &request("1.8.0"),
            HOST,
            timeout,
        ),
    )
    .await
    .expect("the request must stop when the shared deadline expires")
    .expect_err("the manifest and signature share one deadline");

    assert!(matches!(error, RustToolchainError::DownloadTimedOut { .. }), "{error:?}");
    manifest.assert_async().await;
    signature.assert_async().await;
}

#[tokio::test]
async fn an_archive_timeout_falls_back_to_an_installed_moving_channel_release() {
    let mut server = mockito::Server::new_async().await;
    let manifest = server
        .mock("GET", "/dist/channel-rust-stable.toml")
        .with_body(include_bytes!("../fixtures/channel-rust-1.8.0.toml"))
        .create_async()
        .await;
    let signature = server
        .mock("GET", "/dist/channel-rust-stable.toml.asc")
        .with_body(include_bytes!("../fixtures/channel-rust-1.8.0.toml.asc"))
        .create_async()
        .await;
    let archive = server
        .mock("GET", "/dist/2016-04-12/rustc-1.8.0-x86_64-unknown-linux-gnu.tar.gz")
        .with_chunked_body(|writer| stream_chunks(writer))
        .create_async()
        .await;
    let store = tempfile::tempdir().unwrap();
    let config = config(store.path(), &server.url());
    let stable = request("stable");
    let toolchains = config.store_dir.root().join("rust");
    let installed = toolchain_dir(&toolchains, &Channel::parse("1.7.0").unwrap(), HOST, &stable);
    fs::create_dir_all(&installed).unwrap();

    let toolchain = tokio::time::timeout(
        Duration::from_secs(2),
        install_for_host_with_timeout::<SilentReporter>(
            &config,
            &ThrottledClient::new_for_installs(),
            &stable,
            HOST,
            Duration::from_millis(250),
        ),
    )
    .await
    .expect("the archive request must stop at its deadline")
    .unwrap();

    assert_eq!(toolchain, InstalledToolchain { dir: installed });
    manifest.assert_async().await;
    signature.assert_async().await;
    archive.assert_async().await;
}

#[tokio::test]
async fn an_archive_timeout_for_a_pinned_channel_is_reported() {
    let mut server = mockito::Server::new_async().await;
    let manifest = server
        .mock("GET", "/dist/channel-rust-1.8.0.toml")
        .with_body(include_bytes!("../fixtures/channel-rust-1.8.0.toml"))
        .create_async()
        .await;
    let signature = server
        .mock("GET", "/dist/channel-rust-1.8.0.toml.asc")
        .with_body(include_bytes!("../fixtures/channel-rust-1.8.0.toml.asc"))
        .create_async()
        .await;
    let archive = server
        .mock("GET", "/dist/2016-04-12/rustc-1.8.0-x86_64-unknown-linux-gnu.tar.gz")
        .with_chunked_body(|writer| stream_chunks(writer))
        .create_async()
        .await;
    let store = tempfile::tempdir().unwrap();
    let config = config(store.path(), &server.url());

    let error = tokio::time::timeout(
        Duration::from_secs(2),
        install_for_host_with_timeout::<SilentReporter>(
            &config,
            &ThrottledClient::new_for_installs(),
            &request("1.8.0"),
            HOST,
            Duration::from_millis(250),
        ),
    )
    .await
    .expect("the pinned archive request must stop at its deadline")
    .expect_err("a pinned toolchain cannot use a different installed release");

    assert!(matches!(error, RustToolchainError::DownloadTimedOut { .. }), "{error:?}");
    manifest.assert_async().await;
    signature.assert_async().await;
    archive.assert_async().await;
}
