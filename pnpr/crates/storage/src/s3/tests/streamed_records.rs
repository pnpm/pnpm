use crate::s3::S3Store;
use async_trait::async_trait;
use futures_util::{
    FutureExt as _,
    StreamExt as _,
    stream::BoxStream,
};
use object_store::{
    CopyOptions,
    GetOptions,
    GetResult,
    GetResultPayload,
    ListResult,
    MultipartUpload,
    ObjectMeta,
    ObjectStore,
    PutMultipartOptions,
    PutOptions,
    PutPayload,
    PutResult,
    memory::InMemory,
    path::Path,
};
use std::{
    fmt,
    sync::Arc,
    time::Duration,
};
use tokio::sync::Semaphore;

/// An object store whose object bodies stay blocked until `release` gets a
/// permit.
#[derive(Debug)]
struct GatedBodyStore {
    inner: InMemory,
    release: Arc<Semaphore>,
}

impl fmt::Display for GatedBodyStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("gated body store")
    }
}

#[async_trait]
impl ObjectStore for GatedBodyStore {
    async fn get_opts(
        &self,
        location: &Path,
        options: GetOptions,
    ) -> object_store::Result<GetResult> {
        let mut result = self.inner.get_opts(location, options).await?;
        let GetResultPayload::Stream(body) = result.payload else {
            unreachable!("InMemory returns a stream");
        };
        let release = Arc::clone(&self.release);
        let gated = async move {
            release
                .acquire()
                .await
                .unwrap()
                .forget();
            body
        };
        result.payload = GetResultPayload::Stream(gated.flatten_stream().boxed());
        Ok(result)
    }

    async fn put_opts(
        &self,
        location: &Path,
        payload: PutPayload,
        options: PutOptions,
    ) -> object_store::Result<PutResult> {
        self.inner.put_opts(location, payload, options).await
    }

    async fn put_multipart_opts(
        &self,
        location: &Path,
        options: PutMultipartOptions,
    ) -> object_store::Result<Box<dyn MultipartUpload>> {
        self.inner.put_multipart_opts(location, options).await
    }

    fn delete_stream(
        &self,
        locations: BoxStream<'static, object_store::Result<Path>>,
    ) -> BoxStream<'static, object_store::Result<Path>> {
        self.inner.delete_stream(locations)
    }

    fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, object_store::Result<ObjectMeta>> {
        self.inner.list(prefix)
    }

    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> object_store::Result<ListResult> {
        self.inner.list_with_delimiter(prefix).await
    }

    async fn copy_opts(
        &self,
        from: &Path,
        to: &Path,
        options: CopyOptions,
    ) -> object_store::Result<()> {
        self.inner.copy_opts(from, to, options).await
    }
}

#[tokio::test]
async fn a_record_opens_before_its_body_arrives() {
    let staging = tempfile::tempdir().unwrap();
    let release = Arc::new(Semaphore::new(0));
    let backend = GatedBodyStore { inner: InMemory::new(), release: Arc::clone(&release) };
    let store = S3Store::new(Arc::new(backend), String::new(), staging.path().to_path_buf());
    assert!(store.create_record(".test-records", "archive", b"archive bytes").await.unwrap());

    let opened = tokio::time::timeout(
        Duration::from_secs(10),
        store.open_record(".test-records", "archive"),
    )
    .await
    .expect("opening a record must not wait for its body");
    let archive = opened.unwrap().unwrap();
    release.add_permits(1);
    assert_eq!(crate::backend::testing::read_record_to_end(archive).await, b"archive bytes");

    let missing = store.open_record(".test-records", "missing").await.unwrap();
    assert!(missing.is_none());
}
