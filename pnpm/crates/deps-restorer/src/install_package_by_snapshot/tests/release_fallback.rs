use crate::{
    InstallPackageBySnapshotError,
    install_package_by_snapshot::runtime::fetch_binary_with_release_fallback,
};
use mockito::{
    Matcher,
    Mock,
    ServerGuard,
};
use pnpm_github_releases::{
    GitHubAuth,
    ReleaseDownloadFallback,
    SystemEnv,
};
use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    BinarySpec,
    PackageKey,
};
use pnpm_reporter::LogEvent;
use pnpm_tarball::TarballError;
use std::{
    sync::Mutex,
    time::Duration,
};

const PROGRAM: &[u8] = b"#!/bin/sh\necho ok\n";
const DOWNLOAD_PATH: &str = "/downloads/acme/tool/releases/download/v1.0.0/tool";
const RETRIES: u32 = 1;
const ATTEMPTS: usize = RETRIES as usize + 1;

/// Download the program the lockfile pins from `server`, whose `/downloads`
/// stands for the download address and `/api` for the API.
async fn fetch<Reporter: pnpm_reporter::Reporter>(
    server: &ServerGuard,
) -> Result<pnpm_fs::CasPaths, InstallPackageBySnapshotError> {
    let store_tmp = tempfile::tempdir().unwrap();
    let store_dir: pnpm_store_dir::StoreDir = store_tmp.path().to_path_buf().into();
    let (writer, writer_task) = pnpm_store_dir::StoreIndexWriter::spawn(&store_dir);
    let http_client = pnpm_network::ThrottledClient::default();
    let auth_headers = pnpm_network::AuthHeaders::default();
    let package_key: PackageKey = "tool@gh-release:acme/tool@1.0.0".parse().unwrap();
    let package_id = package_key.pkg_id();
    let download = pnpm_tarball::IngestTarballToStore {
        fetching: pnpm_tarball::ArchiveFetchOptions {
            http_client: &http_client,
            retry_opts: pnpm_network::RetryOpts {
                retries: RETRIES,
                factor: 1,
                min_timeout: Duration::from_millis(1),
                max_timeout: Duration::from_millis(1),
            },
            offline: false,
            tar_limits: pnpm_tarball::TarLimits::default(),
            auth_headers: &auth_headers,
        },
        package: pnpm_tarball::TarballPackage {
            integrity_kind: pnpm_tarball::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: "",
            id: &package_id,
        },
        store: pnpm_tarball::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(&store_dir),
            index: None,
            index_writer: Some(std::sync::Arc::clone(&writer)),
            prefetched_cas_paths: None,
            verify_integrity: true,
            strict_pkg_content_check: false,
            verified_files_cache: pnpm_store_dir::SharedVerifiedFilesCache::default(),
        },
        requester: "/project",
        ignore_file_pattern: None,
        progress_reported: None,
        store_projection: pnpm_tarball::ArchiveStoreProjection::RawArchive,
    };
    let binary = BinaryResolution {
        archive: BinaryArchive::File,
        url: format!("{}{DOWNLOAD_PATH}", server.url()),
        integrity: ssri::IntegrityOpts::new()
            .algorithm(ssri::Algorithm::Sha256)
            .chain(PROGRAM)
            .result(),
        bin: BinarySpec::Single("tool".to_string()),
        prefix: None,
    };
    let fetched = fetch_binary_with_release_fallback::<Reporter>(
        &binary,
        &download,
        &package_key,
        None,
        || {
            ReleaseDownloadFallback::new::<SystemEnv>(GitHubAuth::Anonymous)
                .with_sources(
                    &format!("{}/downloads", server.url()),
                    &format!("{}/api", server.url()),
                )
        },
    )
    .await;
    drop((download, writer));
    writer_task.await.unwrap().unwrap();
    fetched
}

async fn mock_download(server: &mut ServerGuard, status: usize, hits: usize) -> Mock {
    server
        .mock("GET", DOWNLOAD_PATH)
        .with_status(status)
        .expect(hits)
        .create_async()
        .await
}

async fn mock_api_and_storage(server: &mut ServerGuard, stored: &[u8]) -> Mock {
    server
        .mock("GET", "/api/repos/acme/tool/releases/tags/v1.0.0")
        .with_body(r#"{"tag_name": "v1.0.0", "assets": [{"id": 8, "name": "tool"}]}"#)
        .create_async()
        .await;
    let storage_url = format!("{}/storage/tool", server.url());
    server
        .mock("GET", "/api/repos/acme/tool/releases/assets/8")
        .match_header("accept", "application/octet-stream")
        .with_status(302)
        .with_header("location", &storage_url)
        .create_async()
        .await;
    server
        .mock("GET", "/storage/tool")
        .with_body(stored)
        .expect_at_least(1)
        .create_async()
        .await
}

fn warnings(events: &Mutex<Vec<LogEvent>>) -> Vec<String> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            LogEvent::Global(log) => Some(log.message.clone()),
            _ => None,
        })
        .collect()
}

fn status_of(error: &InstallPackageBySnapshotError) -> Option<(u16, &str)> {
    match error {
        InstallPackageBySnapshotError::DownloadTarball(TarballError::HttpStatus(http)) => {
            Some((http.status, http.url.as_str()))
        }
        _ => None,
    }
}

#[tokio::test]
async fn an_unavailable_release_download_is_fetched_through_the_api() {
    let mut server = mockito::Server::new_async().await;
    let download = mock_download(&mut server, 504, ATTEMPTS).await;
    mock_api_and_storage(&mut server, PROGRAM).await;

    static EVENTS: Mutex<Vec<LogEvent>> = Mutex::new(Vec::new());
    struct RecordingReporter;
    impl pnpm_reporter::Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let paths =
        fetch::<RecordingReporter>(&server).await.expect("the file is downloaded through the API");

    assert_eq!(
        warnings(&EVENTS),
        [format!(
            "{}{DOWNLOAD_PATH} responded with 504. Downloading the file through the GitHub API.",
            server.url(),
        )],
    );

    assert!(paths.contains_key("tool"), "{:?}", paths.keys().collect::<Vec<_>>());
    download.assert_async().await;
}

#[tokio::test]
async fn a_missing_release_download_fails_without_asking_the_api() {
    let mut server = mockito::Server::new_async().await;
    let download = mock_download(&mut server, 404, 1).await;
    let api = server
        .mock("GET", Matcher::Regex("^/api/".to_string()))
        .expect(0)
        .create_async()
        .await;

    static EVENTS: Mutex<Vec<LogEvent>> = Mutex::new(Vec::new());
    struct RecordingReporter;
    impl pnpm_reporter::Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let error = fetch::<RecordingReporter>(&server).await
        .expect_err("a file that is not there is not looked for elsewhere");

    assert_eq!(warnings(&EVENTS), Vec::<String>::new());

    assert_eq!(status_of(&error).map(|(status, _)| status), Some(404), "{error:?}");
    download.assert_async().await;
    api.assert_async().await;
}

#[tokio::test]
async fn a_download_through_the_api_is_held_to_the_locked_integrity() {
    let mut server = mockito::Server::new_async().await;
    mock_download(&mut server, 504, ATTEMPTS).await;
    let storage = mock_api_and_storage(&mut server, b"another program").await;

    let error = fetch::<pnpm_reporter::SilentReporter>(&server).await
        .expect_err("bytes that do not match the lockfile are refused");

    let download_url = format!("{}{DOWNLOAD_PATH}", server.url());
    assert_eq!(status_of(&error), Some((504, download_url.as_str())), "{error:?}");
    storage.assert_async().await;
}
