//! The libSQL adapter against a local primary that serves libsql's sync
//! protocol: which reads go to the replica, which to the primary, and what a
//! replica that lags the primary may serve.

use super::{
    npm,
    packument,
};
use crate::{
    DocumentWrite,
    HostedDocumentVersion,
    database::{
        NoteChange,
        PackageMetadata,
        SqlDatabase,
    },
};
use pnpr_config::LibsqlSettings;
use pnpr_libsql::testing::{
    Primary,
    serve_primary,
};
use pnpr_package_name::Ecosystem;
use pnpr_sql::{
    adapter::{
        Adapter,
        WriteTransaction,
    },
    libsql::LibsqlAdapter,
};
use serde_json::Value;
use std::{
    net::SocketAddr,
    path::Path,
    sync::{
        Arc,
        atomic::{
            AtomicUsize,
            Ordering,
        },
    },
};
use tempfile::TempDir;

/// A primary on a loopback port, and the directory its files live in.
pub(super) struct Server {
    primary: Arc<Primary>,
    address: SocketAddr,
    task: tokio::task::JoinHandle<()>,
    dir: TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) async fn server() -> Server {
    let dir = TempDir::new().unwrap();
    let (primary, address, task) = serve_primary(dir.path().join("primary.db")).await;
    Server { primary, address, task, dir }
}

impl Server {
    /// The metadata of one pnpr instance on this primary: reading through an
    /// embedded replica at `replica` that syncs every `sync_interval_secs`,
    /// or straight from the primary without one.
    pub(super) fn instance(
        &self,
        replica: Option<&str>,
        sync_interval_secs: u64,
    ) -> Arc<SqlDatabase> {
        Arc::new(SqlDatabase::open_libsql(&self.settings(replica, sync_interval_secs)))
    }

    /// The settings of an instance on this primary, as [`Self::instance`]
    /// opens it.
    pub(super) fn settings(
        &self,
        replica: Option<&str>,
        sync_interval_secs: u64,
    ) -> LibsqlSettings {
        LibsqlSettings {
            url: format!("http://{}", self.address),
            auth_token: None,
            replica_path: replica.map(|name| {
                self.dir
                    .path()
                    .join(name)
                    .join("replica.db")
            }),
            sync_interval_secs: Some(sync_interval_secs),
            max_connections: None,
        }
    }

    fn statements(&self) -> usize {
        self.primary.round_trips.count()
    }
}

fn views(database: &Arc<SqlDatabase>) -> PackageMetadata {
    database.view(String::new(), Ecosystem::Npm)
}

async fn publish(metadata: &PackageMetadata, versions: &[&str]) {
    let current = metadata
        .read_for_update(&npm("pkg"))
        .await
        .unwrap();
    let bytes = serde_json::to_vec(&packument("pkg", versions)).unwrap();
    let version = current.map(|document| document.version);
    let written = metadata
        .write_if_current(&npm("pkg"), &bytes, version.as_ref(), None)
        .await
        .unwrap();
    assert_eq!(written, DocumentWrite::Written);
}

async fn latest(metadata: &PackageMetadata) -> Option<String> {
    let view = metadata
        .read_view(&npm("pkg"))
        .await
        .unwrap()?;
    let document: Value = serde_json::from_slice(&view.bytes).unwrap();
    document["dist-tags"]["latest"].as_str().map(str::to_string)
}

fn replica_exists(server: &Server, name: &str) -> bool {
    Path::new(
        &server.dir
            .path()
            .join(name)
            .join("replica.db"),
    )
    .is_file()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_primary_alone_keeps_metadata_for_every_instance() {
    let server = server().await;
    let (first, second) = (server.instance(None, 60), server.instance(None, 60));
    publish(&views(&first), &["1.0.0"]).await;
    assert_eq!(latest(&views(&second)).await.as_deref(), Some("1.0.0"));
    let current = views(&second)
        .read_for_update(&npm("pkg"))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(current.version, HostedDocumentVersion::Generation(1)), "{current:?}");
    assert_eq!(second.namespace_generation("").await.unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replica_serves_views_and_lags_within_its_sync_interval() {
    let server = server().await;
    let writer = views(&server.instance(None, 60));
    publish(&writer, &["1.0.0"]).await;
    let reader = views(&server.instance(Some("reader"), 3600));
    assert_eq!(latest(&reader).await.as_deref(), Some("1.0.0"), "bootstrapped from the primary");
    assert!(replica_exists(&server, "reader"));

    let before = server.statements();
    assert_eq!(latest(&reader).await.as_deref(), Some("1.0.0"));
    assert_eq!(server.statements(), before, "a view is read from the replica");

    publish(&writer, &["1.0.0", "2.0.0"]).await;
    assert_eq!(
        latest(&reader).await.as_deref(),
        Some("1.0.0"),
        "another instance's commit reaches the replica at its next sync",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_read_that_must_be_current_does_not_take_the_replica_copy() {
    let server = server().await;
    let writer = views(&server.instance(None, 60));
    publish(&writer, &["1.0.0"]).await;
    let reader = views(&server.instance(Some("reader"), 3600));
    assert!(latest(&reader).await.is_some());
    publish(&writer, &["1.0.0", "2.0.0"]).await;

    let current = reader
        .read_for_update(&npm("pkg"))
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(current.version, HostedDocumentVersion::Generation(2)),
        "read from the primary: {current:?}",
    );

    let view = reader
        .read_view_at_least(&npm("pkg"), 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(view.generation.value, 2);
    assert_eq!(
        latest(&reader).await.as_deref(),
        Some("2.0.0"),
        "the replica synced past the generation the read asked for",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_instance_reads_its_own_commits_from_its_replica() {
    let server = server().await;
    let database = server.instance(Some("own"), 3600);
    let metadata = views(&database);
    publish(&metadata, &["1.0.0"]).await;
    publish(&metadata, &["1.0.0", "2.0.0"]).await;
    assert_eq!(latest(&metadata).await.as_deref(), Some("2.0.0"));
    assert_eq!(database.namespace_generation("").await.unwrap(), 2);
    // A note edit advances no generation, and is still read back.
    let change = NoteChange { text: Some("edited\n".to_string()), principal: "bob".to_string() };
    assert!(
        database
            .set_version_note(&npm("pkg"), "", "2.0.0", change)
            .await
            .unwrap(),
    );
    let note = database
        .version_note(&npm("pkg"), "", "2.0.0")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.text.as_deref(), Some("edited\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replica_past_its_sync_interval_syncs_before_it_serves() {
    let server = server().await;
    let writer = views(&server.instance(None, 60));
    publish(&writer, &["1.0.0"]).await;
    let reader = views(&server.instance(Some("reader"), 1));
    assert!(latest(&reader).await.is_some());
    publish(&writer, &["1.0.0", "2.0.0"]).await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(latest(&reader).await.as_deref(), Some("2.0.0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_that_overtakes_a_sync_leaves_the_replica_stale() {
    use std::sync::atomic::Ordering;
    let server = server().await;
    let metadata = views(&server.instance(Some("own"), 3600));
    // The write leaves the replica stale, so the next view syncs it.
    publish(&metadata, &["1.0.0"]).await;
    server.primary.sync_stall.enabled.store(true, Ordering::SeqCst);
    let reader = metadata.clone();
    let read = tokio::spawn(async move { latest(&reader).await });
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        server.primary.sync_stall.started.notified(),
    )
    .await
    .expect("the view's sync reaches the primary");
    // Committed while the view's pull answers with the primary as it was.
    publish(&metadata, &["1.0.0", "2.0.0"]).await;
    read.await.unwrap();
    server.primary.sync_stall.enabled.store(false, Ordering::SeqCst);
    assert_eq!(latest(&metadata).await.as_deref(), Some("2.0.0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_storage_of_a_process_shares_one_database_handle() {
    let server = server().await;
    let settings = LibsqlSettings {
        url: format!("http://{}", server.address),
        auth_token: None,
        replica_path: Some(
            server.dir
                .path()
                .join("shared")
                .join("replica.db"),
        ),
        sync_interval_secs: Some(60),
        max_connections: None,
    };
    let config = pnpr_config::StorageConfig {
        hosted_dir: server.dir.path().join("storage"),
        cache_dir: server.dir.path().join("cache"),
        cache: pnpr_config::CacheConfig::default(),
        hosted_backend: pnpr_config::HostedStoreConfig::Fs,
        database: pnpr_config::DatabaseBackend::Libsql(settings),
    };
    let first = crate::Storage::from_config(&config).unwrap();
    let second = crate::Storage::from_config(&config).unwrap();
    assert!(Arc::ptr_eq(first.sql_database(), second.sql_database()));
}

/// The round trips each operation since the last call made to the primary,
/// without the `COMMIT` that ends a read of the primary, which is sent after
/// the read answers.
fn round_trips(server: &Server) -> Vec<Vec<String>> {
    server.primary.round_trips
        .take()
        .into_iter()
        .filter(|statements| statements != &["COMMIT".to_string()])
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_makes_two_round_trips_however_much_it_carries() {
    use crate::database::{
        BatchDocument,
        PublicationRequest,
        PublishNotes,
        ReleaseRecords,
        TagChange,
        VersionNote,
    };
    let server = server().await;
    let database = server.instance(None, 60);
    database.namespace_generation("").await.unwrap();
    let document = |name: &str, versions: &[&str]| {
        let mut document = packument(name, versions);
        document["dist-tags"]["next"] = Value::from(versions[0]);
        document["dist-tags"]["beta"] = Value::from(versions[1]);
        BatchDocument {
            ecosystem: Ecosystem::Npm,
            name: name.to_string(),
            bytes: serde_json::to_vec(&document).unwrap(),
            expected: None,
            principal: Some("alice".to_string()),
            records: ReleaseRecords::new(),
        }
    };
    let names = ["core", "widgets", "tools"];
    let versions = ["1.0.0", "1.1.0", "1.2.0", "2.0.0", "2.1.0"];
    let notes = PublishNotes {
        publication: Some("the first release\n".to_string()),
        versions: names
            .iter()
            .map(|name| VersionNote {
                ecosystem: Ecosystem::Npm,
                name: (*name).to_string(),
                version: "2.1.0".to_string(),
                text: "notes\n".to_string(),
            })
            .collect(),
    };
    let request = PublicationRequest {
        principal: "alice".to_string(),
        idempotency_key: "request:one".to_string(),
        request_digest: "one".to_string(),
        name: Some("first".to_string()),
        evidence: None,
    };
    round_trips(&server);
    let documents = names
        .iter()
        .map(|name| document(name, &versions))
        .collect();
    let committed = database
        .commit_publication("", documents, Vec::new(), notes, Some(request.clone()))
        .await
        .unwrap();
    assert_eq!(committed.publication, Some(1));
    let made = round_trips(&server);
    assert_eq!(made.len(), 2, "a publication of 3 packages of 5 versions each: {made:#?}");

    // A retry finds its outcome in the round trip that takes the lock.
    let replayed = database
        .commit_publication("", Vec::new(), Vec::new(), PublishNotes::default(), Some(request))
        .await
        .unwrap();
    assert!(replayed.replayed);
    let made = round_trips(&server);
    assert_eq!(made.len(), 2, "a replayed publication: {made:#?}");

    let metadata = views(&database);
    let change =
        TagChange { tag: "latest", target: Some("1.0.0"), principal: Some("bob"), expected: None };
    metadata
        .change_tag(&npm("core"), change)
        .await
        .unwrap();
    let made = round_trips(&server);
    assert_eq!(made.len(), 2, "a dist-tag move: {made:#?}");

    let change = NoteChange { text: Some("edited\n".to_string()), principal: "bob".to_string() };
    assert!(
        database
            .set_version_note(&npm("core"), "", "2.1.0", change)
            .await
            .unwrap(),
    );
    let made = round_trips(&server);
    assert_eq!(made.len(), 2, "a note edit: {made:#?}");

    assert!(
        metadata
            .read_view(&npm("core"))
            .await
            .unwrap()
            .is_some(),
    );
    let made = round_trips(&server);
    assert_eq!(made.len(), 2, "a view read that renders every version: {made:#?}");
    assert!(
        metadata
            .read_view(&npm("core"))
            .await
            .unwrap()
            .is_some(),
    );
    let made = round_trips(&server);
    assert_eq!(made.len(), 1, "a view read the cache answers: {made:#?}");

    assert!(matches!(
        metadata
            .remove_package(&npm("core"), &HostedDocumentVersion::Unversioned, None)
            .await
            .unwrap(),
        crate::database::sql::RemovedPackage::Removed(_),
    ));
    let made = round_trips(&server);
    assert_eq!(made.len(), 2, "a removal: {made:#?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unsynced_replica_reads_exact_versions_and_blobs_from_the_primary() {
    use super::{
        blobs::{
            id,
            tgz,
        },
        log::record_of,
    };
    use crate::database::{
        BatchDocument,
        BlobFence,
        BlobRef,
        HostedLookup,
        PublicationRequest,
        PublishNotes,
        ReleaseRecords,
    };

    let server = server().await;
    let writer = server.instance(None, 60);
    let (one, two) = (id(b"one"), id(b"two"));
    let (record_v1, record_v2) = (record_of("pkg", "1.0.0"), record_of("pkg", "2.0.0"));
    commit_version(&writer, &["1.0.0"], tgz("pkg", "1.0.0", &one, 1), &record_v1, "first").await;

    let reader_db = server.instance(Some("reader"), 3600);
    let reader = views(&reader_db);
    assert_eq!(latest(&reader).await.as_deref(), Some("1.0.0"));
    round_trips(&server);

    assert_eq!(
        reader
            .artifact_blob(&npm("pkg"), "pkg-1.0.0.tgz")
            .await
            .unwrap(),
        Some(BlobRef { id: one, incarnation: 1 }),
    );
    assert!(
        reader
            .read_version(&npm("pkg"), "1.0.0")
            .await
            .unwrap()
            .is_some(),
    );
    assert_eq!(
        reader
            .read_release_record(&npm("pkg"), "1.0.0", 0)
            .await
            .unwrap()
            .as_deref(),
        Some(record_v1.as_slice()),
    );
    assert!(
        reader_db
            .release_record_entry(&npm("pkg"), "", "1.0.0")
            .await
            .unwrap()
            .is_some(),
    );
    assert!(
        reader_db
            .publication("", "first")
            .await
            .unwrap()
            .is_some(),
    );
    assert!(round_trips(&server).is_empty(), "hits stay on the replica");

    let selects = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&selects);
    let missing = reader
        .lookup_in_view(&npm("pkg"), move |view| {
            counted.fetch_add(1, Ordering::SeqCst);
            let doc: Value = serde_json::from_slice(&view.bytes)?;
            Ok(doc["versions"].get("9.9.9").map(|_| ()))
        })
        .await
        .unwrap();
    assert_eq!(missing, HostedLookup::Missing);
    assert_eq!(selects.load(Ordering::SeqCst), 1);

    commit_version(
        &writer,
        &["1.0.0", "2.0.0"],
        tgz("pkg", "2.0.0", &two, 1),
        &record_v2,
        "second",
    )
    .await;
    round_trips(&server);

    assert_eq!(latest(&reader).await.as_deref(), Some("1.0.0"));
    assert!(round_trips(&server).is_empty(), "packument views stay on the replica");

    assert_eq!(
        reader
            .artifact_blob(&npm("pkg"), "pkg-2.0.0.tgz")
            .await
            .unwrap(),
        Some(BlobRef { id: two, incarnation: 1 }),
    );
    assert_eq!(round_trips(&server).len(), 1, "a blob miss reads the primary once");

    assert!(
        reader
            .read_version(&npm("pkg"), "2.0.0")
            .await
            .unwrap()
            .is_some(),
    );
    assert_eq!(
        reader
            .read_release_record(&npm("pkg"), "2.0.0", 0)
            .await
            .unwrap()
            .as_deref(),
        Some(record_v2.as_slice()),
    );
    assert!(
        reader_db
            .release_record_entry(&npm("pkg"), "", "2.0.0")
            .await
            .unwrap()
            .is_some(),
    );
    assert!(
        reader_db
            .publication("", "second")
            .await
            .unwrap()
            .is_some(),
    );
    let lookup = reader
        .lookup_in_view(&npm("pkg"), |view| {
            let doc: Value = serde_json::from_slice(&view.bytes)?;
            Ok(doc["versions"].get("2.0.0").map(|_| ()))
        })
        .await
        .unwrap();
    assert_eq!(lookup, HostedLookup::Found(()));

    round_trips(&server);
    assert_eq!(
        reader
            .artifact_blob(&npm("pkg"), "pkg-9.9.9.tgz")
            .await
            .unwrap(),
        None,
    );
    assert_eq!(round_trips(&server).len(), 1, "an absent blob reads the primary once");

    async fn commit_version(
        database: &Arc<SqlDatabase>,
        versions: &[&str],
        artifact: crate::database::ArtifactBlob,
        record: &[u8],
        publication_name: &str,
    ) {
        let expected = views(database)
            .read_for_update(&npm("pkg"))
            .await
            .unwrap()
            .map(|d| d.version);
        let latest_version = (*versions.last().unwrap()).to_string();
        let mut doc = packument("pkg", versions);
        for version in versions {
            doc["versions"][*version]["_archiveManifest"] = serde_json::json!({
                "profile": "npm-install-manifest/1",
                "packageJson": "sha512-x",
            });
        }
        let mut records = ReleaseRecords::new();
        records.insert(latest_version, record.to_vec());
        let document = BatchDocument {
            ecosystem: Ecosystem::Npm,
            name: "pkg".to_string(),
            bytes: serde_json::to_vec(&doc).unwrap(),
            expected,
            principal: Some("alice".to_string()),
            records,
        };
        let request = PublicationRequest {
            principal: "alice".to_string(),
            idempotency_key: format!("key:{publication_name}"),
            request_digest: publication_name.to_string(),
            name: Some(publication_name.to_string()),
            evidence: None,
        };
        let fence = BlobFence { artifacts: vec![artifact], references: Vec::new() };
        database
            .commit_fenced_publication(
                "",
                vec![document],
                Vec::new(),
                PublishNotes::default(),
                Some(request),
                fence,
            )
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn metadata_writes_and_reads_retry_when_the_primary_expires_or_drops_a_stream() {
    let server = server().await;
    let writer = server.instance(None, 60);
    let writer_views = views(&writer);

    // Schema initialization runs in a two-round-trip transaction on first use;
    // expiring its open stream before the DDL commit retries cleanly.
    server.primary.expire_next_stream();
    publish(&writer_views, &["1.0.0"]).await;
    assert_eq!(server.primary.stale_stream_rejections(), 1);
    assert_eq!(writer.namespace_generation("").await.unwrap(), 1);

    // Expiring (`STREAM_EXPIRED`) or dropping (`Received an invalid baton`)
    // a write's stream between its read batch and its commit batch reruns the
    // transaction once without sending a wasted `ROLLBACK` on the dead stream.
    server.primary.expire_next_stream();
    publish(&writer_views, &["1.0.0", "2.0.0"]).await;
    assert_eq!(server.primary.stale_stream_rejections(), 2);
    assert_eq!(writer.namespace_generation("").await.unwrap(), 2);

    server.primary.drop_next_stream();
    publish(&writer_views, &["1.0.0", "2.0.0", "3.0.0"]).await;
    assert_eq!(server.primary.stale_stream_rejections(), 3);
    assert_eq!(writer.namespace_generation("").await.unwrap(), 3);

    // Without `replicaPath`, a cold-cache view read takes two round trips on
    // the primary; losing the stream before the second batch retries cleanly.
    let expired_reader = server.instance(None, 60);
    assert_eq!(expired_reader.namespace_generation("").await.unwrap(), 3);
    server.primary.expire_next_stream();
    assert_eq!(latest(&views(&expired_reader)).await.as_deref(), Some("3.0.0"));
    assert_eq!(server.primary.stale_stream_rejections(), 4);

    let dropped_reader = server.instance(None, 60);
    assert_eq!(dropped_reader.namespace_generation("").await.unwrap(), 3);
    server.primary.drop_next_stream();
    assert_eq!(latest(&views(&dropped_reader)).await.as_deref(), Some("3.0.0"));
    assert_eq!(server.primary.stale_stream_rejections(), 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn write_does_not_replay_callback_after_an_earlier_batch_committed() {
    let server = server().await;
    let instance = server.instance(None, 60);
    publish(&views(&instance), &["1.0.0"]).await;
    assert_eq!(instance.namespace_generation("").await.unwrap(), 1);

    let adapter = Arc::new(LibsqlAdapter::new(server.settings(None, 60)));

    // A callback that already committed a transaction and then hits a stale
    // stream in a second transaction must surface the error rather than
    // replaying the first committed write.
    let (tx_res, tx_calls) =
        run_write_case(&adapter, &server.primary, committed_tx_then_expired_tx).await;
    let tx_err = tx_res.unwrap_err();
    assert!(pnpr_libsql::is_stale_stream(&tx_err), "{tx_err:?}");
    assert_eq!(tx_calls, 1);
    assert_eq!(server.primary.stale_stream_rejections(), 1);
    assert_eq!(instance.namespace_generation("").await.unwrap(), 11);

    // An autocommit write flushed in an earlier batch is equally irreversible.
    let (auto_res, auto_calls) =
        run_write_case(&adapter, &server.primary, flushed_autocommit_write_then_expired_tx).await;
    let auto_err = auto_res.unwrap_err();
    assert!(pnpr_libsql::is_stale_stream(&auto_err), "{auto_err:?}");
    assert_eq!(auto_calls, 1);
    assert_eq!(server.primary.stale_stream_rejections(), 2);
    assert_eq!(instance.namespace_generation("").await.unwrap(), 21);

    // An autocommit write held until `WriteTransaction::begin` shares its batch
    // with `BEGIN IMMEDIATE` and still commits before the transaction starts.
    let (batched_res, batched_calls) =
        run_write_case(&adapter, &server.primary, batched_autocommit_write_then_expired_tx).await;
    let batched_err = batched_res.unwrap_err();
    assert!(pnpr_libsql::is_stale_stream(&batched_err), "{batched_err:?}");
    assert_eq!(batched_calls, 1);
    assert_eq!(server.primary.stale_stream_rejections(), 3);
    assert_eq!(instance.namespace_generation("").await.unwrap(), 31);

    // A multi-statement `execute_batch` script that commits a write before
    // opening another transaction is also irreversible.
    let (script_res, script_calls) =
        run_write_case(&adapter, &server.primary, script_commit_then_expired_tx).await;
    let script_err = script_res.unwrap_err();
    assert!(pnpr_libsql::is_stale_stream(&script_err), "{script_err:?}");
    assert_eq!(script_calls, 1);
    assert_eq!(server.primary.stale_stream_rejections(), 4);
    assert_eq!(instance.namespace_generation("").await.unwrap(), 41);

    // A read-only `SELECT` in autocommit mode makes no durable change, so a
    // stale stream in the transaction after it still replays the callback.
    let (retry_res, retry_calls) =
        run_write_case(&adapter, &server.primary, read_then_write_with_first_attempt_expired).await;
    retry_res.unwrap();
    assert_eq!(retry_calls, 2);
    assert_eq!(server.primary.stale_stream_rejections(), 5);
    assert_eq!(instance.namespace_generation("").await.unwrap(), 42);
}

async fn run_write_case(
    adapter: &Arc<LibsqlAdapter>,
    primary: &Arc<Primary>,
    case: fn(&LibsqlAdapter, &Primary, &AtomicUsize) -> pnpr_error::Result<()>,
) -> (pnpr_error::Result<()>, usize) {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_run = Arc::clone(&calls);
    let adapter = Arc::clone(adapter);
    let primary = Arc::clone(primary);
    let result = tokio::task::spawn_blocking(move || case(&adapter, &primary, &calls_run))
        .await
        .unwrap();
    (result, calls.load(Ordering::SeqCst))
}

fn script_commit_then_expired_tx(
    adapter: &LibsqlAdapter,
    primary: &Primary,
    calls: &AtomicUsize,
) -> pnpr_error::Result<()> {
    adapter.write(&mut |connection| {
        calls.fetch_add(1, Ordering::SeqCst);
        connection.execute_batch(
            "BEGIN; UPDATE namespaces SET generation = generation + 10 WHERE namespace = ''; COMMIT; BEGIN",
        )?;
        primary.expire_next_stream();
        connection.execute(
            "UPDATE namespaces SET generation = generation + 1 WHERE namespace = ''",
            &[],
        )?;
        connection.commit()
    })
}

fn committed_tx_then_expired_tx(
    adapter: &LibsqlAdapter,
    primary: &Primary,
    calls: &AtomicUsize,
) -> pnpr_error::Result<()> {
    adapter.write(&mut |connection| {
        calls.fetch_add(1, Ordering::SeqCst);
        let first = WriteTransaction::begin(connection)?;
        first.execute(
            "UPDATE namespaces SET generation = generation + 10 WHERE namespace = ''",
            &[],
        )?;
        first.commit()?;
        let second = WriteTransaction::begin(connection)?;
        second.query("SELECT generation FROM namespaces WHERE namespace = ''", &[])?;
        primary.expire_next_stream();
        second.execute(
            "UPDATE namespaces SET generation = generation + 1 WHERE namespace = ''",
            &[],
        )?;
        second.commit()
    })
}

fn flushed_autocommit_write_then_expired_tx(
    adapter: &LibsqlAdapter,
    primary: &Primary,
    calls: &AtomicUsize,
) -> pnpr_error::Result<()> {
    adapter.write(&mut |connection| {
        calls.fetch_add(1, Ordering::SeqCst);
        connection.execute(
            "UPDATE namespaces SET generation = generation + 10 WHERE namespace = ''",
            &[],
        )?;
        connection.query("SELECT generation FROM namespaces WHERE namespace = ''", &[])?;
        let second = WriteTransaction::begin(connection)?;
        second.query("SELECT generation FROM namespaces WHERE namespace = ''", &[])?;
        primary.drop_next_stream();
        second.execute(
            "UPDATE namespaces SET generation = generation + 1 WHERE namespace = ''",
            &[],
        )?;
        second.commit()
    })
}

fn batched_autocommit_write_then_expired_tx(
    adapter: &LibsqlAdapter,
    primary: &Primary,
    calls: &AtomicUsize,
) -> pnpr_error::Result<()> {
    adapter.write(&mut |connection| {
        calls.fetch_add(1, Ordering::SeqCst);
        connection.execute(
            "UPDATE namespaces SET generation = generation + 10 WHERE namespace = ''",
            &[],
        )?;
        let tx = WriteTransaction::begin(connection)?;
        tx.query("SELECT generation FROM namespaces WHERE namespace = ''", &[])?;
        primary.expire_next_stream();
        tx.execute("UPDATE namespaces SET generation = generation + 1 WHERE namespace = ''", &[])?;
        tx.commit()
    })
}

fn read_then_write_with_first_attempt_expired(
    adapter: &LibsqlAdapter,
    primary: &Primary,
    calls: &AtomicUsize,
) -> pnpr_error::Result<()> {
    adapter.write(&mut |connection| {
        let attempt = calls.fetch_add(1, Ordering::SeqCst);
        connection.query("SELECT generation FROM namespaces WHERE namespace = ''", &[])?;

        let tx = WriteTransaction::begin(connection)?;
        tx.query("SELECT generation FROM namespaces WHERE namespace = ''", &[])?;
        if attempt == 0 {
            primary.expire_next_stream();
        }
        tx.execute("UPDATE namespaces SET generation = generation + 1 WHERE namespace = ''", &[])?;
        tx.commit()
    })
}
