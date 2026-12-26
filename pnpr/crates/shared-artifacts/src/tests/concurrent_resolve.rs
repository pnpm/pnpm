use super::{
    super::{
        SharedArtifactStore,
        artifact_identity::is_variant_file,
        resolve::RESOLVE_CONCURRENCY,
    },
    for_platform,
    publication_request,
};
use async_trait::async_trait;
use base64::{
    Engine as _,
    engine::general_purpose::STANDARD as BASE64,
};
use futures_util::{
    StreamExt as _,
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
    ObjectStoreExt,
    PutMultipartOptions,
    PutOptions,
    PutPayload,
    PutResult,
    RenameOptions,
    memory::InMemory,
    path::Path as ObjectPath,
};
use pnpm_shared_artifact_protocol::{
    ArtifactCandidate,
    ArtifactPayload,
    ArtifactSubject,
    OwnerScope,
    PackageIdentity,
    ResolveArtifactsRequest,
};
use pnpr_config::HostedStoreConfig;
use pnpr_error::RegistryError;
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            AtomicUsize,
            Ordering,
        },
    },
    time::Duration,
};
use tempfile::TempDir;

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
    listings: AtomicUsize,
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
        self.listings.fetch_add(1, Ordering::SeqCst);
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

async fn variant_paths(backend: &SlowVariantReads) -> Vec<ObjectPath> {
    backend.inner
        .list(None)
        .map(|meta| meta.unwrap().location)
        .filter(|location| {
            std::future::ready(
                location.as_ref().contains("/entries/")
                    && location.filename().is_some_and(is_variant_file),
            )
        })
        .collect()
        .await
}

#[tokio::test]
async fn a_lookup_over_budget_stops_resolving_queued_candidates() {
    let (backend, store, _scratch) = slow_store();
    let hits = 12;
    for index in 0..hits {
        let mut request = publication_request(&input_key(index), "ci/linux", None);
        let before = variant_paths(&backend).await;
        assert!(store.publish("acme", request.clone()).await.unwrap());
        let variant = variant_paths(&backend).await
            .into_iter()
            .find(|path| !before.contains(path))
            .unwrap();
        // As large as the builder environment allows, so these hits overflow
        // the response budget while their scans alone do not.
        let mut payload: ArtifactPayload =
            serde_json::from_slice(&BASE64.decode(&request.envelope.payload).unwrap()).unwrap();
        payload.builder_profile.environment = (0..128)
            .map(|variable| (format!("PAD{variable}"), "x".repeat(4_096)))
            .collect();
        request.envelope.payload = BASE64.encode(serde_json::to_vec(&payload).unwrap());
        backend.inner
            .put(&variant, serde_json::to_vec(&request.envelope).unwrap().into())
            .await
            .unwrap();
    }
    let candidate_count = hits + 200;
    let listings_before = backend.listings.load(Ordering::SeqCst);
    let lookup =
        ResolveArtifactsRequest { candidates: (0..candidate_count).map(candidate).collect() };

    let error = store
        .resolve("acme", &serde_json::to_vec(&lookup).unwrap())
        .await
        .unwrap_err();

    assert!(matches!(error, RegistryError::BadRequest { .. }), "{error}");
    let listed = backend.listings.load(Ordering::SeqCst) - listings_before;
    assert!(listed < candidate_count / 2, "{listed} candidates were listed");
}
