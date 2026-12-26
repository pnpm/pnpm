use super::{
    super::SharedArtifactStore,
    lookup,
    publication_with_blob,
};
use crate::artifact_identity::{
    org_key,
    staged_record_path,
};
use async_trait::async_trait;
use base64::{
    Engine as _,
    engine::general_purpose::STANDARD as BASE64,
};
use bytes::Bytes;
use futures_util::{
    Stream,
    StreamExt as _,
    stream,
    stream::BoxStream,
};
use object_store::{
    CopyOptions,
    GetOptions,
    GetResult,
    ListResult,
    MultipartUpload,
    ObjectMeta,
    ObjectStore,
    ObjectStoreExt as _,
    PutMode,
    PutMultipartOptions,
    PutOptions,
    PutPayload,
    PutResult,
    RenameOptions,
    memory::InMemory,
    path::Path as ObjectPath,
};
use pnpm_shared_artifact_protocol::{
    OwnerScope,
    blob_id,
};
use pnpr_config::HostedStoreConfig;
use sha2::{
    Digest as _,
    Sha512,
};
use std::{
    convert::Infallible,
    sync::Arc,
};
use tempfile::TempDir;

fn body(bytes: &[u8]) -> impl Stream<Item = Result<Bytes, Infallible>> + Unpin + use<> {
    let chunks: Vec<_> = bytes
        .chunks(64 * 1024)
        .map(Bytes::copy_from_slice)
        .map(Ok)
        .collect();
    stream::iter(chunks)
}

fn integrity(bytes: &[u8]) -> String {
    format!("sha512-{}", BASE64.encode(Sha512::digest(bytes)))
}

fn acme() -> OwnerScope {
    OwnerScope::organization("acme")
}

async fn global_bytes(store: &SharedArtifactStore) -> u64 {
    store.load_usage().await.unwrap().0.global_bytes
}

async fn read_back(store: &SharedArtifactStore, integrity: &str) -> Vec<u8> {
    let mut blob = store
        .read_blob("acme", &acme(), integrity)
        .await
        .unwrap()
        .expect("stored blob");
    let mut bytes = Vec::new();
    while let Some(chunk) = blob.stream.next().await {
        bytes.extend_from_slice(&chunk.unwrap());
    }
    bytes
}

#[tokio::test]
async fn a_blob_uploaded_alone_completes_a_publication_that_carries_none() {
    let storage = TempDir::new().unwrap();
    let store = SharedArtifactStore::new(&HostedStoreConfig::Fs, storage.path()).unwrap();
    let mut request =
        publication_with_blob("dependency-side-effects:v1:deps=abc", "ci/blob-upload");
    let upload = request.blobs.remove(0);
    let bytes = BASE64.decode(&upload.data).unwrap();
    let size = bytes.len() as u64;

    let owner = acme();
    let stored = store.store_blob("acme", &owner, &upload.integrity, size, body(&bytes));
    assert!(stored.await.unwrap(), "the first upload stores the blob");
    assert_eq!(
        store
            .blob_size("acme", &acme(), &upload.integrity)
            .await
            .unwrap(),
        Some(size),
    );
    assert_eq!(global_bytes(&store).await, size);
    let again = store.store_blob("acme", &owner, &upload.integrity, size, body(&bytes));
    assert!(!again.await.unwrap(), "an upload of a stored blob stores nothing");
    assert_eq!(global_bytes(&store).await, size, "a stored blob is charged once");
    let mut altered = bytes.clone();
    altered[0] ^= 1;
    store
        .store_blob("acme", &owner, &upload.integrity, size, body(&altered))
        .await
        .expect_err("a duplicate upload with mismatched bytes is still rejected");

    assert!(store.publish("acme", request).await.unwrap());
    let response = store
        .resolve("acme", &serde_json::to_vec(&lookup("acme")).unwrap())
        .await
        .unwrap();
    assert_eq!(response.artifacts.len(), 1);
    assert_eq!(read_back(&store, &upload.integrity).await, bytes);
}

#[tokio::test]
async fn an_upload_that_does_not_match_its_integrity_is_not_stored() {
    let storage = TempDir::new().unwrap();
    let store = SharedArtifactStore::new(&HostedStoreConfig::Fs, storage.path()).unwrap();
    let declared = integrity(b"shared addon");
    for (sent, size) in [
        (&b"altered addon"[..], 12),
        (&b"shared addon and more"[..], 12),
        (&b"shared"[..], 12),
        (&b"altered addon"[..], 13),
    ] {
        let error = store
            .store_blob("acme", &acme(), &declared, size, body(sent))
            .await
            .expect_err("a mismatched upload is refused");
        eprintln!("{error}");
    }
    assert_eq!(
        store
            .blob_size("acme", &acme(), &declared)
            .await
            .unwrap(),
        None,
    );
    assert_eq!(global_bytes(&store).await, 0, "a refused upload gives its reservation back");
}

#[tokio::test]
async fn a_blob_larger_than_one_write_is_streamed_in_parts() {
    let storage = TempDir::new().unwrap();
    let store = SharedArtifactStore::new(&HostedStoreConfig::Fs, storage.path()).unwrap();
    let bytes: Vec<u8> = (0..9 * 1024 * 1024_u32)
        .map(|index| (index % 251) as u8)
        .collect();
    let size = bytes.len() as u64;
    let declared = integrity(&bytes);

    let mut altered = bytes.clone();
    altered[bytes.len() / 2] ^= 1;
    store
        .store_blob("acme", &acme(), &declared, size, body(&altered))
        .await
        .expect_err("a large mismatched upload is refused after its last byte");
    assert_eq!(
        store
            .blob_size("acme", &acme(), &declared)
            .await
            .unwrap(),
        None,
    );

    assert!(
        store
            .store_blob("acme", &acme(), &declared, size, body(&bytes))
            .await
            .unwrap(),
    );
    assert_eq!(read_back(&store, &declared).await, bytes);
}

#[tokio::test]
async fn an_uploaded_blob_waits_for_its_publication_through_reclamation() {
    let storage = TempDir::new().unwrap();
    let store = SharedArtifactStore::new(&HostedStoreConfig::Fs, storage.path()).unwrap();
    let declared = integrity(b"shared addon");
    store
        .store_blob("acme", &acme(), &declared, 12, body(b"shared addon"))
        .await
        .unwrap();
    let reclaim = async || {
        store
            .mutate_usage(|usage| {
                usage.reclamation_needed = true;
                Ok(true)
            })
            .await
            .unwrap();
        store.try_reclaim_unreferenced_blobs().await.unwrap();
    };

    reclaim().await;
    assert_eq!(
        store
            .blob_size("acme", &acme(), &declared)
            .await
            .unwrap(),
        Some(12),
    );

    let record = staged_record_path(&org_key("acme"), &blob_id(&declared).unwrap());
    store.store
        .delete(&store.object_path(&record))
        .await
        .unwrap();
    assert!(
        !store
            .store_blob("acme", &acme(), &declared, 12, body(b"shared addon"))
            .await
            .unwrap(),
    );
    reclaim().await;
    assert_eq!(
        store
            .blob_size("acme", &acme(), &declared)
            .await
            .unwrap(),
        Some(12),
        "a duplicate upload refreshes the staged record so reclamation keeps the blob",
    );

    store.store
        .delete(&store.object_path(&record))
        .await
        .unwrap();
    reclaim().await;
    assert_eq!(
        store
            .blob_size("acme", &acme(), &declared)
            .await
            .unwrap(),
        None,
        "an unreferenced blob no upload vouches for is reclaimed",
    );
}

#[tokio::test]
async fn only_a_publisher_may_upload_a_blob() {
    let storage = TempDir::new().unwrap();
    let store = SharedArtifactStore::new(&HostedStoreConfig::Fs, storage.path()).unwrap();
    let declared = integrity(b"shared addon");
    store
        .store_blob("someone-else", &acme(), &declared, 12, body(b"shared addon"))
        .await
        .expect_err("only a publisher of acme may upload");
    assert_eq!(
        store
            .blob_size("acme", &acme(), &declared)
            .await
            .unwrap(),
        None,
    );
}

/// Uploads of one blob race to create it while others read its size. Each
/// round creates a new object, so every round races the first write of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_creates_of_one_object_all_succeed() {
    const WRITERS: usize = 16;
    const ROUNDS: usize = 200;

    let storage = TempDir::new().unwrap();
    let store = Arc::new(SharedArtifactStore::new(&HostedStoreConfig::Fs, storage.path()).unwrap());
    let writers: Vec<_> = (0..WRITERS)
        .map(|_| tokio::spawn(create_and_read_back(Arc::clone(&store), ROUNDS)))
        .collect();
    let mut created = 0;
    for writer in writers {
        created += writer.await.unwrap();
    }
    assert_eq!(created, ROUNDS, "each object is created by exactly one writer");
}

async fn create_and_read_back(store: Arc<SharedArtifactStore>, rounds: usize) -> usize {
    let mut created = 0;
    for round in 0..rounds {
        let path = format!("acme/blobs/{round}");
        let stored = store.create_object(&path, format!("blob {round}").into_bytes());
        created += usize::from(stored.await.expect("a racing create of one object succeeds"));
        let size = store.stored_size(&path).await.expect("read the size of a created object");
        assert!(size.is_some());
    }
    created
}

/// Refuses every create with an access error, as the local store on Windows
/// refuses one that races another create of the same object.
#[derive(Debug, Default)]
struct DenyCreates {
    inner: InMemory,
}

impl std::fmt::Display for DenyCreates {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("deny creates")
    }
}

#[async_trait]
impl ObjectStore for DenyCreates {
    async fn put_opts(
        &self,
        location: &ObjectPath,
        payload: PutPayload,
        options: PutOptions,
    ) -> object_store::Result<PutResult> {
        if matches!(options.mode, PutMode::Create) {
            return Err(object_store::Error::Generic {
                store: "test",
                source: std::io::Error::from(std::io::ErrorKind::PermissionDenied).into(),
            });
        }
        self.inner.put_opts(location, payload, options).await
    }

    async fn put_multipart_opts(
        &self,
        location: &ObjectPath,
        options: PutMultipartOptions,
    ) -> object_store::Result<Box<dyn MultipartUpload>> {
        self.inner.put_multipart_opts(location, options).await
    }

    async fn get_opts(
        &self,
        location: &ObjectPath,
        options: GetOptions,
    ) -> object_store::Result<GetResult> {
        self.inner.get_opts(location, options).await
    }

    fn delete_stream(
        &self,
        locations: BoxStream<'static, object_store::Result<ObjectPath>>,
    ) -> BoxStream<'static, object_store::Result<ObjectPath>> {
        self.inner.delete_stream(locations)
    }

    fn list(
        &self,
        prefix: Option<&ObjectPath>,
    ) -> BoxStream<'static, object_store::Result<ObjectMeta>> {
        self.inner.list(prefix)
    }

    fn list_with_offset(
        &self,
        prefix: Option<&ObjectPath>,
        offset: &ObjectPath,
    ) -> BoxStream<'static, object_store::Result<ObjectMeta>> {
        self.inner.list_with_offset(prefix, offset)
    }

    async fn list_with_delimiter(
        &self,
        prefix: Option<&ObjectPath>,
    ) -> object_store::Result<ListResult> {
        self.inner.list_with_delimiter(prefix).await
    }

    async fn copy_opts(
        &self,
        from: &ObjectPath,
        to: &ObjectPath,
        options: CopyOptions,
    ) -> object_store::Result<()> {
        self.inner.copy_opts(from, to, options).await
    }

    async fn rename_opts(
        &self,
        from: &ObjectPath,
        to: &ObjectPath,
        options: RenameOptions,
    ) -> object_store::Result<()> {
        self.inner.rename_opts(from, to, options).await
    }
}

#[tokio::test]
async fn a_create_refused_access_to_a_stored_object_is_a_conflict() {
    let store = SharedArtifactStore::object_store(Arc::new(DenyCreates::default()), "");
    let path = "acme/blobs/stored";
    store.store
        .put(&store.object_path(path), PutPayload::from_static(b"stored"))
        .await
        .unwrap();
    assert!(!store.create_object(path, b"stored".to_vec()).await.unwrap());
}

#[tokio::test]
async fn a_create_refused_access_to_a_missing_object_fails() {
    let store = SharedArtifactStore::object_store(Arc::new(DenyCreates::default()), "");
    store
        .create_object("acme/blobs/missing", b"missing".to_vec())
        .await
        .expect_err("an access error with nothing stored is a real failure");
}
