use super::{
    Arc,
    ArtifactCandidate,
    ArtifactSubject,
    AtomicBool,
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
    for_platform,
    publication_request,
};
use futures_util::stream::BoxStream;

/// Delays every variant read and records how many overlapped. Each read
/// waits less than the one started before it, so reads started later finish
/// first.
#[derive(Debug, Default)]
struct SlowVariantReads {
    inner: InMemory,
    measuring: AtomicBool,
    started: AtomicUsize,
    in_flight: AtomicUsize,
    peak: AtomicUsize,
}

impl SlowVariantReads {
    /// Delays and counts the reads from here on, not those that publishing
    /// made.
    fn start_measuring(&self) {
        self.started.store(0, Ordering::SeqCst);
        self.peak.store(0, Ordering::SeqCst);
        self.measuring.store(true, Ordering::SeqCst);
    }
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
        if !self.measuring.load(Ordering::SeqCst) || !location.as_ref().contains("/entries/") {
            return self.inner.get_opts(location, options).await;
        }
        let started = self.started.fetch_add(1, Ordering::SeqCst) as u64;
        let in_flight = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(in_flight, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(
            200_u64
                .saturating_sub(started * 5)
                .max(10),
        ))
        .await;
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

fn candidate(index: usize) -> ArtifactCandidate {
    ArtifactCandidate {
        key: input_key(index),
        subject: ArtifactSubject::dependency_side_effects(
            PackageIdentity { name: "native-addon".to_string(), version: "1.0.0".to_string() },
            "sha512-source",
        ),
        owner: OwnerScope::organization("acme"),
    }
}

fn slow_store() -> (Arc<SlowVariantReads>, SharedArtifactStore, TempDir) {
    let backend = Arc::new(SlowVariantReads::default());
    let config = HostedStoreConfig::ObjectStore {
        store: Arc::clone(&backend) as Arc<dyn ObjectStore>,
        prefix: String::new(),
    };
    let scratch = TempDir::new().unwrap();
    let store = SharedArtifactStore::new(&config, scratch.path()).unwrap();
    (backend, store, scratch)
}

async fn resolve_keys(
    store: &SharedArtifactStore,
    indexes: impl Iterator<Item = usize>,
) -> Vec<(String, usize)> {
    let lookup = ResolveArtifactsRequest { candidates: indexes.map(candidate).collect() };
    store
        .resolve("acme", &serde_json::to_vec(&lookup).unwrap())
        .await
        .unwrap()
        .artifacts
        .into_iter()
        .map(|artifact| (artifact.key, artifact.variants.len()))
        .collect()
}

#[tokio::test]
async fn candidates_resolve_concurrently_and_answer_in_request_order() {
    let (backend, store, _scratch) = slow_store();
    let candidate_count = RESOLVE_CONCURRENCY * 2;
    let published: Vec<usize> = (0..candidate_count)
        .filter(|index| index % 3 != 0)
        .collect();
    for &index in &published {
        for platform in 0..2 {
            let request =
                for_platform(publication_request(&input_key(index), "ci/linux", None), platform);
            assert!(store.publish("acme", request).await.unwrap());
        }
    }
    backend.start_measuring();

    let resolved = resolve_keys(&store, 0..candidate_count).await;

    let expected: Vec<(String, usize)> = published
        .into_iter()
        .map(|index| (input_key(index), 2))
        .collect();
    assert_eq!(resolved, expected);
    let peak = backend.peak.load(Ordering::SeqCst);
    assert!(peak > 1, "variant reads never overlapped");
    assert!(peak <= RESOLVE_CONCURRENCY, "{peak} variant reads overlapped");
}

#[tokio::test]
async fn a_candidates_variants_are_read_together() {
    let (backend, store, _scratch) = slow_store();
    let variant_count = 4;
    for platform in 0..variant_count {
        let request = for_platform(publication_request(&input_key(0), "ci/linux", None), platform);
        assert!(store.publish("acme", request).await.unwrap());
    }
    backend.start_measuring();

    let resolved = resolve_keys(&store, 0..1).await;

    assert_eq!(resolved, vec![(input_key(0), variant_count)]);
    assert_eq!(backend.peak.load(Ordering::SeqCst), variant_count);
}
