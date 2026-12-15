use super::{
    Arc,
    ArtifactCandidate,
    ArtifactSubject,
    AtomicUsize,
    CopyOptions,
    Duration,
    GetOptions,
    GetResult,
    HostedStoreConfig,
    InMemory,
    ListResult,
    MultipartUpload,
    ObjectMeta,
    ObjectPath,
    ObjectStore,
    Ordering,
    OwnerScope,
    PackageIdentity,
    PutMultipartOptions,
    PutOptions,
    PutPayload,
    PutResult,
    RESOLVE_CONCURRENCY,
    RenameOptions,
    ResolveArtifactsRequest,
    SharedArtifactStore,
    TempDir,
    async_trait,
    fmt,
    publication_request,
};
use futures_util::stream::BoxStream;

/// Delays every variant read and records how many overlapped.
#[derive(Debug, Default)]
struct SlowVariantReads {
    inner: InMemory,
    in_flight: AtomicUsize,
    peak: AtomicUsize,
}

impl fmt::Display for SlowVariantReads {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("slow variant reads")
    }
}

#[async_trait]
impl ObjectStore for SlowVariantReads {
    async fn put_opts(
        &self,
        location: &ObjectPath,
        payload: PutPayload,
        options: PutOptions,
    ) -> object_store::Result<PutResult> {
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
        if !location.as_ref().contains("/entries/") {
            return self.inner.get_opts(location, options).await;
        }
        let in_flight = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(in_flight, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(50)).await;
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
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

fn input_key(index: usize) -> String {
    format!("dependency-side-effects:v1:deps={index}")
}

#[tokio::test]
async fn candidates_resolve_concurrently_and_answer_in_request_order() {
    let backend = Arc::new(SlowVariantReads::default());
    let config = HostedStoreConfig::ObjectStore {
        store: Arc::clone(&backend) as Arc<dyn ObjectStore>,
        prefix: String::new(),
    };
    let scratch = TempDir::new().unwrap();
    let store = SharedArtifactStore::new(&config, scratch.path()).unwrap();
    let candidate_count = RESOLVE_CONCURRENCY * 2;
    let published: Vec<usize> = (0..candidate_count)
        .filter(|index| index % 3 != 0)
        .collect();
    for &index in &published {
        assert!(
            store
                .publish("acme", publication_request(&input_key(index), "ci/linux", None))
                .await
                .unwrap(),
        );
    }
    backend.peak.store(0, Ordering::SeqCst);
    let lookup = ResolveArtifactsRequest {
        candidates: (0..candidate_count)
            .map(|index| ArtifactCandidate {
                key: input_key(index),
                subject: ArtifactSubject::dependency_side_effects(
                    PackageIdentity {
                        name: "native-addon".to_string(),
                        version: "1.0.0".to_string(),
                    },
                    "sha512-source",
                ),
                owner: OwnerScope::organization("acme"),
            })
            .collect(),
    };

    let response = store
        .resolve("acme", &serde_json::to_vec(&lookup).unwrap())
        .await
        .unwrap();

    let resolved_keys: Vec<String> = response.artifacts
        .into_iter()
        .map(|artifact| artifact.key)
        .collect();
    let expected_keys: Vec<String> = published
        .into_iter()
        .map(input_key)
        .collect();
    assert_eq!(resolved_keys, expected_keys);
    let peak = backend.peak.load(Ordering::SeqCst);
    assert!(peak > 1, "variant reads never overlapped");
    assert!(peak <= RESOLVE_CONCURRENCY, "{peak} variant reads overlapped");
}
