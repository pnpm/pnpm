use pretty_assertions::assert_eq;

use crate::{
    NO_RETRY,
    disk_cache::{
        ShasumsTrust,
        read_cached_shasums,
        write_cached_shasums,
    },
    fetch_moving_shasums_file_cached,
};

#[tokio::test]
async fn moving_cached_fetch_does_not_keep_a_body_without_rows() {
    let mut server = mockito::Server::new_async().await;
    let error_page = server
        .mock("GET", "/latest/download/SHA256SUMS")
        .with_status(200)
        .with_body("<html>maintenance</html>\n")
        .expect(1)
        .create_async()
        .await;
    let shasums = server
        .mock("GET", "/latest/download/SHA256SUMS")
        .with_status(200)
        .with_body(format!("{}  file.tar.gz\n", "a".repeat(64)))
        .expect(1)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/latest/download/SHA256SUMS", server.url());

    let fetch = || {
        fetch_moving_shasums_file_cached(
            &client,
            &url,
            Some(cache_dir.path()),
            std::time::Duration::from_hours(1),
            NO_RETRY,
        )
    };

    let first = fetch().await.expect("fetch the error page");
    let cached_after_first =
        read_cached_shasums(Some(cache_dir.path()), ShasumsTrust::Unverified, &url, None);
    let second = fetch().await.expect("refetch the list");
    let third = fetch().await.expect("serve the list from cache");

    assert_eq!(first.len(), 0);
    assert_eq!(cached_after_first, None);
    assert_eq!((second.len(), third.len()), (1, 1));
    error_page.assert_async().await;
    shasums.assert_async().await;
}

#[tokio::test]
async fn moving_cached_fetch_refetches_a_seeded_body_without_rows() {
    let mut server = mockito::Server::new_async().await;
    let shasums = server
        .mock("GET", "/latest/download/SHA256SUMS")
        .with_status(200)
        .with_body(format!("{}  file.tar.gz\n", "a".repeat(64)))
        .expect(1)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/latest/download/SHA256SUMS", server.url());
    write_cached_shasums(
        Some(cache_dir.path()),
        ShasumsTrust::Unverified,
        &url,
        b"<html>maintenance</html>\n",
    );

    let items = fetch_moving_shasums_file_cached(
        &client,
        &url,
        Some(cache_dir.path()),
        std::time::Duration::from_hours(1),
        NO_RETRY,
    )
    .await
    .expect("fetch the body");

    assert_eq!(items.len(), 1);
    shasums.assert_async().await;
}
