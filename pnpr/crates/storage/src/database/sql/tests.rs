//! Conformance tests shared by every SQL metadata adapter.

#[macro_use]
mod conformance;
mod batched_reads;
mod blobs;
mod cdn;
mod concurrency;
mod ecosystems;
mod grants;
#[cfg(feature = "backend-libsql")]
mod libsql;
mod log;
#[cfg(any(feature = "backend-postgres", feature = "backend-mysql"))]
mod network_cleanup;
mod notes;
mod nul_text;
mod payload_benchmark;
#[cfg(feature = "backend-postgres")]
mod postgres_locks;
#[cfg(feature = "backend-postgres")]
mod postgres_schemas;
mod publications;
mod reclaims;
mod records;
mod registry_graph;
mod schema;
mod schema_monitor;
mod sessions;
mod staged_failure;
#[cfg(any(feature = "backend-postgres", feature = "backend-mysql"))]
mod startup_timeout;
mod teams;
mod timestamps;

use crate::{
    DocumentWrite,
    HostedDocumentVersion,
    Storage,
    database::{
        Generation,
        RenderStats,
        TagChange,
        TagUpdate,
    },
};
use pnpr_config::{
    DatabaseBackend,
    HostedStoreConfig,
    StorageConfig,
};
use pnpr_error::RegistryError;
use pnpr_package_name::{
    CanonicalPackageName,
    Ecosystem,
};
use serde_json::{
    Value,
    json,
};
#[cfg(feature = "backend-libsql")]
use std::sync::atomic::{
    AtomicUsize,
    Ordering,
};
use tempfile::TempDir;

/// A database under test. Every [`storage`] of it is another pnpr
/// instance on the same database.
pub(super) struct Db {
    tmp: TempDir,
    adapter: Adapter,
    /// Instances opened so far, each with a replica of its own.
    #[cfg(feature = "backend-libsql")]
    instances: AtomicUsize,
}

enum Adapter {
    #[cfg(any(feature = "backend-postgres", feature = "backend-mysql"))]
    Network(pnpr_config::SqlBackendSettings),
    Sqlite,
    #[cfg(feature = "backend-libsql")]
    Libsql {
        server: libsql::Server,
        /// Whether each instance reads through an embedded replica.
        replica: bool,
    },
}

impl Db {
    pub(super) fn sql<'sql>(
        &self,
        embedded: &'sql str,
        postgres: &'sql str,
        mysql: &'sql str,
    ) -> &'sql str {
        let _ = (postgres, mysql);
        match &self.adapter {
            #[cfg(any(feature = "backend-postgres", feature = "backend-mysql"))]
            Adapter::Network(settings) => {
                if settings.url.starts_with("mysql:") {
                    mysql
                } else {
                    postgres
                }
            }
            _ => embedded,
        }
    }

    #[cfg(any(feature = "backend-postgres", feature = "backend-mysql"))]
    pub(super) async fn network(variable: &str) -> Self {
        let url = std::env::var(variable).expect("network database URL is required");
        let tmp = TempDir::new().unwrap();
        let name = format!(
            "metadata_{}",
            tmp.path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .replace(['.', '-'], "")
                .to_ascii_lowercase(),
        );

        #[cfg(feature = "backend-postgres")]
        if variable == "PNPR_TEST_POSTGRES_URL" {
            let pool = sqlx::PgPool::connect(&url).await.unwrap();
            sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
                .execute(&pool)
                .await
                .unwrap();
            pool.close().await;
        }
        #[cfg(feature = "backend-mysql")]
        if variable == "PNPR_TEST_MYSQL_URL" {
            let pool = sqlx::MySqlPool::connect(&url).await.unwrap();
            sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
                .execute(&pool)
                .await
                .unwrap();
            pool.close().await;
        }
        let database_url = format!("{}/{name}", url.rsplit_once('/').unwrap().0);
        let settings = pnpr_config::SqlBackendSettings {
            url: database_url,
            max_connections: Some(4),
            timeout: std::time::Duration::from_secs(30),
            startup_timeout: std::time::Duration::from_mins(1),
        };
        Self::new(tmp, Adapter::Network(settings))
    }

    pub(super) fn sqlite() -> Self {
        Self::new(TempDir::new().unwrap(), Adapter::Sqlite)
    }

    #[cfg(feature = "backend-libsql")]
    pub(super) async fn libsql(replica: bool) -> Self {
        let server = libsql::server().await;
        Self::new(TempDir::new().unwrap(), Adapter::Libsql { server, replica })
    }

    /// A connection to the database that skips the schema check, as an
    /// operator's own client would be.
    pub(super) fn adapter(&self) -> Box<dyn super::adapter::Adapter> {
        match &self.adapter {
            #[cfg(any(feature = "backend-postgres", feature = "backend-mysql"))]
            Adapter::Network(settings) => super::network::adapter(settings).unwrap(),
            Adapter::Sqlite => {
                Box::new(super::sqlite::SqliteAdapter::open(&sqlite_path(&self.tmp)).unwrap())
            }
            #[cfg(feature = "backend-libsql")]
            Adapter::Libsql { server, .. } => {
                Box::new(super::libsql::LibsqlAdapter::new(server.settings(None, 3600)))
            }
        }
    }

    /// The connection of another pnpr instance on the database. On libSQL
    /// with replicas it reads through a replica of its own, as an instance
    /// of [`storage`] does.
    pub(super) fn instance_adapter(&self) -> Box<dyn super::adapter::Adapter> {
        match &self.adapter {
            #[cfg(feature = "backend-libsql")]
            Adapter::Libsql { server, replica: true } => {
                let instance = self.instances.fetch_add(1, Ordering::SeqCst);
                let replica = format!("instance-{instance}");
                Box::new(super::libsql::LibsqlAdapter::new(server.settings(Some(&replica), 3600)))
            }
            _ => self.adapter(),
        }
    }

    fn new(tmp: TempDir, adapter: Adapter) -> Self {
        Self {
            tmp,
            adapter,
            #[cfg(feature = "backend-libsql")]
            instances: AtomicUsize::new(0),
        }
    }
}

pub(super) fn config(tmp: &TempDir) -> StorageConfig {
    StorageConfig {
        hosted_dir: tmp.path().join("storage"),
        cache_dir: tmp.path().join("cache"),
        cache: pnpr_config::CacheConfig::default(),
        hosted_backend: HostedStoreConfig::Fs,
        database: DatabaseBackend::Sqlite(sqlite_path(tmp)),
    }
}

fn sqlite_path(tmp: &TempDir) -> std::path::PathBuf {
    tmp.path().join("metadata.sqlite")
}

/// Another pnpr instance on `db`, with a database handle of its own. A
/// libSQL instance with a replica syncs it at startup, and afterwards only
/// when a read must see more than it holds.
pub(super) fn storage(db: &Db) -> Storage {
    match &db.adapter {
        #[cfg(any(feature = "backend-postgres", feature = "backend-mysql"))]
        Adapter::Network(settings) => {
            let config = config(&db.tmp);
            Storage::from_parts(
                std::sync::Arc::new(crate::local_store::Store::new(config.hosted_dir)),
                crate::local_store::Store::new(config.cache_dir),
                std::sync::Arc::new(super::SqlDatabase::open_network(settings).unwrap()),
            )
        }
        Adapter::Sqlite => Storage::from_config(&config(&db.tmp)).unwrap(),
        #[cfg(feature = "backend-libsql")]
        Adapter::Libsql { server, replica } => {
            let instance = db.instances.fetch_add(1, Ordering::SeqCst);
            let replica = replica.then(|| format!("instance-{instance}"));
            let config = config(&db.tmp);
            Storage::from_parts(
                std::sync::Arc::new(crate::local_store::Store::new(config.hosted_dir)),
                crate::local_store::Store::new(config.cache_dir),
                server.instance(replica.as_deref(), 3600),
            )
        }
    }
}

pub(super) fn npm(name: &str) -> CanonicalPackageName {
    CanonicalPackageName::parse(name, Ecosystem::Npm).unwrap()
}

/// A packument of `name` with one manifest per version, `latest` on the last.
pub(super) fn packument(name: &str, versions: &[&str]) -> Value {
    let manifests: serde_json::Map<String, Value> = versions
        .iter()
        .map(|version| {
            let manifest = json!({
                "name": name,
                "version": version,
                "readme": format!("# {name} {version}"),
                "dist": { "integrity": format!("sha512-{version}"), "tarball": "t.tgz" },
            });
            ((*version).to_string(), manifest)
        })
        .collect();
    let mut time =
        json!({ "created": "2026-01-01T00:00:00.000Z", "modified": "2026-01-02T00:00:00.000Z" });
    for version in versions {
        time[*version] = json!("2026-01-01T00:00:00.000Z");
    }
    json!({
        "name": name,
        "description": "a package",
        "dist-tags": versions.last().map(|version| json!({ "latest": version })).unwrap_or_else(|| json!({})),
        "versions": manifests,
        "time": time,
        "maintainers": [{ "name": "someone", "userId": "u-someone" }],
    })
}

pub(super) async fn write(storage: &Storage, name: &str, document: &Value) -> DocumentWrite {
    try_write(storage, name, document).await.unwrap()
}

pub(super) async fn try_write(
    storage: &Storage,
    name: &str,
    document: &Value,
) -> pnpr_error::Result<DocumentWrite> {
    let current = storage
        .read_hosted_document_for_update(&npm(name))
        .await
        .unwrap();
    let version = match current {
        Some(doc) => Some(doc.version),
        None => storage
            .read_tombstone(&npm(name))
            .await
            .unwrap()
            .map(|tombstone| HostedDocumentVersion::Tombstone(tombstone.maintainers)),
    };
    let bytes = serde_json::to_vec(document).unwrap();
    storage.write_hosted_document_if_current(&npm(name), &bytes, version.as_ref(), None).await
}

pub(super) async fn read(storage: &Storage, name: &str) -> Value {
    let bytes = storage
        .read_hosted_document(&npm(name))
        .await
        .unwrap()
        .expect("document stored");
    serde_json::from_slice(&bytes).unwrap()
}

pub(super) async fn generation(storage: &Storage, name: &str) -> Option<Generation> {
    storage
        .read_hosted_package_view(&npm(name))
        .await
        .unwrap()
        .map(|view| view.generation)
}

fn stats(storage: &Storage) -> RenderStats {
    storage.sql_database().render_stats()
}

async fn a_packument_reads_back_as_written(db: Db) {
    let storage = storage(&db);
    let mut document = packument("pkg", &["1.0.0", "1.1.0"]);
    document["versions"]["1.0.0"]["deprecated"] = json!("use 1.1.0");
    document["time"]["0.9.0"] = json!("2025-01-01T00:00:00.000Z");
    assert_eq!(write(&storage, "pkg", &document).await, DocumentWrite::Written);
    assert_eq!(read(&storage, "pkg").await, document);
    assert_eq!(storage.hosted_package_names().await.unwrap(), vec!["pkg".to_string()]);
}

async fn an_accepted_version_cannot_change(db: Db) {
    let storage = storage(&db);
    let document = packument("pkg", &["1.0.0"]);
    write(&storage, "pkg", &document).await;
    let mut changed = document.clone();
    changed["versions"]["1.0.0"]["dependencies"] = json!({ "evil": "1.0.0" });
    let current = storage
        .read_hosted_document_for_update(&npm("pkg"))
        .await
        .unwrap()
        .unwrap();
    let err = storage
        .write_hosted_document_if_current(
            &npm("pkg"),
            &serde_json::to_vec(&changed).unwrap(),
            Some(&current.version),
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, RegistryError::VersionAlreadyPublished { .. }), "{err:?}");
    assert_eq!(read(&storage, "pkg").await, document);
}

async fn an_archive_manifest_record_is_the_accepted_interpretation(db: Db) {
    let storage = storage(&db);
    let mut document = packument("pkg", &["1.0.0", "1.1.0"]);
    let record = json!({
        "profile": "npm-install-manifest/1",
        "packageJson": "sha512-manifest",
        "npmShrinkwrap": "sha512-shrinkwrap",
    });
    document["versions"]["1.1.0"]["_archiveManifest"] = record.clone();
    write(&storage, "pkg", &document).await;

    let rows = accepted_manifests(&storage).await;
    let [(_, unverified_profile, unverified_inputs, _), (_, profile, inputs, manifest)] =
        rows.as_slice()
    else {
        panic!("two accepted manifests: {rows:?}");
    };
    assert_eq!((unverified_profile.as_str(), unverified_inputs.as_str()), ("submitted", "{}"));
    assert_eq!(profile, "npm-install-manifest/1");
    assert_eq!(
        serde_json::from_str::<Value>(inputs).unwrap(),
        json!({ "packageJson": "sha512-manifest", "npmShrinkwrap": "sha512-shrinkwrap" }),
    );
    assert!(!manifest.contains("_archiveManifest"), "{manifest}");
    assert_eq!(read(&storage, "pkg").await, document);

    let mut changed = document.clone();
    changed["versions"]["1.1.0"]["_archiveManifest"]["packageJson"] = json!("sha512-other");
    let err = try_write(&storage, "pkg", &changed).await.unwrap_err();
    assert!(matches!(err, RegistryError::VersionAlreadyPublished { .. }), "{err:?}");
    let mut dropped = document.clone();
    dropped["versions"]["1.1.0"]
        .as_object_mut()
        .unwrap()
        .shift_remove("_archiveManifest");
    let err = try_write(&storage, "pkg", &dropped).await.unwrap_err();
    assert!(matches!(err, RegistryError::VersionAlreadyPublished { .. }), "{err:?}");
}

async fn an_archive_manifest_record_must_name_a_profile(db: Db) {
    let storage = storage(&db);
    for record in [
        json!("npm-install-manifest/1"),
        json!({ "packageJson": "sha512-a" }),
        json!({
            "profile": "submitted"
        }),
    ] {
        let mut document = packument("pkg", &["1.0.0"]);
        document["versions"]["1.0.0"]["_archiveManifest"] = record;
        let err = try_write(&storage, "pkg", &document).await.unwrap_err();
        assert!(matches!(err, RegistryError::BadRequest { .. }), "{err:?}");
    }
}

/// The version, profile, inputs, and manifest of each accepted manifest, as
/// the primary holds them.
async fn accepted_manifests(storage: &Storage) -> Vec<(String, String, String, String)> {
    let metadata = std::sync::Arc::clone(storage.sql_database());
    tokio::task::spawn_blocking(move || {
        let mut rows = Vec::new();
        metadata.adapter
            .write(&mut |connection| {
                rows = connection
                    .query(
                        "SELECT version, profile, inputs, manifest FROM npm_accepted_manifests
                         ORDER BY version",
                        &[],
                    )?
                    .into_iter()
                    .map(|mut row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
                    .collect::<pnpr_error::Result<_>>()?;
                Ok(())
            })
            .unwrap();
        rows
    })
    .await
    .unwrap()
}

async fn an_identical_write_commits_no_generation(db: Db) {
    let storage = storage(&db);
    let document = packument("pkg", &["1.0.0"]);
    write(&storage, "pkg", &document).await;
    let first = generation(&storage, "pkg").await;
    assert_eq!(write(&storage, "pkg", &document).await, DocumentWrite::Written);
    assert_eq!(generation(&storage, "pkg").await, first);
}

async fn generations_advance_per_namespace(db: Db) {
    let storage = storage(&db);
    let ns_a = storage.for_hosted("ns-a", Ecosystem::Npm);
    let ns_b = storage.for_hosted("ns-b", Ecosystem::Npm);
    write(&ns_a, "one", &packument("one", &["1.0.0"])).await;
    write(&ns_a, "two", &packument("two", &["1.0.0"])).await;
    write(&ns_b, "one", &packument("one", &["1.0.0"])).await;
    let token =
        |namespace: &str, value| Some(Generation { namespace: namespace.to_string(), value });
    assert_eq!(generation(&ns_a, "one").await, token("ns-a", 1));
    assert_eq!(generation(&ns_a, "two").await, token("ns-a", 2));
    assert_eq!(generation(&ns_b, "one").await, token("ns-b", 1));
    assert_eq!(token("ns-b", 1).unwrap().to_string(), "ns-b:1");
    assert!(
        ns_a.read_hosted_document(&npm("other")).await
            .unwrap()
            .is_none(),
    );
}

async fn a_write_from_a_stale_read_conflicts(db: Db) {
    let storage = storage(&db);
    let mut initial = packument("pkg", &["1.0.0"]);
    initial["maintainers"] = json!([{ "name": "alice", "userId": "alice" }]);
    write(&storage, "pkg", &initial).await;
    let stale = storage
        .read_hosted_document_for_update(&npm("pkg"))
        .await
        .unwrap()
        .unwrap();
    let mut second = packument("pkg", &["1.0.0", "2.0.0"]);
    second["maintainers"] = json!([{ "name": "alice", "userId": "alice" }]);
    write(&storage, "pkg", &second).await;
    let stale_tag = TagChange {
        tag: "next",
        target: Some("2.0.0"),
        principal: Some("alice"),
        expected: Some(&stale.version),
    };
    assert_eq!(
        storage
            .change_dist_tag(&npm("pkg"), stale_tag)
            .await
            .unwrap(),
        TagUpdate::Conflict,
    );
    assert_eq!(
        storage
            .remove_package_if_current(&npm("pkg"), &stale.version, Some("alice"))
            .await
            .unwrap(),
        crate::PackageRemoval::Conflict,
    );
    let mut third = packument("pkg", &["1.0.0", "2.0.0", "3.0.0"]);
    third["maintainers"] = json!([{ "name": "alice", "userId": "alice" }]);
    let bytes = serde_json::to_vec(&third).unwrap();
    let outcome = storage
        .write_hosted_document_if_current(&npm("pkg"), &bytes, Some(&stale.version), None)
        .await
        .unwrap();
    assert_eq!(outcome, DocumentWrite::Conflict);
    let absent = storage
        .write_hosted_document_if_current(&npm("pkg"), &bytes, None, None)
        .await
        .unwrap();
    assert_eq!(absent, DocumentWrite::Conflict);
    let any = Some(&HostedDocumentVersion::Unversioned);
    let unconditional =
        storage.write_hosted_document_if_current(&npm("pkg"), &bytes, any, None).await;
    assert_eq!(unconditional.unwrap(), DocumentWrite::Written);

    // Once removed, a tombstone blocks Expected::Absent and a mismatched
    // Expected::Tombstone, and admits only the matching Tombstone.
    let current = storage
        .read_hosted_document_for_update(&npm("pkg"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        storage
            .remove_package_if_current(&npm("pkg"), &current.version, Some("alice"))
            .await
            .unwrap(),
        crate::PackageRemoval::Removed,
    );
    assert_eq!(
        storage
            .remove_package_if_current(&npm("pkg"), &current.version, Some("alice"))
            .await
            .unwrap(),
        crate::PackageRemoval::NotFound,
    );
    let reclaimed = serde_json::to_vec(&packument("pkg", &["4.0.0"])).unwrap();
    assert_eq!(
        storage
            .write_hosted_document_if_current(&npm("pkg"), &reclaimed, None, None)
            .await
            .unwrap(),
        DocumentWrite::Conflict,
    );
    let wrong_tombstone = HostedDocumentVersion::Tombstone(vec!["bob".to_string()]);
    assert_eq!(
        storage
            .write_hosted_document_if_current(
                &npm("pkg"),
                &reclaimed,
                Some(&wrong_tombstone),
                None,
            )
            .await
            .unwrap(),
        DocumentWrite::Conflict,
    );
    let unclaimed = serde_json::to_vec(&packument("unclaimed", &["1.0.0"])).unwrap();
    assert_eq!(
        storage
            .write_hosted_document_if_current(
                &npm("unclaimed"),
                &unclaimed,
                Some(&wrong_tombstone),
                None,
            )
            .await
            .unwrap(),
        DocumentWrite::Conflict,
    );
    let matching_tombstone = HostedDocumentVersion::Tombstone(vec!["alice".to_string()]);
    assert_eq!(
        storage
            .write_hosted_document_if_current(
                &npm("pkg"),
                &reclaimed,
                Some(&matching_tombstone),
                None,
            )
            .await
            .unwrap(),
        DocumentWrite::Written,
    );
}

async fn a_tag_change_reuses_every_fragment(db: Db) {
    let storage = storage(&db);
    write(&storage, "pkg", &packument("pkg", &["1.0.0", "1.1.0", "2.0.0"])).await;
    read(&storage, "pkg").await;
    assert_eq!(stats(&storage).fragments_rendered, 3);
    let change =
        TagChange { tag: "next", target: Some("2.0.0"), principal: Some("alice"), expected: None };
    let update = storage
        .change_dist_tag(&npm("pkg"), change)
        .await
        .unwrap();
    let generation_after = generation(&storage, "pkg").await;
    assert_eq!(update, TagUpdate::Committed { generation: generation_after, moved: true });
    let document = read(&storage, "pkg").await;
    assert_eq!(document["dist-tags"], json!({ "latest": "2.0.0", "next": "2.0.0" }));
    let stats = stats(&storage);
    assert_eq!(stats.fragments_rendered, 3, "{stats:?}");
    assert_eq!(stats.fragments_reused, 3, "{stats:?}");
    assert_eq!(stats.views_assembled, 2, "{stats:?}");
}

async fn a_deprecation_rerenders_one_fragment(db: Db) {
    let storage = storage(&db);
    let mut document = packument("pkg", &["1.0.0", "2.0.0"]);
    write(&storage, "pkg", &document).await;
    read(&storage, "pkg").await;
    document = read(&storage, "pkg").await;
    assert_eq!(stats(&storage).views_reused, 1);
    document["versions"]["1.0.0"]["deprecated"] = json!("old");
    write(&storage, "pkg", &document).await;
    assert_eq!(read(&storage, "pkg").await["versions"]["1.0.0"]["deprecated"], "old");
    assert_eq!(stats(&storage).fragments_rendered, 3);
    document["versions"]["1.0.0"]
        .as_object_mut()
        .unwrap()
        .remove("deprecated");
    write(&storage, "pkg", &document).await;
    assert!(read(&storage, "pkg").await["versions"]["1.0.0"].get("deprecated").is_none());
}

async fn a_version_reads_without_the_package_view(db: Db) {
    let storage = storage(&db);
    let mut document = packument("pkg", &["1.0.0", "2.0.0"]);
    document["versions"]["1.0.0"]["_archiveManifest"] =
        json!({ "profile": "npm-install-manifest/1", "packageJson": "sha512-input" });
    write(&storage, "pkg", &document).await;
    let read_version = async |version| {
        let manifest = storage
            .read_hosted_version(&npm("pkg"), version)
            .await
            .unwrap()?;
        Some(serde_json::from_str::<Value>(&manifest).unwrap())
    };
    let mut expected = document["versions"]["1.0.0"].clone();
    expected
        .as_object_mut()
        .unwrap()
        .remove("readme");
    assert_eq!(read_version("1.0.0").await, Some(expected.clone()));
    assert_eq!(read_version("3.0.0").await, None);
    assert_eq!(read_version("latest").await, None);
    let rendered = stats(&storage);
    assert_eq!((rendered.fragments_rendered, rendered.views_assembled), (1, 0), "{rendered:?}");
    // A deprecation is not part of the version's accepted manifest, so it
    // neither shows nor renders the fragment again.
    document = read(&storage, "pkg").await;
    document["versions"]["1.0.0"]["deprecated"] = json!("old");
    write(&storage, "pkg", &document).await;
    assert_eq!(read_version("1.0.0").await, Some(expected));
    let reused = stats(&storage);
    assert_eq!(reused.fragments_reused, 1, "{reused:?}");
}

async fn tag_moves_are_recorded(db: Db) {
    let storage = storage(&db);
    let mut document = packument("pkg", &["1.0.0", "2.0.0"]);
    document["dist-tags"]["next"] = json!("2.0.0");
    let published = serde_json::to_vec(&document).unwrap();
    storage
        .write_hosted_document_if_current(&npm("pkg"), &published, None, Some("carol"))
        .await
        .unwrap();
    let set =
        TagChange { tag: "next", target: Some("1.0.0"), principal: Some("alice"), expected: None };
    storage
        .change_dist_tag(&npm("pkg"), set)
        .await
        .unwrap();
    let unchanged = storage
        .change_dist_tag(&npm("pkg"), set)
        .await
        .unwrap();
    let remove = TagChange { tag: "next", target: None, principal: Some("bob"), expected: None };
    storage
        .change_dist_tag(&npm("pkg"), remove)
        .await
        .unwrap();
    let history = storage
        .sql_database()
        .tag_history(&npm("pkg"), "", "next")
        .await
        .unwrap();
    let moves: Vec<_> = history
        .iter()
        .map(|entry| {
            (entry.previous.as_deref(), entry.target.as_deref(), entry.principal.as_deref())
        })
        .collect();
    assert_eq!(
        moves,
        [
            (None, Some("2.0.0"), Some("carol")),
            (Some("2.0.0"), Some("1.0.0"), Some("alice")),
            (Some("1.0.0"), None, Some("bob")),
        ],
    );
    let generation = Some(Generation { namespace: String::new(), value: 2 });
    assert_eq!(unchanged, TagUpdate::Committed { generation, moved: false });
    let missing = storage
        .change_dist_tag(&npm("absent"), set)
        .await
        .unwrap();
    assert_eq!(missing, TagUpdate::NotFound);
}

async fn invalid_document_tags_leave_metadata_unchanged(db: Db) {
    let storage = storage(&db);
    write(&storage, "pkg", &packument("pkg", &["1.0.0", "2.0.0"])).await;
    let before = read(&storage, "pkg").await;
    let generation_before = generation(&storage, "pkg").await;
    for tags in [
        json!({ "latest": "2.0.0", "ghost": "9.9.9" }),
        json!({ "latest": "not a version" }),
        json!({ "latest": "2.0.0", "1.x": "2.0.0" }),
        json!({ "next": "2.0.0" }),
        json!({ "latest": "1.0.0" }),
    ] {
        let mut document = packument("pkg", &["2.0.0"]);
        document["dist-tags"] = tags;
        let bytes = serde_json::to_vec(&document).unwrap();
        let expected = Some(&HostedDocumentVersion::Unversioned);
        let error = storage
            .write_hosted_document_if_current(&npm("pkg"), &bytes, expected, None)
            .await
            .unwrap_err();
        assert!(matches!(error, RegistryError::BadRequest { .. }), "{error:?}");
        assert_eq!(generation(&storage, "pkg").await, generation_before);
        assert_eq!(read(&storage, "pkg").await, before);
    }
    write(&storage, "pkg", &packument("pkg", &["2.0.0", "3.0.0"])).await;
    assert_eq!(read(&storage, "pkg").await["dist-tags"]["latest"], "3.0.0");
    write(&storage, "pkg", &packument("pkg", &[])).await;
}

async fn invalid_tag_changes_leave_metadata_unchanged(db: Db) {
    let storage = storage(&db);
    write(&storage, "pkg", &packument("pkg", &["1.0.0", "2.0.0"])).await;
    write(&storage, "pkg", &packument("pkg", &["2.0.0"])).await;
    let before = read(&storage, "pkg").await;
    let generation_before = generation(&storage, "pkg").await;
    for (tag, target) in [
        ("ghost", Some("9.9.9")),
        ("junk", Some("not a version")),
        ("removed", Some("1.0.0")),
        ("latest", Some("9.9.9")),
        ("latest", None),
    ] {
        let change = TagChange { tag, target, principal: None, expected: None };
        let error = storage
            .change_dist_tag(&npm("pkg"), change)
            .await
            .unwrap_err();
        assert!(matches!(error, RegistryError::BadRequest { .. }), "{error:?}");
        assert_eq!(generation(&storage, "pkg").await, generation_before);
        assert_eq!(read(&storage, "pkg").await, before);
        let history = storage
            .sql_database()
            .tag_history(&npm("pkg"), "", tag)
            .await
            .unwrap();
        if tag != "latest" {
            assert!(history.is_empty());
        }
    }
    write(&storage, "pkg", &packument("pkg", &[])).await;
    let remove = TagChange { tag: "latest", target: None, principal: None, expected: None };
    assert!(
        storage
            .change_dist_tag(&npm("pkg"), remove)
            .await
            .is_ok(),
    );
}

async fn removing_versions_and_packages(db: Db) {
    let storage = storage(&db);
    let packument_with_dependents = |versions: &[&str]| {
        let mut document = packument("pkg", versions);
        for version in versions {
            document["versions"][version]["deprecated"] = json!("old");
            document["versions"][version]["_archiveManifest"] =
                json!({ "profile": "npm-install-manifest/1", "packageJson": "sha512-x" });
        }
        document
    };
    let mut records = crate::database::ReleaseRecords::new();
    for version in ["1.0.0", "2.0.0"] {
        records.insert(version.to_string(), log::record_of("pkg", version));
    }
    let initial = crate::database::BatchDocument {
        ecosystem: Ecosystem::Npm,
        name: "pkg".to_string(),
        bytes: serde_json::to_vec(&packument_with_dependents(&["1.0.0", "2.0.0"])).unwrap(),
        expected: None,
        principal: None,
        records,
    };
    let fence = crate::database::BlobFence {
        artifacts: vec![
            blobs::tgz("pkg", "1.0.0", &blobs::id(b"1.0.0"), 1),
            blobs::tgz("pkg", "2.0.0", &blobs::id(b"2.0.0"), 1),
        ],
        references: Vec::new(),
    };
    storage
        .sql_database()
        .commit_fenced_publication(
            "",
            vec![initial],
            Vec::new(),
            crate::database::PublishNotes::default(),
            None,
            fence,
        )
        .await
        .unwrap();
    let version_tables = [
        "artifact_blobs",
        "npm_release_records",
        "npm_accepted_manifests",
        "npm_readmes",
        "npm_annotations",
        "npm_versions",
    ];
    for table in version_tables {
        assert_eq!(row_count(&storage, table).await, 2, "{table}");
    }
    write(&storage, "pkg", &packument_with_dependents(&["2.0.0"])).await;
    let document = read(&storage, "pkg").await;
    assert!(document["versions"].get("1.0.0").is_none());
    assert!(document["time"].get("1.0.0").is_none());
    for table in version_tables {
        assert_eq!(row_count(&storage, table).await, 1, "{table}");
    }
    assert!(
        storage
            .remove_package(&npm("pkg"), None)
            .await
            .unwrap(),
    );
    for table in version_tables
        .into_iter()
        .chain(["npm_tags", "package_owners", "packages"])
    {
        assert_eq!(row_count(&storage, table).await, 0, "{table}");
    }
    assert!(
        storage
            .read_hosted_document(&npm("pkg"))
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        storage
            .hosted_package_names()
            .await
            .unwrap()
            .is_empty(),
    );
    // A reclaimed name is published with new versions.
    let republished = packument("pkg", &["3.0.0"]);
    write(&storage, "pkg", &republished).await;
    assert_eq!(read(&storage, "pkg").await, republished);
    assert_eq!(storage.hosted_published_package_names().await.unwrap(), vec!["pkg".to_string()]);
    write(&storage, "pkg", &json!({ "name": "pkg", "versions": {}, "dist-tags": {} })).await;
    assert_eq!(row_count(&storage, "package_owners").await, 0);
    assert_eq!(row_count(&storage, "packages").await, 0);
    assert!(
        storage
            .read_hosted_document(&npm("pkg"))
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        storage
            .hosted_package_names()
            .await
            .unwrap()
            .is_empty(),
    );
    write(&storage, "empty-pkg", &json!({ "name": "empty-pkg", "versions": {} })).await;
    assert_eq!(storage.hosted_package_names().await.unwrap(), vec!["empty-pkg".to_string()]);
    assert!(
        storage
            .hosted_published_package_names()
            .await
            .unwrap()
            .is_empty(),
    );
}

async fn row_count(storage: &Storage, table: &'static str) -> i64 {
    let metadata = std::sync::Arc::clone(storage.sql_database());
    tokio::task::spawn_blocking(move || {
        let mut count = 0;
        metadata.adapter
            .write(&mut |connection| {
                let mut row = connection.query_one(&format!("SELECT COUNT(*) FROM {table}"), &[])?;
                count = row.get(0)?;
                Ok(())
            })
            .unwrap();
        count
    })
    .await
    .unwrap()
}

async fn a_removed_version_is_never_accepted_again(db: Db) {
    let storage = storage(&db);
    write(&storage, "pkg", &packument("pkg", &["1.0.0", "2.0.0"])).await;
    // Unpublishing one version, then the whole package.
    write(&storage, "pkg", &packument("pkg", &["2.0.0"])).await;
    let mut changed = packument("pkg", &["1.0.0", "2.0.0"]);
    changed["versions"]["1.0.0"]["dist"]["integrity"] = json!("sha512-other");
    let refused = try_write(&storage, "pkg", &changed).await;
    assert!(
        matches!(refused, Err(RegistryError::CannotRepublishUnpublishedVersion { ref version, .. }) if version == "1.0.0"),
        "{refused:?}",
    );
    assert!(
        storage
            .remove_package(&npm("pkg"), None)
            .await
            .unwrap(),
    );
    for version in ["1.0.0", "2.0.0"] {
        let refused = try_write(&storage, "pkg", &packument("pkg", &[version])).await;
        assert!(
            matches!(refused, Err(RegistryError::CannotRepublishUnpublishedVersion { .. })),
            "{version}: {refused:?}",
        );
    }
    // The refused writes committed nothing, and a restarted store still
    // refuses.
    assert!(
        storage
            .read_hosted_document(&npm("pkg"))
            .await
            .unwrap()
            .is_none(),
    );
    drop(storage);
    let restarted = self::storage(&db);
    let refused = try_write(&restarted, "pkg", &packument("pkg", &["2.0.0"])).await;
    assert!(matches!(refused, Err(RegistryError::CannotRepublishUnpublishedVersion { .. })));
}

async fn package_owners_read_without_rendering_views(db: Db) {
    let storage = storage(&db);
    let write_unversioned = async |target: &Storage, name: &CanonicalPackageName, doc: &Value| {
        let bytes = serde_json::to_vec(doc).unwrap();
        let any = HostedDocumentVersion::Unversioned;
        target
            .write_hosted_document_if_current(name, &bytes, Some(&any), None)
            .await
            .unwrap();
    };
    assert_eq!(
        storage
            .read_package_owners(&npm("@scope/absent"))
            .await
            .unwrap(),
        None,
    );
    assert!(
        storage
            .read_packages_owners(&[])
            .await
            .unwrap()
            .is_empty(),
    );
    assert!(
        storage
            .read_packages_owners(&["@scope/absent".to_string()])
            .await
            .unwrap()
            .is_empty(),
    );

    let mut pkg_a = packument("@scope/a", &["1.0.0", "2.0.0"]);
    pkg_a["maintainers"] = json!([
        { "name": "bob", "userId": "u-bob" },
        { "name": "alice", "userId": "u-alice" },
        { "name": "alice-dup", "userId": "u-alice" },
    ]);
    let mut pkg_b = packument("@scope/b", &["1.0.0"]);
    pkg_b["maintainers"] = json!([{ "name": "bob", "userId": "u-bob" }]);
    let mut pkg_c = packument("@scope/c", &["1.0.0"]);
    pkg_c["maintainers"] = json!([]);
    write_unversioned(&storage, &npm("@scope/a"), &pkg_a).await;
    write_unversioned(&storage, &npm("@scope/b"), &pkg_b).await;
    write_unversioned(&storage, &npm("@scope/c"), &pkg_c).await;

    assert_eq!(
        storage
            .read_package_owners(&npm("@scope/a"))
            .await
            .unwrap(),
        Some(vec!["u-alice".to_string(), "u-bob".to_string()]),
    );
    assert_eq!(
        storage
            .read_package_owners(&npm("@scope/b"))
            .await
            .unwrap(),
        Some(vec!["u-bob".to_string()]),
    );
    assert_eq!(
        storage
            .read_package_owners(&npm("@scope/c"))
            .await
            .unwrap(),
        Some(Vec::new()),
    );

    let batched = storage
        .read_packages_owners(&[
            "@scope/a".to_string(),
            "@scope/b".to_string(),
            "@scope/c".to_string(),
            "@scope/absent".to_string(),
        ])
        .await
        .unwrap();
    assert_eq!(
        batched,
        std::collections::BTreeMap::from([
            ("@scope/a".to_string(), vec!["u-alice".to_string(), "u-bob".to_string()]),
            ("@scope/b".to_string(), vec!["u-bob".to_string()]),
        ]),
    );

    // Dropping one version records a tombstone in `removed_packages`, while the
    // live package clears its maintainers. `read_package_owners` must report the
    // live package's empty owner list rather than the tombstone's.
    let mut pkg_a_remaining = packument("@scope/a", &["2.0.0"]);
    pkg_a_remaining["maintainers"] = json!([]);
    write_unversioned(&storage, &npm("@scope/a"), &pkg_a_remaining).await;
    assert_eq!(
        storage
            .read_package_owners(&npm("@scope/a"))
            .await
            .unwrap(),
        Some(Vec::new()),
    );
    assert!(
        storage
            .read_packages_owners(&["@scope/a".to_string()])
            .await
            .unwrap()
            .is_empty(),
    );

    // Updating maintainers and then removing the package falls back to the
    // tombstone for single-package checks and omits it from live batches.
    pkg_b["maintainers"] = json!([{ "name": "carol", "userId": "u-carol" }]);
    write_unversioned(&storage, &npm("@scope/b"), &pkg_b).await;
    assert!(
        storage
            .remove_package(&npm("@scope/b"), Some("carol"))
            .await
            .unwrap(),
    );
    assert_eq!(
        storage
            .read_package_owners(&npm("@scope/b"))
            .await
            .unwrap(),
        Some(vec!["u-carol".to_string()]),
    );
    assert!(
        storage
            .read_packages_owners(&["@scope/b".to_string()])
            .await
            .unwrap()
            .is_empty(),
    );
    assert_eq!(row_count(&storage, "package_owners").await, 0);

    let cargo = storage.for_hosted("", Ecosystem::Cargo);
    let crate_name = CanonicalPackageName::parse("serde", Ecosystem::Cargo).unwrap();
    let crate_doc = json!({
        "formatVersion": 1,
        "owners": ["u-crate"],
        "versions": [{ "name": "serde", "vers": "1.0.0", "deps": [], "cksum": "00", "features": {}, "yanked": false }],
        "unpublished": [],
    });
    write_unversioned(&cargo, &crate_name, &crate_doc).await;
    assert_eq!(
        cargo.read_package_owners(&crate_name).await.unwrap(),
        Some(vec!["u-crate".to_string()]),
    );
    assert_eq!(
        cargo
            .read_packages_owners(&["serde".to_string()])
            .await
            .unwrap(),
        std::collections::BTreeMap::from([("serde".to_string(), vec!["u-crate".to_string()])]),
    );

    let rendered = stats(&storage);
    assert_eq!((rendered.fragments_rendered, rendered.views_assembled), (0, 0), "{rendered:?}");
}

conformance! {
    a_packument_reads_back_as_written,
    an_accepted_version_cannot_change,
    an_identical_write_commits_no_generation,
    generations_advance_per_namespace,
    a_write_from_a_stale_read_conflicts,
    a_tag_change_reuses_every_fragment,
    a_deprecation_rerenders_one_fragment,
    tag_moves_are_recorded,
    invalid_tag_changes_leave_metadata_unchanged,
    invalid_document_tags_leave_metadata_unchanged,
    a_version_reads_without_the_package_view,
    package_owners_read_without_rendering_views,
    removing_versions_and_packages,
    a_removed_version_is_never_accepted_again,
    an_archive_manifest_record_is_the_accepted_interpretation,
    an_archive_manifest_record_must_name_a_profile,
}

#[cfg(feature = "backend-mysql")]
mod on_mysql_limits;
