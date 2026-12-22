use super::{
    super::FetchTarballForResolution,
    fast_retry_opts,
    gzipped_archive,
    tempdir_with_leaked_path,
};
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_reporter::SilentReporter;
use pnpm_store_dir::{
    StoreIndex,
    StoreIndexWriter,
    store_index_key,
};
use std::sync::Arc;

/// The row would be keyed by the subpackage (read from
/// `<subdir>/package.json`) while carrying an index built from the
/// whole archive, the repo's manifest and every repo file. Writing
/// that would hand any consumer trusting the key a payload describing
/// the repo, so no row is written at all.
#[tokio::test]
async fn fetch_for_resolution_writes_no_index_row_for_a_subdirectory_package() {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let mut server = mockito::Server::new_async().await;
    let archive = gzipped_archive(&[
        ("package.json", r#"{"name":"the-monorepo","version":"0.0.0"}"#),
        ("packages/foo/package.json", r#"{"name":"foo","version":"1.2.3"}"#),
    ]);
    let _mock = server
        .mock("GET", "/repo.tgz")
        .with_status(200)
        .with_body(archive)
        .create_async()
        .await;

    let url = format!("{}/repo.tgz", server.url());
    let client = ThrottledClient::default();
    let (writer, writer_task) = StoreIndexWriter::spawn(store_path);

    let resolved = FetchTarballForResolution {
        http_client: &client,
        store: crate::ResolutionStore { dir: store_path, index_writer: Some(Arc::clone(&writer)) },
        package: crate::TarballPackage {
            integrity_kind: crate::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: &url,
            id: &url,
        },
        auth_headers: &AuthHeaders::default(),
        retry_opts: fast_retry_opts(),
        tar_limits: crate::TarLimits::default(),
        manifest_subdir: Some("/packages/foo"),
        revision_addressed: false,
    }
    .run::<SilentReporter>(None)
    .await
    .expect("subdirectory fetch should succeed");

    drop(writer);
    writer_task.await.expect("writer task").expect("writer flushed");

    // The key the row *would* have taken, had one been written.
    let key = store_index_key(&resolved.integrity.to_string(), "foo@1.2.3");
    let index = StoreIndex::open_in(store_path).expect("open store index");
    let rows = index
        .get_many(std::slice::from_ref(&key))
        .expect("read index");
    assert!(rows.is_empty(), "a subpackage key must not carry the whole repo's index: {rows:?}");
    drop(store_dir_keep);
}
