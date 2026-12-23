use crate::{
    BlobId,
    Storage,
    upload::{
        UploadPrincipal,
        UploadSession,
        is_upload_id,
    },
};
use pnpr_config::HostedStoreConfig;
use pnpr_package_name::{
    CanonicalPackageName,
    Ecosystem,
};
use std::time::Duration;
use tempfile::TempDir;

fn storage_in(tmp: &TempDir) -> Storage {
    Storage::new(
        &HostedStoreConfig::Fs,
        tmp.path().join("storage"),
        tmp.path().join("cache"),
        &pnpr_config::DatabaseBackend::Sqlite(tmp.path().join("metadata.sqlite")),
    )
    .unwrap()
    .for_hosted("", Ecosystem::Oci)
}

fn image(name: &str) -> CanonicalPackageName {
    CanonicalPackageName::parse(name, Ecosystem::Oci).unwrap()
}

/// The file name an image blob of `bytes` is stored as, and its identity.
fn layer(bytes: &[u8]) -> (String, BlobId) {
    let id = BlobId::of_bytes(Ecosystem::Oci, bytes);
    (id.as_str().to_string(), id)
}

#[tokio::test]
async fn an_upload_accumulates_across_appends() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);

    let upload = storage
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();
    assert_eq!(upload.offset().await.unwrap(), 0);

    let mut writer = upload.append().await.unwrap();
    writer.write_all(b"hello ").await.unwrap();
    assert_eq!(writer.finish().await.unwrap(), 6);

    let mut writer = upload.append().await.unwrap();
    writer.write_all(b"world").await.unwrap();
    assert_eq!(writer.finish().await.unwrap(), 11);
    assert_eq!(upload.offset().await.unwrap(), 11);
}

#[tokio::test]
async fn an_upload_is_reopened_by_id_and_dropped_on_abort() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);

    let upload = storage
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();
    let id = upload.id().to_string();
    assert!(
        storage
            .open_blob_upload(&image("acme/app"), Some("alice"), &id)
            .await
            .unwrap()
            .is_some(),
    );

    assert!(storage.abort_blob_upload(&upload).await.unwrap());
    assert!(
        storage
            .open_blob_upload(&image("acme/app"), Some("alice"), &id)
            .await
            .unwrap()
            .is_none(),
    );
    assert!(!storage.abort_blob_upload(&upload).await.unwrap());
}

#[tokio::test]
async fn a_finished_upload_becomes_a_hosted_blob() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);

    let upload = storage
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();
    let mut writer = upload.append().await.unwrap();
    writer.write_all(b"layer bytes").await.unwrap();
    writer.finish().await.unwrap();

    let name = image("acme/app");
    let (file, id) = layer(b"layer bytes");
    storage
        .finalize_uploaded_blob(upload, &name, (&file, id))
        .await
        .unwrap();

    let (_, size) = storage
        .open_hosted_blob(&name, &file)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(size, Some(11));
}

#[tokio::test]
async fn an_id_that_is_not_32_hex_never_reaches_the_filesystem() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);

    for id in ["../escape", "", "not-hex", &"a".repeat(31), &"A".repeat(32)] {
        assert!(!is_upload_id(id), "{id:?} should not be an upload id");
        assert!(
            storage
                .open_blob_upload(&image("acme/app"), Some("alice"), id)
                .await
                .unwrap()
                .is_none(),
        );
    }
}

#[tokio::test]
async fn a_multi_component_repository_name_is_listed() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);

    for name in ["acme/app", "acme/team/tool", "alpine"] {
        storage
            .write_hosted_document_if_current(&image(name), b"{}", None, None)
            .await
            .unwrap();
    }

    let mut listed = storage.hosted_package_names().await.unwrap();
    listed.sort();
    assert_eq!(listed, ["acme/app", "acme/team/tool", "alpine"]);
}

#[tokio::test]
async fn an_in_progress_upload_is_not_a_repository() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);

    storage
        .write_hosted_document_if_current(&image("acme/app"), b"{}", None, None)
        .await
        .unwrap();
    storage
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();

    assert_eq!(storage.hosted_package_names().await.unwrap(), ["acme/app"]);
}

#[tokio::test]
async fn a_package_nested_under_another_is_listed() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);

    for name in ["acme/app", "acme/app/tool"] {
        storage
            .write_hosted_document_if_current(&image(name), b"{}", None, None)
            .await
            .unwrap();
    }

    assert_eq!(storage.hosted_package_names().await.unwrap(), ["acme/app", "acme/app/tool"]);
}

#[tokio::test]
async fn the_sweep_reclaims_only_uploads_that_have_gone_quiet() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);

    let fresh = storage
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();
    let stale = storage
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();

    assert_eq!(
        storage
            .sweep_blob_uploads(Duration::from_hours(1))
            .await
            .unwrap(),
        0,
    );
    assert!(
        storage
            .open_blob_upload(&image("acme/app"), Some("alice"), stale.id())
            .await
            .unwrap()
            .is_some(),
    );

    // Every upload counts as idle once the age is zero.
    assert_eq!(storage.sweep_blob_uploads(Duration::ZERO).await.unwrap(), 2);
    assert!(
        storage
            .open_blob_upload(&image("acme/app"), Some("alice"), fresh.id())
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        storage
            .open_blob_upload(&image("acme/app"), Some("alice"), stale.id())
            .await
            .unwrap()
            .is_none(),
    );

    assert_eq!(storage.sweep_blob_uploads(Duration::ZERO).await.unwrap(), 0);
}

#[tokio::test]
async fn an_upload_belongs_to_the_repository_and_principal_that_started_it() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);

    let upload = storage
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();
    let id = upload.id().to_string();

    for (repo, caller) in
        [("acme/other", Some("alice")), ("acme/app", Some("bob")), ("acme/app", None)]
    {
        assert!(
            storage
                .open_blob_upload(&image(repo), caller, &id)
                .await
                .unwrap()
                .is_none(),
        );
    }
    assert!(
        storage
            .open_blob_upload(&image("acme/app"), Some("alice"), &id)
            .await
            .unwrap()
            .is_some(),
    );

    let anonymous = storage
        .begin_blob_upload(&image("acme/app"), None)
        .await
        .unwrap();
    assert!(
        storage
            .open_blob_upload(&image("acme/app"), Some("alice"), anonymous.id())
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        storage
            .open_blob_upload(&image("acme/app"), None, anonymous.id())
            .await
            .unwrap()
            .is_some(),
    );
}

#[test]
fn upload_session_metadata_round_trips_and_requires_principal() {
    for session in [
        UploadSession {
            namespace: "images".into(),
            repository: "acme/app".into(),
            principal: UploadPrincipal::User("u-alice\nwith-newline".into()),
        },
        UploadSession {
            namespace: String::new(),
            repository: "acme/app".into(),
            principal: UploadPrincipal::Anonymous,
        },
    ] {
        let bytes = serde_json::to_vec(&session).unwrap();
        let decoded: UploadSession = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded, session);
    }
    assert!(
        serde_json::from_slice::<UploadSession>(br#"{"namespace":"images","repository":"app"}"#)
            .is_err(),
    );
}

#[tokio::test]
async fn a_swept_upload_takes_its_session_record_with_it() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);
    storage
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();

    assert_eq!(storage.sweep_blob_uploads(Duration::ZERO).await.unwrap(), 1);
    assert!(uploads_left(&tmp).is_empty(), "the sweep left {:?}", uploads_left(&tmp));
}

#[tokio::test]
async fn staging_an_upload_leaves_nothing_behind_it() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);
    let name = image("acme/app");

    let upload = storage
        .begin_blob_upload(&name, Some("alice"))
        .await
        .unwrap();
    let mut writer = upload.append().await.unwrap();
    writer.write_all(b"layer bytes").await.unwrap();
    writer.finish().await.unwrap();
    storage.stage_uploaded_blob(upload, &name, "sha256-abc").await.unwrap();

    // Every successful push would otherwise leave one small file here
    // forever, and the sweep has no age to judge a record by.
    assert!(uploads_left(&tmp).is_empty(), "staging left {:?}", uploads_left(&tmp));
}

#[tokio::test]
async fn a_record_left_without_its_upload_is_reclaimed() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);

    let upload = storage
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();
    // What a push interrupted between the two removals leaves behind.
    std::fs::remove_file(upload.path()).unwrap();

    assert_eq!(
        storage
            .sweep_blob_uploads(Duration::from_hours(1))
            .await
            .unwrap(),
        0,
    );
    assert!(uploads_left(&tmp).is_empty(), "the sweep left {:?}", uploads_left(&tmp));
}

/// Two namespaces of one object-store backend, which share a scratch root and
/// so are the pair a repository name alone cannot tell apart.
fn two_namespaces_of_one_bucket(tmp: &TempDir) -> (Storage, Storage) {
    let hosted = HostedStoreConfig::ObjectStore {
        store: std::sync::Arc::new(object_store::memory::InMemory::new()),
        prefix: String::new(),
    };
    let root = Storage::new(
        &hosted,
        tmp.path().join("storage"),
        tmp.path().join("cache"),
        &pnpr_config::DatabaseBackend::Sqlite(tmp.path().join("metadata.sqlite")),
    )
    .unwrap();
    (root.for_hosted("first", Ecosystem::Oci), root.for_hosted("second", Ecosystem::Oci))
}

#[tokio::test]
async fn an_upload_does_not_cross_between_namespaces() {
    let tmp = TempDir::new().unwrap();
    let (first, second) = two_namespaces_of_one_bucket(&tmp);

    let upload = first
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();
    let id = upload.id().to_string();

    // Both host `acme/app`, and both stage through the same directory. The
    // second must still not reach the first's bytes.
    assert!(
        second
            .open_blob_upload(&image("acme/app"), Some("alice"), &id)
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        first
            .open_blob_upload(&image("acme/app"), Some("alice"), &id)
            .await
            .unwrap()
            .is_some(),
    );
}

/// What is left in the default namespace's upload directory.
fn uploads_left(tmp: &TempDir) -> Vec<std::ffi::OsString> {
    let mut dir = tmp.path().join("storage");
    dir.extend(crate::layout::namespace_segments("", Ecosystem::Oci));
    std::fs::read_dir(dir.join(super::UPLOADS_DIR))
        .unwrap()
        .map(Result::unwrap)
        .map(|value| value.file_name())
        .collect()
}

fn replicas() -> (Storage, Storage, TempDir, TempDir) {
    let first = TempDir::new().unwrap();
    let second = TempDir::new().unwrap();
    let objects: std::sync::Arc<dyn object_store::ObjectStore> =
        std::sync::Arc::new(object_store::memory::InMemory::new());
    // Replicas share the bucket and the database, which outlives
    // the first replica's disk.
    let database = crate::database::open(&pnpr_config::DatabaseBackend::Sqlite(
        second.path().join("metadata.sqlite"),
    ))
    .unwrap();
    let storage = |temp: &TempDir| {
        let hosted: std::sync::Arc<dyn crate::backend::HostedBackend> =
            std::sync::Arc::new(crate::s3::S3Store::new(
                std::sync::Arc::clone(&objects),
                "images/".into(),
                temp.path().join("scratch"),
            ));
        let database = std::sync::Arc::clone(&database);
        Storage::from_parts(
            hosted,
            crate::local_store::Store::new(temp.path().join("cache")),
            database,
        )
        .for_hosted("", Ecosystem::Oci)
    };
    (storage(&first), storage(&second), first, second)
}

#[tokio::test]
async fn s3_upload_resumes_on_another_replica_and_survives_loss_of_scratch() {
    let (first, second, first_disk, _second_disk) = replicas();
    let repository = image("acme/app");
    let upload = first
        .begin_blob_upload(&repository, Some("alice"))
        .await
        .unwrap();
    let id = upload.id().to_string();
    let mut writer = upload.append().await.unwrap();
    writer.write_all(b"hello ").await.unwrap();
    writer.finish().await.unwrap();
    drop(upload);
    drop(first_disk);
    let resumed = second
        .open_blob_upload(&repository, Some("alice"), &id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resumed.offset().await.unwrap(), 6);
    let mut writer = resumed.append().await.unwrap();
    writer.write_all(b"world").await.unwrap();
    assert_eq!(writer.finish().await.unwrap(), 11);
    resumed.materialize().await.unwrap();
    assert_eq!(tokio::fs::read(resumed.path()).await.unwrap(), b"hello world");
    let (file, layer_id) = layer(b"hello world");
    second
        .finalize_uploaded_blob(resumed, &repository, (&file, layer_id))
        .await
        .unwrap();
    assert_eq!(
        second
            .open_hosted_blob(&repository, &file)
            .await
            .unwrap()
            .unwrap()
            .1,
        Some(11),
    );
    assert!(
        second
            .open_blob_upload(&repository, Some("alice"), &id)
            .await
            .unwrap()
            .is_none(),
    );
}

#[tokio::test]
async fn s3_concurrent_append_and_stale_completion_cannot_overwrite_accepted_bytes() {
    let (first, second, _first_disk, _second_disk) = replicas();
    let repository = image("app");
    let original = first
        .begin_blob_upload(&repository, Some("alice"))
        .await
        .unwrap();
    let stale = second
        .open_blob_upload(&repository, Some("alice"), original.id())
        .await
        .unwrap()
        .unwrap();
    let mut winner = original.append().await.unwrap();
    let mut loser = stale.append().await.unwrap();
    winner.write_all(b"winner").await.unwrap();
    loser.write_all(b"loser").await.unwrap();
    winner.finish().await.unwrap();
    assert!(loser.finish().await.is_err());
    let (file, id) = layer(b"loser");
    assert!(
        second
            .finalize_uploaded_blob(stale, &repository, (&file, id))
            .await
            .is_err(),
    );
    assert!(
        second
            .open_hosted_blob(&repository, &file)
            .await
            .unwrap()
            .is_none(),
    );
    let resumed = second
        .open_blob_upload(&repository, Some("alice"), original.id())
        .await
        .unwrap()
        .unwrap();
    resumed.materialize().await.unwrap();
    assert_eq!(tokio::fs::read(resumed.path()).await.unwrap(), b"winner");
}

#[tokio::test]
async fn s3_sessions_are_repository_namespace_and_principal_bound_and_expire() {
    let (first, second, _first_disk, _second_disk) = replicas();
    let repository = image("app");
    let upload = first
        .begin_blob_upload(&repository, Some("alice"))
        .await
        .unwrap();
    assert!(
        second
            .open_blob_upload(&image("other"), Some("alice"), upload.id())
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        second
            .open_blob_upload(&repository, Some("bob"), upload.id())
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        second
            .open_blob_upload(&repository, None, upload.id())
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        second
            .for_hosted("other", Ecosystem::Oci)
            .open_blob_upload(&repository, Some("alice"), upload.id())
            .await
            .unwrap()
            .is_none(),
    );
    assert_eq!(
        second
            .sweep_blob_uploads(Duration::from_hours(24))
            .await
            .unwrap(),
        0,
    );
    assert_eq!(second.sweep_blob_uploads(Duration::ZERO).await.unwrap(), 1);
    assert!(
        first
            .open_blob_upload(&repository, Some("alice"), upload.id())
            .await
            .unwrap()
            .is_none(),
    );
    let mut stale = upload.append().await.unwrap();
    stale.write_all(b"too late").await.unwrap();
    assert!(stale.finish().await.is_err());
    assert_eq!(second.sweep_blob_uploads(Duration::ZERO).await.unwrap(), 0);
}

#[tokio::test]
async fn failed_promotion_keeps_shared_chunks_available_for_retry() {
    let (first, second, _first_disk, _second_disk) = replicas();
    let repository = image("app");
    let upload = first
        .begin_blob_upload(&repository, Some("alice"))
        .await
        .unwrap();
    let upload_id = upload.id().to_string();
    let mut writer = upload.append().await.unwrap();
    writer.write_all(b"accepted").await.unwrap();
    writer.finish().await.unwrap();
    let (file, id) = layer(b"accepted");
    upload.remote
        .as_ref()
        .unwrap()
        .prepare_completion(&file)
        .await
        .unwrap();
    let slot = first.stage_uploaded_blob(upload, &repository, &file).await.unwrap();
    tokio::fs::remove_file(&slot.tmp_path).await.unwrap();
    assert!(
        first
            .promote_blob_slot(slot, (id.clone(), 8), None)
            .await
            .is_err(),
    );
    let resumed = second
        .open_blob_upload(&repository, Some("alice"), &upload_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resumed.offset().await.unwrap(), 8);
    second
        .finalize_uploaded_blob(resumed, &repository, (&file, id))
        .await
        .unwrap();
    assert!(
        first
            .open_blob_upload(&repository, Some("alice"), &upload_id)
            .await
            .unwrap()
            .is_none(),
    );
    let (body, _) = first
        .open_hosted_blob(&repository, &file)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(axum::body::to_bytes(body, 100).await.unwrap().as_ref(), b"accepted");
}

#[tokio::test]
async fn empty_shared_chunks_reject_a_concurrently_changed_session() {
    let (first, second, _first_disk, _second_disk) = replicas();
    let repository = image("app");
    let upload = first
        .begin_blob_upload(&repository, Some("alice"))
        .await
        .unwrap();
    let resumed = second
        .open_blob_upload(&repository, Some("alice"), upload.id())
        .await
        .unwrap()
        .unwrap();
    let empty = upload.append().await.unwrap();
    let mut writer = resumed.append().await.unwrap();
    writer.write_all(b"new bytes").await.unwrap();
    writer.finish().await.unwrap();
    assert!(matches!(
        empty.finish().await,
        Err(pnpr_error::RegistryError::BlobUploadConflict { .. })
    ));
}

#[tokio::test]
async fn prepared_completion_freezes_chunks_and_survives_replica_loss() {
    let (first, second, first_disk, _second_disk) = replicas();
    let repository = image("app");
    let upload = first
        .begin_blob_upload(&repository, Some("alice"))
        .await
        .unwrap();
    let id = upload.id().to_string();
    let mut writer = upload.append().await.unwrap();
    writer.write_all(b"accepted").await.unwrap();
    writer.finish().await.unwrap();
    let stale = second
        .open_blob_upload(&repository, Some("alice"), &id)
        .await
        .unwrap()
        .unwrap();
    let mut stale_writer = stale.append().await.unwrap();
    stale_writer.write_all(b"racing").await.unwrap();
    upload.remote
        .as_ref()
        .unwrap()
        .prepare_completion(&layer(b"accepted").0)
        .await
        .unwrap();
    assert!(stale_writer.finish().await.is_err());
    assert!(second.abort_blob_upload(&stale).await.is_err());
    drop(upload);
    drop(first_disk);
    let resumed = second
        .open_blob_upload(&repository, Some("alice"), &id)
        .await
        .unwrap()
        .unwrap();
    let mut writer = resumed.append().await.unwrap();
    writer.write_all(b"extra").await.unwrap();
    assert!(writer.finish().await.is_err());
    assert_eq!(
        resumed
            .append()
            .await
            .unwrap()
            .finish()
            .await
            .unwrap(),
        8,
    );
    let (other, other_id) = layer(b"other");
    assert!(
        second
            .finalize_uploaded_blob(resumed, &repository, (&other, other_id))
            .await
            .is_err(),
    );
    assert!(
        second
            .open_hosted_blob(&repository, &other)
            .await
            .unwrap()
            .is_none(),
    );
    let resumed = second
        .open_blob_upload(&repository, Some("alice"), &id)
        .await
        .unwrap()
        .unwrap();
    let (file, layer_id) = layer(b"accepted");
    second
        .finalize_uploaded_blob(resumed, &repository, (&file, layer_id))
        .await
        .unwrap();
    let (body, _) = second
        .open_hosted_blob(&repository, &file)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(axum::body::to_bytes(body, 100).await.unwrap().as_ref(), b"accepted");
}

#[tokio::test]
async fn staging_an_older_chunked_upload_refreshes_mtime_against_archive_sweep() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);
    let name = image("acme/app");

    let upload = storage
        .begin_blob_upload(&name, Some("alice"))
        .await
        .unwrap();
    let mut writer = upload.append().await.unwrap();
    writer.write_all(b"chunked layer").await.unwrap();
    writer.finish().await.unwrap();

    let backdated = std::time::SystemTime::now()
        .checked_sub(Duration::from_mins(5))
        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
    std::fs::File::options()
        .write(true)
        .open(&upload.path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(backdated))
        .unwrap();

    let (file, id) = layer(b"chunked layer");
    let slot = storage.stage_uploaded_blob(upload, &name, &file).await.unwrap();
    assert_eq!(
        storage
            .sweep_archive_temps(Duration::from_mins(1))
            .await
            .unwrap(),
        0,
    );
    assert!(slot.tmp_path.exists());

    let size = tokio::fs::metadata(&slot.tmp_path).await.unwrap().len();
    let promoted = storage
        .promote_blob_slot(slot, (id, size), None)
        .await
        .unwrap();
    storage.map_hosted_artifact(promoted.artifact).await.unwrap();
    assert!(
        storage
            .open_hosted_blob(&name, &file)
            .await
            .unwrap()
            .is_some(),
    );
}

#[tokio::test]
async fn the_object_store_sweep_leaves_filesystem_uploads_alone() {
    let tmp = TempDir::new().unwrap();
    let storage = storage_in(&tmp);
    let upload = storage
        .begin_blob_upload(&image("acme/app"), Some("alice"))
        .await
        .unwrap();
    assert_eq!(storage.sweep_object_store_blob_uploads(Duration::ZERO).await.unwrap(), 0);
    assert!(
        storage
            .open_blob_upload(&image("acme/app"), Some("alice"), upload.id())
            .await
            .unwrap()
            .is_some(),
    );
}

#[tokio::test]
async fn the_object_store_sweep_expires_idle_remote_uploads() {
    let (first, _second, _first_disk, _second_disk) = replicas();
    let id = first
        .begin_blob_upload(&image("app"), Some("alice"))
        .await
        .unwrap()
        .id()
        .to_string();
    assert_eq!(first.sweep_object_store_blob_uploads(Duration::ZERO).await.unwrap(), 1);
    assert!(
        first
            .open_blob_upload(&image("app"), Some("alice"), &id)
            .await
            .unwrap()
            .is_none(),
    );
}
