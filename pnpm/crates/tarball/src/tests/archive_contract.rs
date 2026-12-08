use super::{
    build_zip,
    checkable,
    fast_retry_opts,
    gzipped_tar,
    store_paths,
    tempdir_with_leaked_path,
};
use crate::{
    ArchiveStoreProjection,
    IngestTarballToStore,
    IngestZipArchiveToStore,
    TarballError,
};
use pnpm_fs::EnsureFileError;
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use pnpm_reporter::{
    LogEvent,
    Reporter,
    SilentReporter,
};
use pnpm_store_dir::{
    StoreIndex,
    StoreIndexWriter,
    WriteCasFileError,
};
use ssri::Integrity;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        Mutex,
    },
};

#[tokio::test]
async fn archive_requests_preserve_the_deployments_redirect_guard() {
    let mut source = mockito::Server::new_async().await;
    let mut target = mockito::Server::new_async().await;
    let blocked = target
        .mock("GET", "/private")
        .expect(0)
        .create_async()
        .await;
    let redirect = source
        .mock("GET", "/artifact")
        .with_status(302)
        .with_header("location", &format!("{}/private", target.url()))
        .expect(1)
        .create_async()
        .await;
    let allowed = source.url();
    let client = ThrottledClient::new_for_installs_with_redirect_guard(move |url| {
        url.as_str().starts_with(&allowed)
    });
    let result = crate::archive_request::request_archive::<SilentReporter>(
        &client,
        &format!("{}/artifact", source.url()),
        "fixture",
        &AuthHeaders::default(),
        0,
        0,
        false,
        None,
        crate::archive_request::ArchiveContentCoding::Negotiated,
    )
    .await;
    let error = result.err().expect("off-allowlist redirect must fail");
    eprintln!("error={error}");
    assert!(matches!(error, TarballError::FetchTarball(_)));
    redirect.assert_async().await;
    blocked.assert_async().await;
}

#[tokio::test]
async fn archive_retry_redacts_secrets_and_accepts_the_maximum_retry_budget() {
    static EVENTS: Mutex<Vec<LogEvent>> = Mutex::new(Vec::new());
    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }
    let mut server = mockito::Server::new_async().await;
    let url = format!(
        "{}/artifact?token=secret#fragment",
        server.url().replacen("http://", "http://user:password@", 1),
    );
    let failed = server
        .mock("GET", "/artifact?token=secret")
        .with_status(503)
        .expect(1)
        .create_async()
        .await;
    let success = server
        .mock("GET", "/artifact?token=secret")
        .with_body("done")
        .expect(1)
        .create_async()
        .await;
    let client = ThrottledClient::default();
    let auth = AuthHeaders::default();
    crate::archive_retry::retry_archive::<RecordingReporter, _, _>(
        &url,
        "fixture",
        "test",
        None,
        RetryOpts { retries: u32::MAX, ..fast_retry_opts() },
        |attempt| {
            crate::archive_request::request_archive::<RecordingReporter>(
                &client,
                &url,
                "fixture",
                &auth,
                0,
                attempt,
                false,
                None,
                crate::archive_request::ArchiveContentCoding::Negotiated,
            )
        },
    )
    .await
    .unwrap();
    let events = EVENTS.lock().unwrap().clone();
    eprintln!("events={events:?}");
    let retry = events
        .iter()
        .find_map(|event| match event {
            LogEvent::RequestRetry(retry) => Some(retry),
            _ => None,
        })
        .unwrap();
    assert_eq!(retry.max_retries, u32::MAX);
    assert_eq!(retry.url, format!("{}/artifact", server.url()));
    for secret in ["password", "token", "secret", "fragment"] {
        assert!(!retry.error.message.contains(secret));
    }
    failed.assert_async().await;
    success.assert_async().await;
}

#[tokio::test]
async fn archive_store_write_out_of_space_fails_without_retry() {
    let mut attempts = 0;
    let result = crate::archive_retry::retry_archive::<SilentReporter, _, _>(
        "https://example.test/pkg.tgz",
        "fixture",
        "test",
        None,
        fast_retry_opts(),
        |_| {
            attempts += 1;
            async {
                Err::<(), _>(TarballError::WriteCasFile(WriteCasFileError::WriteFile(
                    EnsureFileError::WriteFile {
                        file_path: PathBuf::from("store/file"),
                        error: std::io::Error::from(std::io::ErrorKind::StorageFull),
                    },
                )))
            }
        },
    )
    .await;
    assert!(matches!(result, Err(TarballError::WriteCasFile(_))));
    assert_eq!(attempts, 1);
}

#[tokio::test]
async fn archive_store_write_interrupted_retries() {
    let mut attempts = 0;
    let result = crate::archive_retry::retry_archive::<SilentReporter, _, _>(
        "https://example.test/pkg.tgz",
        "fixture",
        "test",
        None,
        fast_retry_opts(),
        |_| {
            attempts += 1;
            let attempt = attempts;
            async move {
                if attempt == 1 {
                    Err(TarballError::WriteCasFile(WriteCasFileError::WriteFile(
                        EnsureFileError::WriteFile {
                            file_path: PathBuf::from("store/file"),
                            error: std::io::Error::from(std::io::ErrorKind::Interrupted),
                        },
                    )))
                } else {
                    Ok(())
                }
            }
        },
    )
    .await;
    assert!(result.is_ok(), "interrupted store write should be retried: {result:?}");
    assert_eq!(attempts, 2);
}

#[tokio::test]
async fn archive_network_errors_remove_urls_from_the_source_chain() {
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    drop(socket);
    // `0.0.0.0` fails the connect at once on Windows too, unlike a refused loopback port.
    let url = format!("http://user:password@0.0.0.0:{port}/artifact?token=secret#fragment");
    let client = ThrottledClient::default();
    let result = crate::archive_request::request_archive::<SilentReporter>(
        &client,
        &url,
        "fixture",
        &AuthHeaders::default(),
        0,
        u32::MAX,
        false,
        None,
        crate::archive_request::ArchiveContentCoding::Negotiated,
    )
    .await;
    let error = result.err().expect("closed port must fail");
    eprintln!("error={error:?}");
    let mut source: Option<&dyn std::error::Error> = Some(&error);
    while let Some(error) = source {
        for secret in ["password", "token", "secret", "fragment"] {
            assert!(!error.to_string().contains(secret), "exposed {secret}");
        }
        source = error.source();
    }
}

#[derive(Debug, Clone, Copy)]
enum Container {
    TarGz,
    Zip,
}

#[tokio::test]
async fn archive_requests_do_not_downgrade_secure_credentials_to_plain_http() {
    assert_http_archive_auth(&[], mockito::Matcher::Missing).await;
}

#[tokio::test]
async fn archive_requests_authenticate_a_user_declared_http_registry() {
    assert_http_archive_auth(&["/simple/"], mockito::Matcher::Exact("Basic secret".into())).await;
}

async fn assert_http_archive_auth(registry_paths: &[&str], expected: mockito::Matcher) {
    let mut server = mockito::Server::new_async().await;
    let address: std::net::SocketAddr = server.host_with_port().parse().unwrap();
    let request = server
        .mock("GET", "/simple/pkg.tgz")
        .match_header("authorization", expected)
        .with_body("archive")
        .expect(1)
        .create_async()
        .await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .resolve("registry.example", address)
        .build()
        .unwrap();
    let no_redirects = reqwest::Client::builder()
        .no_proxy()
        .resolve("registry.example", address)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let client = ThrottledClient::from_clients(client, no_redirects);
    let mut auth = AuthHeaders::default();
    auth.insert_url_header(
        &format!("https://registry.example:{}/simple/", address.port()),
        "Basic secret".to_string(),
    );
    let registry_urls = registry_paths
        .iter()
        .map(|path| format!("http://registry.example:{}{path}", address.port()))
        .collect::<Vec<_>>();
    let auth = auth.with_http_tarball_registries(&registry_urls);
    let url = format!("http://registry.example:{}/simple/pkg.tgz", address.port());
    let (_guard, response, _) = crate::archive_request::request_archive::<SilentReporter>(
        &client,
        &url,
        "alpha",
        &auth,
        0,
        0,
        false,
        None,
        crate::archive_request::ArchiveContentCoding::Negotiated,
    )
    .await
    .unwrap();
    eprintln!("response={response:?}");
    assert_eq!(response.bytes().await.unwrap(), "archive");
    request.assert_async().await;
}

#[tokio::test]
async fn archive_requests_accept_not_modified_only_when_sending_a_validator() {
    let mut server = mockito::Server::new_async().await;
    let not_modified = server
        .mock("GET", "/pkg.tgz")
        .with_status(304)
        .expect(2)
        .create_async()
        .await;
    let url = format!("{}/pkg.tgz", server.url());
    let client = ThrottledClient::default();
    let auth = AuthHeaders::default();
    for (if_none_match, accepted) in [(Some(r#""v1""#), true), (Some(" "), false)] {
        let result = crate::archive_request::request_archive::<SilentReporter>(
            &client,
            &url,
            "fixture",
            &auth,
            0,
            0,
            false,
            if_none_match,
            crate::archive_request::ArchiveContentCoding::Negotiated,
        )
        .await;
        assert_eq!(result.is_ok(), accepted, "{if_none_match:?}");
    }
    not_modified.assert_async().await;
}

#[tokio::test]
async fn archive_response_meta_joins_repeated_cache_control_fields() {
    let mut server = mockito::Server::new_async().await;
    let _mock = server
        .mock("GET", "/pkg.tgz")
        .with_header("cache-control", "max-age=3600")
        .with_header("cache-control", "no-store")
        .with_body("archive")
        .create_async()
        .await;
    let url = format!("{}/pkg.tgz", server.url());
    let (_guard, _response, meta) = crate::archive_request::request_archive::<SilentReporter>(
        &ThrottledClient::default(),
        &url,
        "fixture",
        &AuthHeaders::default(),
        0,
        0,
        false,
        None,
        crate::archive_request::ArchiveContentCoding::Negotiated,
    )
    .await
    .unwrap();
    assert_eq!(meta.cache_headers.cache_control.as_deref(), Some("max-age=3600, no-store"));
}

impl Container {
    const ALL: [Self; 2] = [Self::TarGz, Self::Zip];

    fn body(self) -> Vec<u8> {
        let entries: &[(&str, &[u8])] = &[("artifact/data.txt", b"native artifact")];
        match self {
            Self::TarGz => gzipped_tar(entries),
            Self::Zip => build_zip(entries),
        }
    }

    async fn ingest(
        self,
        input: &IngestTarballToStore<'_>,
    ) -> Result<pnpm_fs::CasPaths, TarballError> {
        match self {
            Self::TarGz => input.run_without_mem_cache::<SilentReporter>().await,
            Self::Zip => zip_ingestion(input).run_without_mem_cache::<SilentReporter>().await,
        }
    }
}

fn zip_ingestion<'a>(input: &'a IngestTarballToStore<'a>) -> IngestZipArchiveToStore<'a> {
    IngestZipArchiveToStore {
        fetching: input.fetching,
        package: crate::ZipArchivePackage {
            max_bytes: None,
            integrity: input.package.integrity.unwrap(),
            url: input.package.url,
            id: input.package.id,
        },
        store: crate::ArchiveStoreContext {
            dir: input.store.dir.clone(),
            index: input.store.index.clone(),
            index_writer: input.store.index_writer.clone(),
            verify_integrity: input.store.verify_integrity,
            strict_pkg_content_check: input.store.strict_pkg_content_check,
            verified_files_cache: Arc::clone(&input.store.verified_files_cache),
            prefetched_cas_paths: input.store.prefetched_cas_paths,
        },

        requester: input.requester,

        archive_prefix: Some("artifact"),
        ignore_file_pattern: input.ignore_file_pattern.clone(),

        store_projection: input.store_projection,
    }
}

async fn assert_buffered_cache(
    container: Container,
    input: &IngestTarballToStore<'_>,
    paths: &pnpm_fs::CasPaths,
) {
    if !matches!(container, Container::Zip) {
        return;
    }
    let cached = zip_ingestion(input)
        .run_with_buffer::<SilentReporter>(b"not a ZIP".to_vec())
        .await
        .unwrap();
    assert_eq!(store_paths(&cached), store_paths(paths));
}

#[tokio::test]
async fn formats_share_projection_offline_replay_and_missing_blob_validation() {
    for container in Container::ALL {
        for projection in [
            ArchiveStoreProjection::RawArchive,
            ArchiveStoreProjection::Package {
                append_manifest: Some(super::tarball_manifest(
                    br#"{"name":"fixture","version":"1.0.0"}"#,
                )),
            },
        ] {
            eprintln!("container={container:?}, projection={projection:?}");
            let mut registry = mockito::Server::new_async().await;
            let body = container.body();
            let integrity = Integrity::from(body.as_slice());
            let request = registry
                .mock("GET", "/artifact")
                .with_body(body)
                .expect(1)
                .create_async()
                .await;
            let (_directory, store) = tempdir_with_leaked_path();
            store.init().unwrap();
            let (writer, task) = StoreIndexWriter::spawn(store);
            let client = ThrottledClient::default();
            let auth = AuthHeaders::default();
            let url = format!("{}/artifact", registry.url());
            let mut input = IngestTarballToStore {
                fetching: crate::ArchiveFetchOptions {
                    http_client: &client,
                    auth_headers: &auth,
                    retry_opts: fast_retry_opts(),
                    offline: false,
                    tar_limits: crate::TarLimits::default(),
                },
                package: crate::TarballPackage {
                    integrity_kind: crate::IntegrityKind::Resource,
                    integrity: Some(checkable(&integrity)),
                    unpacked_size: None,
                    file_count: None,
                    url: &url,
                    id: "fixture@1.0.0",
                },
                store: crate::ArchiveStoreContext {
                    dir: std::borrow::Cow::Borrowed(store),
                    index: None,
                    index_writer: Some(Arc::clone(&writer)),
                    verify_integrity: true,
                    strict_pkg_content_check: true,
                    verified_files_cache: Arc::default(),
                    prefetched_cas_paths: None,
                },

                requester: "contract test",

                ignore_file_pattern: None,

                progress_reported: None,
                store_projection: projection,
            };
            let paths = container.ingest(&input).await.unwrap();
            dbg!(&paths);
            assert_eq!(std::fs::read(&paths["data.txt"]).unwrap(), b"native artifact");
            assert_eq!(
                paths.contains_key("package.json"),
                matches!(projection, ArchiveStoreProjection::Package { .. }),
            );
            input.store.index_writer = None;
            drop(writer);
            StoreIndexWriter::drain(task, "contract test").await;
            input.store.index = StoreIndex::shared_readonly_in(store);
            assert_buffered_cache(container, &input, &paths).await;
            input.fetching.offline = true;
            let replayed = container.ingest(&input).await.unwrap();
            assert_eq!(store_paths(&replayed), store_paths(&paths));

            std::fs::remove_file(&paths["data.txt"]).unwrap();
            input.store.verified_files_cache = Arc::default();
            let error = container.ingest(&input).await.unwrap_err();
            eprintln!("missing blob: {error}");
            assert!(matches!(error, TarballError::NoOfflineTarball { .. }));
            request.assert_async().await;
        }
    }
}

#[tokio::test]
async fn formats_share_retry_classification_and_never_publish_failed_integrity() {
    for container in Container::ALL {
        for (status, attempts) in [(401, 1), (503, 3), (200, 3)] {
            eprintln!("container={container:?}, status={status}");
            let mut registry = mockito::Server::new_async().await;
            let body = container.body();
            let integrity = Integrity::from(body.as_slice());
            let request = registry
                .mock("GET", "/artifact")
                .with_status(status)
                .with_body("corrupted transfer")
                .expect(attempts)
                .create_async()
                .await;
            let (_directory, store) = tempdir_with_leaked_path();
            store.init().unwrap();
            let (writer, task) = StoreIndexWriter::spawn(store);
            let client = ThrottledClient::default();
            let auth = AuthHeaders::default();
            let url = format!("{}/artifact", registry.url());
            let mut input = IngestTarballToStore {
                fetching: crate::ArchiveFetchOptions {
                    http_client: &client,
                    auth_headers: &auth,
                    retry_opts: fast_retry_opts(),
                    offline: false,
                    tar_limits: crate::TarLimits::default(),
                },
                package: crate::TarballPackage {
                    integrity_kind: crate::IntegrityKind::Resource,
                    integrity: Some(checkable(&integrity)),
                    unpacked_size: None,
                    file_count: None,
                    url: &url,
                    id: "fixture@1.0.0",
                },
                store: crate::ArchiveStoreContext {
                    dir: std::borrow::Cow::Borrowed(store),
                    index: None,
                    index_writer: Some(Arc::clone(&writer)),
                    verify_integrity: true,
                    strict_pkg_content_check: true,
                    verified_files_cache: Arc::default(),
                    prefetched_cas_paths: None,
                },

                requester: "contract test",

                ignore_file_pattern: None,

                progress_reported: None,
                store_projection: ArchiveStoreProjection::RawArchive,
            };
            let error = container.ingest(&input).await.unwrap_err();
            eprintln!("failed fetch: {error}");
            assert_fetch_error(status, &error);
            input.store.index_writer = None;
            drop(writer);
            StoreIndexWriter::drain(task, "contract test").await;
            input.store.index = StoreIndex::shared_readonly_in(store);
            input.fetching.offline = true;
            let error = container.ingest(&input).await.unwrap_err();
            eprintln!("failed fetch was not published: {error}");
            assert!(matches!(error, TarballError::NoOfflineTarball { .. }));
            request.assert_async().await;
        }
    }
}

fn assert_fetch_error(status: usize, error: &TarballError) {
    if status == 200 {
        assert!(matches!(error, TarballError::Checksum(_)));
    } else {
        assert!(matches!(error, TarballError::HttpStatus(_)));
    }
}

#[tokio::test]
async fn zip_download_limits_cover_content_lengths_and_chunked_bodies() {
    for chunked in [false, true] {
        let mut server = mockito::Server::new_async().await;
        let body = build_zip(&[("data.txt", b"artifact")]);
        let integrity = Integrity::from(body.as_slice());
        let request = server.mock("GET", "/oversized");
        let streamed = body.clone();
        let stream_body = move |writer: &mut dyn std::io::Write| writer.write_all(&streamed);
        let request =
            if chunked { request.with_chunked_body(stream_body) } else { request.with_body(body) };
        let request = request.expect(1).create_async().await;
        let (_root, store) = tempdir_with_leaked_path();
        store.init().unwrap();
        let error = crate::zip_archive::fetch_and_extract_zip_once::<SilentReporter>(
            &ThrottledClient::default(),
            &format!("{}/oversized", server.url()),
            checkable(&integrity),
            "fixture",
            0,
            store,
            &AuthHeaders::default(),
            crate::zip_archive::BufferedLayout::Zip { prefix: None },
            None,
            Some(16),
            crate::TarLimits::default(),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, TarballError::TarballTooLarge { .. }), "{error}");
        request.assert_async().await;
    }
}

#[tokio::test]
async fn request_archive_quick_retries_transient_connection_reset() {
    use tokio::io::{
        AsyncReadExt,
        AsyncWriteExt,
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            drop(socket);
        }
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            let response = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone";
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });

    let client = ThrottledClient::default();
    let url = format!("http://{address}/pkg.tgz");
    let result = crate::archive_request::request_archive::<SilentReporter>(
        &client,
        &url,
        "test-pkg",
        &AuthHeaders::default(),
        0,
        0,
        false,
        None,
        crate::archive_request::ArchiveContentCoding::Negotiated,
    )
    .await;

    let (_guard, response, _) =
        result.expect("quick retry must recover from initial connection drop");
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "done");
    server_task.await.unwrap();
}
