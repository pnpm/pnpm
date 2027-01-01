use super::{
    super::{
        super::{
            AppState,
            tar_registry::DistView,
        },
        Representation,
    },
    CACHE_BUDGET,
    OwnedView,
    PackumentProcessing,
    PackumentSource,
    RenderInput,
    RenderedPackument,
    cache_key,
    input_key,
    next_precision_change,
    render,
    render_document,
    render_job,
    render_miss,
};
use crate::server::workers::Workers;
use axum::body::Bytes;
use jiff::Timestamp;
use pnpr_config::Config;
use pnpr_fixtures::MockConfigPresets;
use pnpr_package_name::CanonicalPackageName;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering,
        },
    },
    time::Instant,
};
use tempfile::TempDir;

mod admission_tests;

fn state(tmp: &TempDir) -> AppState {
    let config = Config::static_serve("127.0.0.1:0".parse().unwrap(), tmp.path().to_path_buf());
    AppState {
        inner: Arc::new(
            crate::server::state::AppInner::new(config, pnpr_auth::AuthState::in_memory(), None)
                .unwrap(),
        ),
    }
}

fn view() -> DistView<'static> {
    DistView {
        revision_registry: None,
        tar_integrities: None,
        tar_registry: false,
        hosted: false,
        release_age: None,
    }
}

fn document() -> Vec<u8> {
    let integrity = ssri::Integrity::from(b"example tgz".as_slice()).to_string();
    serde_json::to_vec(&serde_json::json!({
        "name": "example-widget", "dist-tags": {"latest": "1.0.0"},
        "versions": {"1.0.0": {"name": "example-widget", "version": "1.0.0",
            "dist": {"integrity": integrity, "tarball": "https://upstream.example/example-widget/-/example-widget-1.0.0.tgz"}}}
    })).unwrap()
}

fn render_cached(
    name: &CanonicalPackageName,
    bytes: Bytes,
    tarball_base: &str,
    view: DistView<'_>,
    state: &AppState,
    representation: Representation,
) -> Result<Arc<RenderedPackument>, pnpr_error::RegistryError> {
    let input = render_input(name, bytes.into(), tarball_base, view, representation);
    let key = input_key(&input, &state.inner.packuments)?;
    render_miss(&input, key, state)
}

fn render_input(
    name: &CanonicalPackageName,
    source: PackumentSource,
    tarball_base: &str,
    view: DistView<'_>,
    representation: Representation,
) -> RenderInput {
    RenderInput {
        name: name.clone(),
        source,
        tarball_base: tarball_base.to_string(),
        view: OwnedView {
            revision_registry: view.revision_registry.map(str::to_string),
            tar_integrities: view.tar_integrities.cloned(),
            tar_registry: view.tar_registry,
            hosted: view.hosted,
            release_age: view.release_age.cloned(),
        },
        representation,
    }
}

#[tokio::test]
async fn reuses_each_representation_and_invalidates_changed_inputs() {
    let tmp = TempDir::new().unwrap();
    let state = state(&tmp);
    let name =
        CanonicalPackageName::parse("example-widget", pnpr_package_name::Ecosystem::Npm).unwrap();
    let base = "https://registry.example";
    for representation in
        [Representation::Full, Representation::Abbreviated, Representation::InstallV2]
    {
        let first =
            render_cached(&name, document().into(), base, view(), &state, representation).unwrap();
        let repeated =
            render_cached(&name, document().into(), base, view(), &state, representation).unwrap();
        assert!(Arc::ptr_eq(&first, &repeated));
        let other_base = render_cached(
            &name,
            document().into(),
            "https://other.example",
            view(),
            &state,
            representation,
        )
        .unwrap();
        assert!(!Arc::ptr_eq(&first, &other_base));
        if representation != Representation::InstallV2 {
            assert_ne!(first.etag, other_base.etag);
        }
        let mut changed: Value = serde_json::from_slice(&document()).unwrap();
        changed["versions"]["1.0.0"]["deprecated"] = "use another version".into();
        let changed = render_cached(
            &name,
            serde_json::to_vec(&changed).unwrap().into(),
            base,
            view(),
            &state,
            representation,
        )
        .unwrap();
        assert_ne!(first.etag, changed.etag);
    }
    let full = render_cached(&name, document().into(), base, view(), &state, Representation::Full)
        .unwrap();
    let abbreviated =
        render_cached(&name, document().into(), base, view(), &state, Representation::Abbreviated)
            .unwrap();
    assert!(!Arc::ptr_eq(&full, &abbreviated));
    let table = Arc::new(BTreeMap::from([(
        ssri::Integrity::from(b"example tgz".as_slice()).to_string(),
        pnpr_storage::DerivedTar::new(
            ssri::Integrity::from(b"example tar".as_slice()).to_string(),
            Some(false),
            Some(2),
            Some(200),
        ),
    )]));
    let changed_view = DistView { tar_integrities: Some(&table), ..view() };
    let changed = render_cached(
        &name,
        document().into(),
        base,
        changed_view,
        &state,
        Representation::InstallV2,
    )
    .unwrap();
    let original =
        render_cached(&name, document().into(), base, view(), &state, Representation::InstallV2)
            .unwrap();
    assert_ne!(changed.etag, original.etag);
    let changed_doc: Value = serde_json::from_slice(&changed.body).unwrap();
    assert_eq!(changed_doc["versions"]["1.0.0"]["fileCount"], 2);
}

#[test]
fn abbreviation_expires_when_a_timestamp_crosses_the_precision_horizon() {
    let now = Timestamp::now();
    let crossing = now + jiff::SignedDuration::from_mins(1);
    let timestamp = crossing
        - jiff::SignedDuration::from_hours(24 * (pnpr_upstream::TIME_PRECISION_HORIZON_DAYS));
    let doc = serde_json::json!({"time": {"1.0.0": pnpm_time::format_rfc3339(timestamp), "invalid": "other"}});
    assert_eq!(next_precision_change(&doc, now), Some(crossing));
    assert_eq!(next_precision_change(&doc, crossing + jiff::SignedDuration::from_nanos(1)), None);
}

#[tokio::test(flavor = "current_thread")]
async fn large_packument_render_leaves_the_request_thread_available() {
    let tmp = TempDir::new().unwrap();
    let state = state(&tmp);
    let name =
        CanonicalPackageName::parse("example-widget", pnpr_package_name::Ecosystem::Npm).unwrap();
    let mut doc: Value = serde_json::from_slice(&document()).unwrap();
    doc["readme"] = "x".repeat(16 * 1024 * 1024).into();
    let bytes = serde_json::to_vec(&doc).unwrap();
    let input = render_input(
        &name,
        Bytes::from(bytes.clone()).into(),
        "https://registry.example",
        view(),
        Representation::Full,
    );
    let key = input_key(&input, &state.inner.packuments).unwrap();
    let done = AtomicBool::new(false);
    let started = Instant::now();
    let rendering = async {
        render_job(input, key, &state).await.unwrap();
        done.store(true, Ordering::SeqCst);
    };
    let heartbeat = async {
        let mut yields = 0;
        while !done.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
            yields += 1;
        }
        yields
    };
    let ((), yields) = tokio::join!(rendering, heartbeat);
    let cold = started.elapsed();
    assert!(yields > 1, "render monopolized the request thread");
    let started = Instant::now();
    render(
        &name,
        Bytes::from(bytes).into(),
        "https://registry.example",
        view(),
        &state,
        Representation::Full,
    )
    .await
    .unwrap();
    eprintln!(
        "16 MiB packument: cold {cold:?}, warm {:?}, async yields {yields}",
        started.elapsed(),
    );
}

#[tokio::test]
async fn cancellation_keeps_the_worker_permit_until_blocking_work_finishes() {
    let processing = Arc::new(PackumentProcessing {
        workers: Workers::new(2),
        ..PackumentProcessing::default()
    });
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let worker = Arc::clone(&processing);
    let request = tokio::spawn(async move {
        worker.workers
            .run(move || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
            .await
            .unwrap();
    });
    started_rx.await.unwrap();
    request.abort();
    let _ = request.await;
    assert_eq!(processing.workers.available(), 1);
    release_tx.send(()).unwrap();
    processing.workers
        .run(|| ())
        .await
        .unwrap();
}

#[tokio::test]
async fn expired_abbreviated_bytes_are_rendered_again() {
    let tmp = TempDir::new().unwrap();
    let state = state(&tmp);
    let name =
        CanonicalPackageName::parse("example-widget", pnpr_package_name::Ecosystem::Npm).unwrap();
    let base = "https://registry.example";
    let representation = Representation::Abbreviated;
    let now = Timestamp::now();
    let stale = Arc::new(RenderedPackument {
        body: Bytes::from_static(b"stale"),
        content_type: super::super::super::ABBREVIATED_CONTENT_TYPE,
        etag: "stale".to_string(),
        last_modified: None,
        rendered_at: now - jiff::SignedDuration::from_mins(2),
        expires: Some(now - jiff::SignedDuration::from_mins(1)),
    });
    let key = cache_key(
        &name,
        &Bytes::from(document()).into(),
        base,
        view(),
        representation,
        &state.inner.packuments,
    )
    .unwrap();
    state.inner.packuments.cache
        .lock()
        .unwrap()
        .insert(key, Arc::clone(&stale), 5, CACHE_BUDGET);
    let current =
        render_cached(&name, document().into(), base, view(), &state, representation).unwrap();
    assert!(!Arc::ptr_eq(&stale, &current));
    let doc: Value = serde_json::from_slice(&current.body).unwrap();
    assert_eq!(doc["name"], "example-widget");
}

#[tokio::test]
#[ignore = "manual packument rendering measurement"]
async fn measure_large_packument_rendering() {
    let tmp = TempDir::new().unwrap();
    let state = state(&tmp);
    let name =
        CanonicalPackageName::parse("example-widget", pnpr_package_name::Ecosystem::Npm).unwrap();
    let mut doc: Value = serde_json::from_slice(&document()).unwrap();
    let mut manifest = doc["versions"]["1.0.0"].clone();
    manifest["readme"] = "x".repeat(22 * 1024).into();
    for index in 0..2000 {
        let version = format!("1.{index}.0");
        manifest["version"] = version.clone().into();
        doc["versions"][&version] = manifest.clone();
    }
    let bytes = Bytes::from(serde_json::to_vec(&doc).unwrap());
    drop(doc);
    for representation in
        [Representation::Full, Representation::Abbreviated, Representation::InstallV2]
    {
        let mut uncached = Vec::new();
        let mut cached = Vec::new();
        render(
            &name,
            bytes.clone().into(),
            "https://registry.example",
            view(),
            &state,
            representation,
        )
        .await
        .unwrap();
        for _ in 0..3 {
            let start = Instant::now();
            let rendered = render_document(
                &name,
                &bytes,
                "https://registry.example",
                view(),
                &state,
                representation,
                Timestamp::now(),
            )
            .unwrap();
            uncached.push(start.elapsed());
            drop(rendered);
            let fresh = Bytes::copy_from_slice(&bytes);
            let start = Instant::now();
            render(&name, fresh.into(), "https://registry.example", view(), &state, representation)
                .await
                .unwrap();
            cached.push(start.elapsed());
        }
        eprintln!(
            "{representation:?}, {} bytes / 2000 versions: uncached {uncached:?}; cached {cached:?}",
            bytes.len(),
        );
    }
}

#[tokio::test]
async fn source_bytes_do_not_count_against_the_cache_budget() {
    let tmp = TempDir::new().unwrap();
    let mut state = state(&tmp);
    Arc::get_mut(&mut state.inner).unwrap().packuments.cache_budget = 64 * 1024;
    let name =
        CanonicalPackageName::parse("example-widget", pnpr_package_name::Ecosystem::Npm).unwrap();
    let base = "https://registry.example";
    let representation = Representation::Abbreviated;
    let sources = ["a", "b"].map(|letter| {
        let mut doc: Value = serde_json::from_slice(&document()).unwrap();
        doc["readme"] = letter.repeat(256 * 1024).into();
        Bytes::from(serde_json::to_vec(&doc).unwrap())
    });
    let rendered = sources
        .clone()
        .map(|bytes| render_cached(&name, bytes, base, view(), &state, representation).unwrap());
    for (bytes, first) in sources.into_iter().zip(rendered) {
        let repeated = render_cached(&name, bytes, base, view(), &state, representation).unwrap();
        assert!(Arc::ptr_eq(&first, &repeated));
    }
}

#[tokio::test]
async fn concurrent_misses_share_one_rendered_document() {
    let tmp = TempDir::new().unwrap();
    let mut state = state(&tmp);
    Arc::get_mut(&mut state.inner).unwrap().packuments.workers = Workers::new(4);
    let mut doc: Value = serde_json::from_slice(&document()).unwrap();
    doc["readme"] = "x".repeat(8 * 1024 * 1024).into();
    let bytes = Bytes::from(serde_json::to_vec(&doc).unwrap());
    let barrier = Arc::new(tokio::sync::Barrier::new(4));
    let mut requests = Vec::new();
    for _ in 0..4 {
        let state = state.clone();
        let bytes = bytes.clone();
        let barrier = Arc::clone(&barrier);
        requests.push(tokio::spawn(async move {
            barrier.wait().await;
            let name =
                CanonicalPackageName::parse("example-widget", pnpr_package_name::Ecosystem::Npm)
                    .unwrap();
            render(
                &name,
                bytes.into(),
                "https://registry.example",
                view(),
                &state,
                Representation::Full,
            )
            .await
            .unwrap()
        }));
    }
    let first = requests.remove(0).await.unwrap();
    for request in requests {
        let rendered = request.await.unwrap();
        assert!(Arc::ptr_eq(&first, &rendered));
    }
}

#[tokio::test]
async fn warm_documents_do_not_wait_for_render_workers() {
    let tmp = TempDir::new().unwrap();
    let mut state = state(&tmp);
    Arc::get_mut(&mut state.inner).unwrap().packuments.workers = Workers::new(1);
    let name =
        CanonicalPackageName::parse("example-widget", pnpr_package_name::Ecosystem::Npm).unwrap();
    let first = render(
        &name,
        Bytes::from(document()).into(),
        "https://registry.example",
        view(),
        &state,
        Representation::Full,
    )
    .await
    .unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        worker_state.inner.packuments.workers
            .run(move || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
            .await
            .unwrap();
    });
    started_rx.await.unwrap();
    let response = render(
        &name,
        Bytes::from(document()).into(),
        "https://registry.example",
        view(),
        &state,
        Representation::Full,
    );
    let cached = tokio::time::timeout(std::time::Duration::from_secs(5), response)
        .await
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&first, &cached));
    release_tx.send(()).unwrap();
    worker.await.unwrap();
}

#[test]
fn immutable_tar_snapshots_reuse_their_digest() {
    let processing = PackumentProcessing::default();
    let table = Arc::new(BTreeMap::new());
    let weak = Arc::downgrade(&table);
    let first = processing.contexts.digest(&table).unwrap();
    let second = processing.contexts.digest(&table).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    let reloaded = Arc::new(table.as_ref().clone());
    let same_contents = processing.contexts.digest(&reloaded).unwrap();
    assert_eq!(first, same_contents);
    let changed = Arc::new(BTreeMap::from([(
        "example".to_string(),
        pnpr_storage::DerivedTar::new("example-tar", None, Some(2), None),
    )]));
    let changed = processing.contexts.digest(&changed).unwrap();
    assert_ne!(first, changed);
    drop(table);
    assert!(weak.upgrade().is_none());
}

#[tokio::test]
async fn hosted_revisions_are_isolated_from_upstream_cached_responses() {
    let tmp = TempDir::new().unwrap();
    let state = state(&tmp);
    let name =
        CanonicalPackageName::parse("example-widget", pnpr_package_name::Ecosystem::Npm).unwrap();
    let base = "https://registry.example";
    let upstream =
        render_cached(&name, document().into(), base, view(), &state, Representation::Full)
            .unwrap();
    let hosted = render_cached(
        &name,
        document().into(),
        base,
        DistView { hosted: true, ..view() },
        &state,
        Representation::Full,
    )
    .unwrap();
    let upstream_doc: Value = serde_json::from_slice(&upstream.body).unwrap();
    let hosted_doc: Value = serde_json::from_slice(&hosted.body).unwrap();
    assert!(upstream_doc.get("_rev").is_none());
    let source: Value = serde_json::from_slice(&document()).unwrap();
    let expected = crate::server::package_mutation::revisions::revision(&source);
    assert_eq!(hosted_doc["_rev"], expected);
    assert_ne!(upstream.etag, hosted.etag);
    let repeated =
        render_cached(&name, document().into(), base, view(), &state, Representation::Full)
            .unwrap();
    assert!(Arc::ptr_eq(&upstream, &repeated));
}

#[test]
fn hosted_generations_key_the_cache_without_the_source_bytes() {
    let tmp = TempDir::new().unwrap();
    let state = state(&tmp);
    let name =
        CanonicalPackageName::parse("example-widget", pnpr_package_name::Ecosystem::Npm).unwrap();
    let hosted = DistView { hosted: true, ..view() };
    let at = |value, bytes: Vec<u8>| {
        let generation = pnpr_storage::database::Generation { namespace: String::new(), value };
        let source = PackumentSource { bytes: bytes.into(), generation: Some(generation) };
        let input =
            render_input(&name, source, "https://registry.example", hosted, Representation::Full);
        let key = input_key(&input, &state.inner.packuments).unwrap();
        render_miss(&input, key, &state).unwrap()
    };
    let first = at(1, document());
    let mut changed: Value = serde_json::from_slice(&document()).unwrap();
    changed["versions"]["1.0.0"]["deprecated"] = "use another version".into();
    let changed = serde_json::to_vec(&changed).unwrap();
    let same_generation = at(1, changed.clone());
    assert!(Arc::ptr_eq(&first, &same_generation));
    let next_generation = at(2, changed);
    assert_ne!(first.etag, next_generation.etag);
}
