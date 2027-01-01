use super::{
    StoreIndexWriter,
    WriteMsg,
    estimate::estimated_msg_bytes,
    pending::{
        PendingBatch,
        apply_write_msg,
        invalidate_side_effects,
    },
    queue::{
        MAX_BATCH_SIZE,
        QueueLimits,
        channel,
    },
};
use crate::{
    StoreDir,
    store_index::{
        CafsFileInfo,
        PackageFilesIndex,
        RemoteSideEffectsOrigin,
        SideEffectsDiff,
        StoreIndex,
        StoreIndexError,
        StoreIndexFormat,
        store_index_key,
        tests::sample_index,
    },
};
use pnpm_shared_artifact_protocol::{
    BuilderProfile,
    OwnerScope,
    SignedArtifactEnvelope,
};
use pretty_assertions::assert_eq;
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    future::Future,
    pin::pin,
    sync::{
        Arc,
        Barrier,
        atomic::{
            AtomicBool,
            AtomicUsize,
            Ordering,
        },
    },
    task::{
        Context,
        Poll,
        Waker,
    },
    time::Duration,
};
use tempfile::tempdir;

#[tokio::test]
async fn checked_writer_propagates_a_failed_index_batch() {
    let dir = tempdir().unwrap();
    let store_dir = crate::StoreDir::new(dir.path());
    let (writer, task) = super::StoreIndexWriter::spawn_checked(
        &store_dir,
        crate::store_index::StoreIndexFormat::Sqlite,
    );
    let index = StoreIndex::open(store_dir.root()).unwrap();
    index
        .sqlite_conn()
        .execute_batch(
            "CREATE TRIGGER fail_write BEFORE INSERT ON package_index
             BEGIN SELECT RAISE(FAIL, 'injected write failure'); END",
        )
        .unwrap();
    writer.queue("key".to_string(), sample_index()).await;
    drop(writer);
    let error = task.await.unwrap().unwrap_err();
    assert!(matches!(error, StoreIndexError::Write { .. }), "{error:?}");
}

#[tokio::test]
async fn checked_writer_propagates_an_index_encoding_failure() {
    let dir = tempdir().unwrap();
    let store_dir = crate::StoreDir::new(dir.path());
    let (writer, task) = super::StoreIndexWriter::spawn_checked(
        &store_dir,
        crate::store_index::StoreIndexFormat::Sqlite,
    );
    let mut index = sample_index();
    let mut manifest = serde_json::Map::new();
    for shape in 0..64 {
        manifest.insert(
            format!("field-{shape}"),
            serde_json::Value::Object(serde_json::Map::from_iter([(
                format!("shape-{shape}"),
                serde_json::Value::from(shape),
            )])),
        );
    }
    index.manifest = Some(serde_json::Value::Object(manifest));
    writer.queue("key".to_string(), index).await;
    drop(writer);

    let error = task.await.unwrap().unwrap_err();
    assert!(matches!(error, StoreIndexError::Encode { .. }), "{error:?}");
}

#[test]
fn side_effects_invalidation_does_not_queue_unchanged_rows() {
    let dir = tempdir().unwrap();
    let mut index = StoreIndex::open(dir.path()).unwrap();
    let key = "built-package";
    for side_effects in [
        None,
        Some(HashMap::new()),
        Some(HashMap::from([(
            "other-engine".to_string(),
            SideEffectsDiff { added: None, deleted: None, remote_origin: None },
        )])),
    ] {
        let mut row = sample_index();
        row.side_effects = side_effects;
        index.set(key, &row).unwrap();
        let mut pending = PendingBatch::default();
        let writes = index.sqlite_conn().total_changes();
        invalidate_side_effects(&mut index, &mut pending, key, "test-engine").unwrap();
        dbg!(&row, &pending);
        assert!(pending.rows.is_empty());
        assert_eq!(index.sqlite_conn().total_changes(), writes);

        row.requires_build = Some(true);
        let mut replacement = index.get(key).unwrap().unwrap();
        replacement.requires_build = Some(true);
        apply_write_msg(
            &mut index,
            &mut pending,
            WriteMsg::Replace { key: key.to_string(), value: replacement, alias: None },
        );
        invalidate_side_effects(&mut index, &mut pending, key, "test-engine").unwrap();
        dbg!(&pending);
        assert!(pending.rows.is_empty());
        assert_eq!(index.get(key).unwrap().unwrap(), row);
    }
}

#[test]
fn side_effects_invalidation_preserves_pending_uploads_and_ignores_algorithm_mismatch() {
    let dir = tempdir().unwrap();
    let mut index = StoreIndex::open(dir.path()).unwrap();
    let key = "built-package";
    let mut pending = PendingBatch::default();
    apply_write_msg(
        &mut index,
        &mut pending,
        WriteMsg::Replace { key: key.to_string(), value: sample_index(), alias: None },
    );
    for cache_key in ["test-engine", "other-engine"] {
        apply_write_msg(
            &mut index,
            &mut pending,
            WriteMsg::SideEffectsUpload {
                key: key.to_string(),
                cache_key: cache_key.to_string(),
                current_files: sample_index().files,
                response: None,
            },
        );
    }
    invalidate_side_effects(&mut index, &mut pending, key, "test-engine").unwrap();
    assert!(pending.rows.is_empty());
    let mut row = index.get(key).unwrap().unwrap();
    let side_effects = row.side_effects.as_ref().unwrap();
    assert_eq!(side_effects.len(), 1);
    assert!(side_effects.contains_key("other-engine"));
    assert_eq!(row.files, sample_index().files);

    row.algo = "sha256".to_string();
    index.set(key, &row).unwrap();
    invalidate_side_effects(&mut index, &mut pending, key, "other-engine").unwrap();
    row.side_effects = None;
    assert!(pending.rows.is_empty());
    assert_eq!(index.get(key).unwrap().unwrap(), row);

    invalidate_side_effects(&mut index, &mut pending, "missing-package", "test-engine").unwrap();
    assert!(pending.rows.is_empty());
}

fn index_with_file_count(file_count: usize) -> PackageFilesIndex {
    let files = (0..file_count)
        .map(|index| {
            (
                format!("lib/file-{index:04}.js"),
                CafsFileInfo {
                    checked_at: None,
                    digest: format!("{index:0128x}"),
                    mode: 0o644,
                    size: 1024,
                },
            )
        })
        .collect();
    PackageFilesIndex {
        manifest: None,
        requires_build: Some(false),
        requires_prepare: None,
        algo: "sha512".to_string(),
        files,
        side_effects: None,
        remote_side_effects_quarantine: None,
        tar_integrity: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_queue_applies_backpressure_by_count_and_resumes_on_drain() {
    let (sender, receiver) = channel(QueueLimits { max_len: 3, max_bytes: usize::MAX });
    let writer = Arc::new(StoreIndexWriter::from_sender(sender));
    let stats_sender = writer.sender.as_ref().expect("enabled sender");

    for index in 0..3 {
        writer.queue(format!("key-{index}"), sample_index()).await;
    }
    assert_eq!(stats_sender.stats().len, 3);

    let started = Arc::new(AtomicBool::new(false));
    let started_ref = Arc::clone(&started);
    let blocked_writer = Arc::clone(&writer);
    let fourth_send = tokio::spawn(async move {
        started_ref.store(true, Ordering::Release);
        blocked_writer.queue("key-3".to_string(), sample_index()).await;
    });
    while !started.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    std::thread::sleep(Duration::from_millis(20));
    assert!(!fourth_send.is_finished(), "4th send should wait while queue len == 3");

    let mut batch = Vec::new();
    assert!(receiver.recv_batch_blocking(&mut batch, 2));
    assert_eq!(batch.len(), 2);

    fourth_send.await.unwrap();
    assert!(stats_sender.stats().peak_len <= 3);

    drop(writer);
    while receiver.recv_batch_blocking(&mut batch, 4) {}
    assert_eq!(batch.len(), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_queue_applies_backpressure_by_byte_budget() {
    let one_msg_bytes = estimated_msg_bytes(&WriteMsg::Replace {
        key: "k-0".to_string(),
        value: index_with_file_count(10),
        alias: None,
    });
    let max_bytes = one_msg_bytes * 2 + one_msg_bytes / 2;
    let (sender, receiver) = channel(QueueLimits { max_len: 64, max_bytes });
    let writer = Arc::new(StoreIndexWriter::from_sender(sender));
    let stats_sender = writer.sender.as_ref().expect("enabled sender");

    writer.queue("k-0".to_string(), index_with_file_count(10)).await;
    writer.queue("k-1".to_string(), index_with_file_count(10)).await;
    assert_eq!(stats_sender.stats().len, 2);

    let started = Arc::new(AtomicBool::new(false));
    let started_ref = Arc::clone(&started);
    let blocked_writer = Arc::clone(&writer);
    let third_send = tokio::spawn(async move {
        started_ref.store(true, Ordering::Release);
        blocked_writer.queue("k-2".to_string(), index_with_file_count(10)).await;
    });
    while !started.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    std::thread::sleep(Duration::from_millis(20));
    assert!(!third_send.is_finished(), "3rd send should wait while byte budget is full");

    let mut batch = Vec::new();
    assert!(receiver.recv_batch_blocking(&mut batch, 1));
    third_send.await.unwrap();
    let stats = stats_sender.stats();
    assert!(stats.peak_bytes <= max_bytes, "{stats:?} max_bytes={max_bytes}");

    drop(writer);
    while receiver.recv_batch_blocking(&mut batch, 4) {}
    assert_eq!(batch.len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_single_message_is_admitted_without_deadlock() {
    let oversized = index_with_file_count(40);
    let oversized_bytes = estimated_msg_bytes(&WriteMsg::Replace {
        key: "big".to_string(),
        value: oversized,
        alias: None,
    });
    let max_bytes = oversized_bytes / 4;
    let (sender, receiver) = channel(QueueLimits { max_len: 16, max_bytes });
    let writer = Arc::new(StoreIndexWriter::from_sender(sender));

    writer.queue("big".to_string(), index_with_file_count(40)).await;

    let started = Arc::new(AtomicBool::new(false));
    let started_ref = Arc::clone(&started);
    let blocked_writer = Arc::clone(&writer);
    let second_send = tokio::spawn(async move {
        started_ref.store(true, Ordering::Release);
        blocked_writer.queue("next".to_string(), sample_index()).await;
    });
    while !started.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    std::thread::sleep(Duration::from_millis(20));
    assert!(!second_send.is_finished(), "2nd send must wait while oversized item is queued");

    let mut batch = Vec::new();
    assert!(receiver.recv_batch_blocking(&mut batch, 1));
    second_send.await.unwrap();

    drop(writer);
    assert!(receiver.recv_batch_blocking(&mut batch, 2));
    assert_eq!(batch.len(), 2);
}

#[tokio::test]
async fn blocking_send_waits_for_capacity_without_panicking_in_runtime() {
    let (sender, receiver) = channel(QueueLimits { max_len: 2, max_bytes: usize::MAX });
    let writer = Arc::new(StoreIndexWriter::from_sender(sender));
    writer.queue_blocking("k-0".to_string(), sample_index());
    writer.queue_blocking("k-1".to_string(), sample_index());

    let gate = Arc::new(Barrier::new(2));
    let consumer_gate = Arc::clone(&gate);
    let consumer = std::thread::spawn(move || {
        consumer_gate.wait();
        let mut drained = Vec::new();
        while receiver.recv_batch_blocking(&mut drained, 1) {}
        drained.len()
    });

    gate.wait();
    writer.queue_blocking("k-2".to_string(), sample_index());
    let peak_len = writer.sender
        .as_ref()
        .expect("enabled sender")
        .stats()
        .peak_len;
    assert!(peak_len <= 2, "peak_len={peak_len}");
    drop(writer);
    assert_eq!(consumer.join().unwrap(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closed_receiver_unblocks_waiting_async_and_blocking_producers() {
    let (sender, receiver) = channel(QueueLimits { max_len: 1, max_bytes: usize::MAX });
    let writer = Arc::new(StoreIndexWriter::from_sender(sender));
    writer.queue("k-0".to_string(), sample_index()).await;

    let async_started = Arc::new(AtomicBool::new(false));
    let async_started_ref = Arc::clone(&async_started);
    let async_writer = Arc::clone(&writer);
    let async_task = tokio::spawn(async move {
        async_started_ref.store(true, Ordering::Release);
        async_writer.queue("k-1".to_string(), sample_index()).await;
    });
    let blocking_started = Arc::new(AtomicBool::new(false));
    let blocking_started_ref = Arc::clone(&blocking_started);
    let blocking_writer = Arc::clone(&writer);
    let blocking_thread = std::thread::spawn(move || {
        blocking_started_ref.store(true, Ordering::Release);
        blocking_writer.queue_blocking("k-2".to_string(), sample_index());
    });
    while !async_started.load(Ordering::Acquire) || !blocking_started.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    std::thread::sleep(Duration::from_millis(20));
    drop(receiver);

    async_task.await.unwrap();
    blocking_thread.join().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_async_send_does_not_leak_queue_capacity() {
    let (sender, receiver) = channel(QueueLimits { max_len: 1, max_bytes: usize::MAX });
    let writer = Arc::new(StoreIndexWriter::from_sender(sender));
    writer.queue("k-0".to_string(), sample_index()).await;

    {
        let queue_future = writer.queue("cancelled".to_string(), sample_index());
        let mut fut = pin!(queue_future);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
    }

    let stats = writer.sender
        .as_ref()
        .expect("enabled sender")
        .stats();
    assert_eq!(stats.len, 1);

    let mut batch = Vec::new();
    assert!(receiver.recv_batch_blocking(&mut batch, 1));
    writer.queue("k-1".to_string(), sample_index()).await;
    drop(writer);
    while receiver.recv_batch_blocking(&mut batch, 2) {}
    assert_eq!(batch.len(), 2);
}

#[tokio::test]
async fn multi_batch_burst_flushes_and_persists_all_rows_before_drain_returns() {
    let dir = tempdir().unwrap();
    let store_dir = StoreDir::new(dir.path());
    let (writer, task) = StoreIndexWriter::spawn_checked(&store_dir, StoreIndexFormat::Sqlite);
    let total_rows = MAX_BATCH_SIZE * 2 + 37;
    for row in 0..total_rows {
        let key = store_index_key(&format!("sha512-{row:04}"), &format!("pkg-{row}@1.0.0"));
        writer.queue(key, sample_index()).await;
    }
    drop(writer);
    task.await.unwrap().unwrap();

    let index = StoreIndex::open(store_dir.root()).unwrap();
    let seen = Arc::new(AtomicUsize::new(0));
    let seen_ref = Arc::clone(&seen);
    index
        .for_each_raw::<StoreIndexError>(move |_key, _bytes| {
            seen_ref.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
        .unwrap();
    assert_eq!(seen.load(Ordering::Relaxed), total_rows);
}

#[tokio::test]
async fn write_error_policy_continue_survives_failed_batch_for_subsequent_rows() {
    let dir = tempdir().unwrap();
    let store_dir = StoreDir::new(dir.path());
    let index = StoreIndex::open(store_dir.root()).unwrap();
    index
        .sqlite_conn()
        .execute_batch(
            "CREATE TRIGGER fail_k1_insert BEFORE INSERT ON package_index
             WHEN NEW.key = 'k-1'
             BEGIN
                 SELECT RAISE(ABORT, 'injected batch write failure');
             END;",
        )
        .unwrap();

    let (writer, task) = StoreIndexWriter::spawn_in_format(&store_dir, StoreIndexFormat::Sqlite);
    writer.queue("k-1".to_string(), sample_index()).await;

    let mut attempts = 0usize;
    loop {
        let probe = Arc::clone(&writer);
        let paths = tokio::task::spawn_blocking(move || probe.read_file_paths("k-1".to_string()))
            .await
            .unwrap();
        if paths.is_none() {
            break;
        }
        attempts += 1;
        assert!(attempts < 1_000, "batch 1 did not drain within 1000 yields");
        tokio::task::yield_now().await;
    }

    writer.queue("k-2".to_string(), sample_index()).await;
    drop(writer);
    task.await.unwrap().unwrap();

    assert!(index.get("k-1").unwrap().is_none(), "failed row k-1 must not exist");
    assert!(index.get("k-2").unwrap().is_some(), "subsequent row k-2 must persist");
}

#[tokio::test]
async fn write_error_policy_return_propagates_write_error() {
    let dir = tempdir().unwrap();
    let store_dir = StoreDir::new(dir.path());
    let index = StoreIndex::open(store_dir.root()).unwrap();
    index
        .sqlite_conn()
        .execute_batch(
            "CREATE TRIGGER fail_k1_insert BEFORE INSERT ON package_index
             WHEN NEW.key = 'k-1'
             BEGIN
                 SELECT RAISE(ABORT, 'injected batch write failure');
             END;",
        )
        .unwrap();

    let (writer, task) = StoreIndexWriter::spawn_checked(&store_dir, StoreIndexFormat::Sqlite);
    writer.queue("k-1".to_string(), sample_index()).await;
    drop(writer);
    let err = task.await.unwrap().unwrap_err();
    assert!(matches!(err, StoreIndexError::Write { .. }), "expected Write error, got: {err:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manifest_heavy_index_triggers_byte_budget_backpressure() {
    let mut heavy = index_with_file_count(0);
    heavy.manifest = Some(serde_json::json!({
        "name": "manifest-heavy",
        "readme": "x".repeat(4096),
        "scripts": { "build": "y".repeat(2048) }
    }));
    let one_msg_bytes = estimated_msg_bytes(&WriteMsg::Replace {
        key: "heavy-0".to_string(),
        value: heavy,
        alias: None,
    });
    assert!(one_msg_bytes > 6144, "manifest payload must be accounted for: {one_msg_bytes}");

    let mut pkg_one = index_with_file_count(0);
    pkg_one.manifest = Some(serde_json::json!({
        "name": "manifest-heavy",
        "readme": "x".repeat(4096),
        "scripts": { "build": "y".repeat(2048) }
    }));
    let mut pkg_two = index_with_file_count(0);
    pkg_two.manifest = pkg_one.manifest.clone();

    let (sender, receiver) = channel(QueueLimits { max_len: 64, max_bytes: one_msg_bytes });
    let writer = Arc::new(StoreIndexWriter::from_sender(sender));
    let stats_sender = writer.sender.as_ref().expect("enabled sender");
    writer.queue("heavy-0".to_string(), pkg_one).await;

    let started = Arc::new(AtomicBool::new(false));
    let started_ref = Arc::clone(&started);
    let blocked_writer = Arc::clone(&writer);
    let second_send = tokio::spawn(async move {
        started_ref.store(true, Ordering::Release);
        blocked_writer.queue("heavy-1".to_string(), pkg_two).await;
    });
    while !started.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    std::thread::sleep(Duration::from_millis(20));
    assert!(!second_send.is_finished(), "2nd manifest-heavy send should wait on byte budget");

    let mut batch = Vec::new();
    assert!(receiver.recv_batch_blocking(&mut batch, 1));
    second_send.await.unwrap();
    let stats = stats_sender.stats();
    assert!(stats.peak_bytes <= one_msg_bytes, "{stats:?} max_bytes={one_msg_bytes}");

    drop(writer);
    while receiver.recv_batch_blocking(&mut batch, 2) {}
    assert_eq!(batch.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_queue_with_alias_never_leaves_orphaned_alias() {
    let (sender, receiver) = channel(QueueLimits { max_len: 1, max_bytes: usize::MAX });
    let writer = Arc::new(StoreIndexWriter::from_sender(sender));
    writer.queue("filler".to_string(), sample_index()).await;

    let started = Arc::new(AtomicBool::new(false));
    let started_ref = Arc::clone(&started);
    let blocked_writer = Arc::clone(&writer);
    let send_with_alias = tokio::spawn(async move {
        started_ref.store(true, Ordering::Release);
        blocked_writer.queue_with_alias(
            "target".to_string(),
            sample_index(),
            Some("alias".to_string()),
        )
        .await;
    });
    while !started.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    std::thread::sleep(Duration::from_millis(20));
    assert!(!send_with_alias.is_finished(), "queue_with_alias must wait when queue is full");

    send_with_alias.abort();
    let _ = send_with_alias.await;

    drop(writer);
    let mut batch = Vec::new();
    while receiver.recv_batch_blocking(&mut batch, 4) {}
    assert_eq!(batch.len(), 1, "cancelled queue_with_alias must leave neither alias nor row");
}

#[tokio::test]
async fn queue_with_alias_persists_row_and_alias_together() {
    let dir = tempdir().unwrap();
    let store_dir = StoreDir::new(dir.path());
    let (writer, task) = StoreIndexWriter::spawn_checked(&store_dir, StoreIndexFormat::Sqlite);
    writer.queue_with_alias(
        "target-key".to_string(),
        sample_index(),
        Some("alias-key".to_string()),
    )
    .await;
    drop(writer);
    task.await.unwrap().unwrap();

    let index = StoreIndex::open(store_dir.root()).unwrap();
    let target_row = index.get("target-key").unwrap();
    assert!(target_row.is_some());
    let alias_target = index.alias_target("alias-key").unwrap();
    assert_eq!(alias_target.as_deref(), Some("target-key"));
}

fn heavy_remote_diff() -> SideEffectsDiff {
    let environment = (0..8)
        .map(|index| (format!("ENV_VAR_{index}"), "v".repeat(1024)))
        .collect::<BTreeMap<_, _>>();
    SideEffectsDiff {
        added: None,
        deleted: None,
        remote_origin: Some(RemoteSideEffectsOrigin {
            channel: "default".to_string(),
            owner: OwnerScope::Organization { name: "pnpm".to_string() },
            signer_key_id: "key-1".to_string(),
            builder_profile: BuilderProfile {
                image_digest: Some("sha256:abc".to_string()),
                architecture_baseline: "x86_64".to_string(),
                environment,
            },
            envelope: SignedArtifactEnvelope {
                algorithm: "ed25519".to_string(),
                key_id: "key-1".to_string(),
                payload: "p".repeat(4096),
                signature: "sig".to_string(),
            },
            verification: "verified".to_string(),
        }),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_origin_heavy_diff_triggers_byte_budget_backpressure() {
    let one_msg_bytes = estimated_msg_bytes(&WriteMsg::RemoteSideEffects {
        key: "pkg-0".to_string(),
        cache_key: "cache-0".to_string(),
        diff: heavy_remote_diff(),
    });
    assert!(
        one_msg_bytes > 12_288,
        "remote origin builder_profile + envelope must be accounted for: {one_msg_bytes}",
    );

    let (sender, receiver) = channel(QueueLimits { max_len: 64, max_bytes: one_msg_bytes });
    let writer = Arc::new(StoreIndexWriter::from_sender(sender));
    let stats_sender = writer.sender.as_ref().expect("enabled sender");
    writer.queue_remote_side_effects(
        "pkg-0".to_string(),
        "cache-0".to_string(),
        heavy_remote_diff(),
    )
    .await;

    let started = Arc::new(AtomicBool::new(false));
    let started_ref = Arc::clone(&started);
    let blocked_writer = Arc::clone(&writer);
    let second_send = tokio::spawn(async move {
        started_ref.store(true, Ordering::Release);
        blocked_writer.queue_remote_side_effects(
            "pkg-1".to_string(),
            "cache-1".to_string(),
            heavy_remote_diff(),
        )
        .await;
    });
    while !started.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    std::thread::sleep(Duration::from_millis(20));
    assert!(!second_send.is_finished(), "2nd remote-origin diff should wait on byte budget");

    let mut batch = Vec::new();
    assert!(receiver.recv_batch_blocking(&mut batch, 1));
    second_send.await.unwrap();
    let stats = stats_sender.stats();
    assert!(stats.peak_bytes <= one_msg_bytes, "{stats:?} max_bytes={one_msg_bytes}");

    drop(writer);
    while receiver.recv_batch_blocking(&mut batch, 2) {}
    assert_eq!(batch.len(), 2);
}
