use super::{
    super::{
        TokenBackend,
        UpsertOutcome,
        UserBackend,
        UserCreation,
        UserRemoval,
        with_auth_timeout,
    },
    LibsqlAuth,
    schema::{
        ensure_user_counter,
        retry_database_conflicts,
    },
};
use crate::token_store::sha256_hex;
use libsql::{
    Builder,
    params,
};
use pnpr_config::MaxUsers;
use pnpr_error::{
    RegistryError,
    Result,
};
use pnpr_libsql::{
    first_row,
    is_transaction_conflict,
    is_unique_violation,
};
use std::time::Duration;

mod sync_server;
mod tls;

/// A local libsql database, exercising the same driver and SQL the
/// networked backend uses without a server. It is a file because each pooled
/// connection to `:memory:` would be a database of its own.
async fn local_backend(max_users: MaxUsers) -> LocalBackend {
    let dir = tempfile::tempdir().unwrap();
    let db = Builder::new_local(dir.path().join("auth.db")).build().await.unwrap();
    let backend = LibsqlAuth::from_database(db, max_users, 4).await.unwrap();
    LocalBackend { backend, _dir: dir }
}

/// A backend and the directory its database lives in.
struct LocalBackend {
    backend: LibsqlAuth,
    _dir: tempfile::TempDir,
}

impl std::ops::Deref for LocalBackend {
    type Target = LibsqlAuth;

    fn deref(&self) -> &LibsqlAuth {
        &self.backend
    }
}

#[tokio::test]
async fn with_auth_timeout_surfaces_auth_database_timeout_when_a_read_stalls() {
    let result: Result<()> = with_auth_timeout(Duration::from_millis(5), async {
        tokio::time::sleep(Duration::from_secs(30)).await;
        Ok::<(), RegistryError>(())
    })
    .await;
    assert!(matches!(result, Err(RegistryError::AuthDatabaseTimeout)));
}

#[tokio::test]
async fn with_auth_timeout_passes_a_fast_read_through() {
    let result: Result<u32> =
        with_auth_timeout(Duration::from_secs(30), async { Ok::<_, RegistryError>(7) }).await;
    assert_eq!(result.unwrap(), 7);
}

#[tokio::test]
async fn add_or_login_creates_then_logs_in() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    assert!(matches!(
        backend.add_or_login("alice", "secret123").await.unwrap(),
        (UpsertOutcome::Created, _),
    ));
    assert!(matches!(
        backend.add_or_login("alice", "secret123").await.unwrap(),
        (UpsertOutcome::LoggedIn, _),
    ));
}

#[tokio::test]
async fn add_or_login_rejects_existing_user_with_wrong_password() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    backend.add_or_login("alice", "secret123").await.unwrap();
    let err = backend.add_or_login("alice", "different").await.unwrap_err();
    assert_eq!(err.status_code(), axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn max_users_disabled_rejects_registration() {
    let backend = local_backend(MaxUsers::Disabled).await;
    let err = backend.add_or_login("alice", "password-x").await.unwrap_err();
    assert_eq!(err.status_code(), axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn add_or_login_rejects_invalid_username_before_insert() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    let err = backend.add_or_login("alice ", "secret123").await.unwrap_err();
    assert_eq!(err.status_code(), axum::http::StatusCode::BAD_REQUEST);

    let mut rows = backend.pool
        .connect()
        .unwrap()
        .query("SELECT COUNT(*) FROM users", ())
        .await
        .unwrap();
    let total: i64 = rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(total, 0, "invalid username must not be inserted");
}

#[tokio::test]
async fn add_or_login_rejects_existing_invalid_username() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    let hash = bcrypt::hash("secret123", 4).unwrap();
    backend.pool
        .connect()
        .unwrap()
        .execute(
            "INSERT INTO users (id, username, status, credential_kind, password_hash, created_at)
             VALUES (?1, ?1, 'active', 'bcrypt', ?2, 1000)",
            params!["alice ", hash],
        )
        .await
        .unwrap();

    let err = backend.add_or_login("alice ", "secret123").await.unwrap_err();

    assert_eq!(err.status_code(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn add_or_login_propagates_corrupt_hash_errors() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    backend.pool
        .connect()
        .unwrap()
        .execute(
            "INSERT INTO users (id, username, status, credential_kind, password_hash, created_at)
             VALUES (?1, ?1, 'active', 'bcrypt', ?2, 1000)",
            params!["alice", "not-a-bcrypt-hash"],
        )
        .await
        .unwrap();

    let err = backend.add_or_login("alice", "secret123").await.unwrap_err();

    assert_eq!(err.status_code(), axum::http::StatusCode::INTERNAL_SERVER_ERROR, "got {err:?}");
}

#[tokio::test]
async fn max_users_caps_registration() {
    let backend = local_backend(MaxUsers::Limited(1)).await;
    backend.add_or_login("alice", "password-x").await.unwrap();
    let err = backend.add_or_login("bob", "password-x").await.unwrap_err();
    assert_eq!(err.status_code(), axum::http::StatusCode::FORBIDDEN);
    // The capped-out registrant can't sneak in, but existing users
    // still log in.
    backend.add_or_login("alice", "password-x").await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn registration_cap_is_strict_under_concurrency() {
    let backend = std::sync::Arc::new(local_backend(MaxUsers::Limited(1)).await);
    let mut handles = Vec::new();
    for index in 0..6 {
        let backend = std::sync::Arc::clone(&backend);
        handles.push(tokio::spawn(async move {
            backend.add_or_login(&format!("user{index}"), "password-x").await
        }));
    }
    let mut created = 0;
    for handle in handles {
        match handle.await.unwrap() {
            Ok((UpsertOutcome::Created, _)) => created += 1,
            Err(RegistryError::TooManyUsers { max: 1 }) => {}
            other => panic!("unexpected concurrent registration result: {other:?}"),
        }
    }
    assert_eq!(created, 1, "exactly one registration may win the cap of 1");

    let mut rows = backend.pool
        .connect()
        .unwrap()
        .query("SELECT COUNT(*) FROM users", ())
        .await
        .unwrap();
    let total: i64 = rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(total, 1, "the cap must be strictly enforced, never exceeded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn registration_cap_is_strict_across_backend_instances() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("auth.db");
    let mut backends = Vec::new();
    for _ in 0..6 {
        let db = Builder::new_local(&path).build().await.unwrap();
        backends.push(LibsqlAuth::from_database(db, MaxUsers::Limited(1), 4).await.unwrap());
    }
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(backends.len()));
    let mut handles = Vec::new();
    for (index, backend) in backends.into_iter().enumerate() {
        let barrier = std::sync::Arc::clone(&barrier);
        handles.push(tokio::spawn(async move {
            barrier.wait().await;
            backend.add_or_login(&format!("user{index}"), "password-x").await
        }));
    }
    let mut created = 0;
    for handle in handles {
        match handle.await.unwrap() {
            Ok((UpsertOutcome::Created, _)) => created += 1,
            Err(RegistryError::TooManyUsers { max: 1 }) => {}
            other => panic!("unexpected concurrent registration result: {other:?}"),
        }
    }
    assert_eq!(created, 1);
    let db = Builder::new_local(&path).build().await.unwrap();
    let backend = LibsqlAuth::from_database(db, MaxUsers::Limited(1), 4).await.unwrap();
    assert_eq!(backend.user_count().await.unwrap(), 1);
    let mut rows = backend.pool
        .connect()
        .unwrap()
        .query("SELECT value FROM auth_counters WHERE name = 'users'", ())
        .await
        .unwrap();
    let count: i64 = rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn ensure_user_counter_reconciles_a_stale_counter() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    backend.pool
        .connect()
        .unwrap()
        .execute(
            "INSERT INTO users (id, username, status, credential_kind, password_hash, created_at)
             VALUES (?1, ?1, 'active', 'none', NULL, 1000)",
            params!["alice"],
        )
        .await
        .unwrap();
    backend.pool
        .connect()
        .unwrap()
        .execute("UPDATE auth_counters SET value = 0 WHERE name = ?1", params!["users"])
        .await
        .unwrap();

    ensure_user_counter(&backend.pool.connect().unwrap()).await.unwrap();

    let mut rows = backend.pool
        .connect()
        .unwrap()
        .query("SELECT value FROM auth_counters WHERE name = ?1", params!["users"])
        .await
        .unwrap();
    let value: i64 = rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(value, 1, "startup reconciliation must lift stale counters to the user count");
}

#[tokio::test]
async fn registration_cap_self_heals_an_overcounted_counter() {
    let backend = local_backend(MaxUsers::Limited(1)).await;
    backend.add_or_login("alice", "password-x").await.unwrap();
    backend.pool
        .connect()
        .unwrap()
        .execute("DELETE FROM users WHERE username = ?1", params!["alice"])
        .await
        .unwrap();

    assert!(matches!(
        backend.add_or_login("bob", "password-x").await.unwrap(),
        (UpsertOutcome::Created, _),
    ),);

    let mut rows = backend.pool
        .connect()
        .unwrap()
        .query("SELECT value FROM auth_counters WHERE name = ?1", params!["users"])
        .await
        .unwrap();
    let value: i64 = rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(value, 1, "counter should match the newly created user");
}

#[tokio::test]
async fn tokens_round_trip_and_revoke() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    backend.create_user("alice", "password-x").await.unwrap();
    let alice_id = backend
        .account_id("alice")
        .await
        .unwrap()
        .unwrap();
    let token = backend.issue(&alice_id).await.unwrap();
    assert_eq!(
        backend
            .lookup(&token)
            .await
            .unwrap()
            .as_deref(),
        Some(alice_id.as_str()),
    );
    assert!(
        backend
            .lookup("not-a-token")
            .await
            .unwrap()
            .is_none(),
    );

    let key = sha256_hex(token.as_bytes());
    let listed = backend.list_for_user(&alice_id).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].0, key);
    assert_eq!(listed[0].1.user_id, alice_id);

    assert!(
        backend
            .revoke_by_key(&key)
            .await
            .unwrap()
            .is_some(),
    );
    assert!(
        backend
            .lookup(&token)
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        backend
            .revoke_by_key(&key)
            .await
            .unwrap()
            .is_none(),
    );
}

#[tokio::test]
async fn tokens_store_hash_not_raw() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    let raw = backend.issue("alice").await.unwrap();
    let mut rows = backend.pool
        .connect()
        .unwrap()
        .query("SELECT token_hash FROM tokens", ())
        .await
        .unwrap();
    let row = rows
        .next()
        .await
        .unwrap()
        .expect("one token row");
    let stored: String = row.get(0).unwrap();
    assert_ne!(stored, raw, "raw token must not be persisted");
    assert_eq!(stored.len(), 64, "SHA-256 hex is 64 chars");
}

/// A store failure must surface as `Err`, never a silent `Ok(None)`;
/// otherwise a database outage would read as "token not found" and the
/// caller would answer 401 instead of 5xx.
#[tokio::test]
async fn reads_propagate_a_backend_error_instead_of_swallowing_it() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    backend.issue("alice").await.unwrap();
    // Break the store out from under the reads: a query against a
    // dropped table errors rather than returning an empty result.
    backend.pool
        .connect()
        .unwrap()
        .execute("DROP TABLE tokens", ())
        .await
        .unwrap();
    assert!(backend.lookup("anything").await.is_err());
    assert!(backend.find_by_key("anything").await.is_err());
    assert!(backend.list_for_user("alice").await.is_err());
}

#[tokio::test]
async fn registration_waits_for_another_database_writer() {
    let directory = tempfile::tempdir().unwrap();
    let db = Builder::new_local(directory.path().join("auth.db")).build().await.unwrap();
    let backend = LibsqlAuth::from_database(db, MaxUsers::Limited(1), 4).await.unwrap();
    let other_db = Builder::new_local(directory.path().join("auth.db")).build().await.unwrap();
    let other = other_db.connect().unwrap();
    let writer =
        other.transaction_with_behavior(libsql::TransactionBehavior::Immediate).await.unwrap();
    let conn = backend.pool.connect().unwrap();
    let pending = begin_registration_transaction(&conn);
    tokio::pin!(pending);
    assert!(tokio::time::timeout(Duration::from_millis(20), &mut pending).await.is_err());
    writer.rollback().await.unwrap();
    pending.await
        .unwrap()
        .rollback()
        .await
        .unwrap();
}

#[tokio::test]
async fn registration_transaction_retries_only_remote_lock_conflicts() {
    use std::sync::{
        Arc,
        atomic::{
            AtomicUsize,
            Ordering,
        },
    };

    for (code, expected_attempts) in [("SQLITE_BUSY", 9), ("SQLITE_AUTH", 1)] {
        let attempts = Arc::new(AtomicUsize::new(0));
        let app = axum::Router::new()
            .route("/v3/pipeline", axum::routing::post(reject_remote_transaction))
            .with_state((code, Arc::clone(&attempts)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let db = Builder::new_remote(format!("http://{address}"), String::new())
            .connector(tower::service_fn(move |_| tokio::net::TcpStream::connect(address)))
            .build()
            .await
            .unwrap();
        let conn = db.connect().unwrap();
        let error =
            begin_registration_transaction(&conn).await.err().expect("server rejects transaction");
        server.abort();
        assert_eq!(attempts.load(Ordering::SeqCst), expected_attempts, "{error:?}");
        assert!(matches!(error, RegistryError::Libsql(_)));
    }
}

#[test]
fn transaction_conflicts_include_extended_sqlite_codes() {
    for code in [5, 6, 261, 517, 262] {
        assert!(is_transaction_conflict(&libsql::Error::SqliteFailure(code, String::new())));
        assert!(is_transaction_conflict(&libsql::Error::RemoteSqliteFailure(
            0,
            code,
            String::new()
        )));
    }
    for code in [1, 19, 2067] {
        assert!(!is_transaction_conflict(&libsql::Error::SqliteFailure(code, String::new())));
    }
    assert!(!is_transaction_conflict(&libsql::Error::ConnectionFailed("SQLITE_BUSY".to_string())));
}

async fn reject_remote_transaction(
    axum::extract::State((code, attempts)): axum::extract::State<(
        &'static str,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    )>,
    body: String,
) -> axum::Json<serde_json::Value> {
    attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    let results: Vec<_> = body["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|request| {
            if request["type"] == "get_autocommit" {
                serde_json::json!({
                    "type": "ok",
                    "response": {"type": "get_autocommit", "is_autocommit": true},
                })
            } else {
                serde_json::json!({
                    "type": "error",
                    "error": {"code": code, "message": "test transaction failure"},
                })
            }
        })
        .collect();
    axum::Json(serde_json::json!({"baton": null, "base_url": null, "results": results}))
}

/// Turso reports a duplicate row as a Hrana stream error whose message
/// carries the `SQLite` result code, not as a `SQLite` result code of its own.
#[test]
fn unique_violations_include_hrana_stream_errors() {
    let turso_duplicate = libsql::Error::Hrana(Box::from(
        r#"stream error: `Error { message: "SQLite error: UNIQUE constraint failed: auth_counters.name", code: "SQLITE_CONSTRAINT" }`"#,
    ));
    assert!(is_unique_violation(&turso_duplicate));
    let turso_busy = libsql::Error::Hrana(Box::from(
        r#"stream error: `Error { message: "database is locked", code: "SQLITE_BUSY" }`"#,
    ));
    assert!(!is_unique_violation(&turso_busy));
    assert!(!is_unique_violation(&libsql::Error::ConnectionFailed(
        "UNIQUE constraint failed".to_string()
    )));
}

async fn begin_registration_transaction(conn: &libsql::Connection) -> Result<libsql::Transaction> {
    retry_database_conflicts(|| async {
        conn.transaction_with_behavior(libsql::TransactionBehavior::Immediate)
            .await
            .map_err(RegistryError::from)
    })
    .await
}

#[tokio::test]
async fn libsql_supports_the_admin_operations() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    crate::tests::assert_admin_round_trip(&*backend).await;
}

#[tokio::test]
async fn admin_created_users_count_against_the_registration_cap() {
    let backend = local_backend(MaxUsers::Limited(1)).await;
    let UserCreation::Created(alice_id) = backend.create_user("alice", "secret123").await.unwrap()
    else {
        panic!("expected alice to be created");
    };
    let err = backend.add_or_login("bob", "secret123").await.unwrap_err();
    assert!(matches!(err, RegistryError::TooManyUsers { max: 1 }), "{err:?}");

    assert_eq!(backend.delete_user(&alice_id).await.unwrap(), UserRemoval::Removed);
    assert!(matches!(
        backend.add_or_login("bob", "secret123").await.unwrap(),
        (UpsertOutcome::Created, _),
    ));
}

#[tokio::test]
async fn a_removed_owner_disables_its_tokens_but_not_their_cleanup() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    backend.create_user("alice", "password-x").await.unwrap();
    let alice_id = backend
        .account_id("alice")
        .await
        .unwrap()
        .unwrap();
    let token = backend.issue(&alice_id).await.unwrap();
    backend.delete_user(&alice_id).await.unwrap();

    assert!(
        backend
            .lookup(&token)
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        backend
            .lookup_record(&token)
            .await
            .unwrap()
            .is_none(),
    );
    let listed = backend.list_for_user(&alice_id).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(
        backend
            .revoke_by_key(&listed[0].0)
            .await
            .unwrap()
            .is_some(),
    );
}

#[tokio::test]
async fn sha1_user_authenticates_and_upgrades_to_bcrypt_in_libsql() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    let sha_hash = "{SHA}eJy+BAeECxwgQcszRS/2Dxm/WMw=";
    backend.pool
        .connect()
        .unwrap()
        .execute(
            "INSERT INTO users (id, username, status, credential_kind, password_hash, created_at)
             VALUES (?1, ?1, 'active', 'sha1', ?2, 1000)",
            params!["alice", sha_hash],
        )
        .await
        .unwrap();

    let outcome = backend.add_or_login("alice", "test-password").await.unwrap();
    assert!(matches!(outcome, (UpsertOutcome::LoggedIn, _)));

    let updated = backend
        .stored_account("alice")
        .await
        .unwrap()
        .unwrap()
        .credential
        .into_password_hash()
        .unwrap();
    assert!(updated.starts_with("$2y$") || updated.starts_with("$2b$"));
    assert_ne!(updated, sha_hash);
    let mut rows = backend.pool
        .connect()
        .unwrap()
        .query("SELECT credential_kind FROM users WHERE username = 'alice'", ())
        .await
        .unwrap();
    let kind: String = rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(kind, "bcrypt");
}

#[tokio::test]
async fn libsql_schema_migrations_runs_and_records_version() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    let mut rows = backend.pool
        .connect()
        .unwrap()
        .query("SELECT MAX(version) FROM schema_migrations", ())
        .await
        .unwrap();
    let row = rows
        .next()
        .await
        .unwrap()
        .expect("row returned");
    let version: i64 = row.get(0).unwrap();
    assert_eq!(version, crate::CURRENT_SCHEMA_VERSION);
}

#[tokio::test]
async fn libsql_tokens_persist_kind_and_delete_expired() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    backend.add_or_login("alice", "secret123").await.unwrap();

    let new_token = crate::NewToken::new()
        .with_kind(Some(crate::TokenKind::Granular))
        .with_expires_at(Some(2_000_000_000_000));
    let alice_id = backend
        .account_id("alice")
        .await
        .unwrap()
        .unwrap();
    let (raw, record) = backend.issue_token(&alice_id, new_token).await.unwrap();
    assert_eq!(record.kind, Some(crate::TokenKind::Granular));

    let looked_up = backend
        .lookup_record(&raw)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(looked_up.kind, Some(crate::TokenKind::Granular));

    let (_expired_raw, _) = backend
        .issue_token(&alice_id, crate::NewToken::new().with_expires_at(Some(500)))
        .await
        .unwrap();
    let (unexpiring_raw, _) = backend
        .issue_token(&alice_id, crate::NewToken::new())
        .await
        .unwrap();
    assert_eq!(backend.delete_expired(500).await.unwrap(), 1);
    assert_eq!(backend.delete_expired(500).await.unwrap(), 0);
    assert_eq!(
        backend
            .list_for_user(&alice_id)
            .await
            .unwrap()
            .len(),
        2,
    );
    assert!(
        backend
            .lookup_record(&unexpiring_raw)
            .await
            .unwrap()
            .is_some(),
    );
}

#[tokio::test]
async fn libsql_schema_migrations_refuses_future_version() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    let future = pnpr_sql::schema::SCHEMA_VERSION + 1;
    backend.pool
        .connect()
        .unwrap()
        .execute("INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 1)", [future])
        .await
        .unwrap();

    let err = super::schema::init_schema(&backend.pool.connect().unwrap(), || async {
        Ok::<(), RegistryError>(())
    })
    .await
    .unwrap_err();
    let err_str = err.to_string();
    assert!(
        err_str.contains(&format!("schema version {future}")),
        "expected error about newer version, got: {err_str}",
    );
}

#[tokio::test]
async fn reading_a_remote_row_keeps_the_connection_for_the_next_query() {
    use std::sync::{
        Arc,
        atomic::{
            AtomicUsize,
            Ordering,
        },
    };

    let app = axum::Router::new()
        .route("/v3/cursor", axum::routing::post(one_row_cursor))
        .route("/v3/pipeline", axum::routing::post(describe_one_column));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let dials = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&dials);
    let db = Builder::new_remote(format!("http://{address}"), String::new())
        .connector(tower::service_fn(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            tokio::net::TcpStream::connect(address)
        }))
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    for _ in 0..3 {
        let rows = conn
            .query("SELECT 1", ())
            .await
            .unwrap();
        let value = first_row(rows, |row| Ok(row.get::<i64>(0)?)).await.unwrap();
        assert_eq!(value, Some(1));
    }
    server.abort();
    assert_eq!(dials.load(Ordering::SeqCst), 1);
}

/// The answer to the `describe` libsql sends before a query.
async fn describe_one_column() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({
        "baton": null,
        "base_url": null,
        "results": [{"type": "ok", "response": {"type": "describe", "result": {
            "params": [], "cols": [{"name": "1", "decltype": null}],
            "is_explain": false, "is_readonly": true,
        }}}],
    }))
}

/// A Hrana cursor response with one row, streamed in chunks as sqld does.
async fn one_row_cursor() -> axum::body::Body {
    let entries = [
        serde_json::json!({"baton": null, "base_url": null}),
        serde_json::json!({"type": "step_begin", "step": 0, "cols": [{"name": "1"}]}),
        serde_json::json!({"type": "row", "row": [{"type": "integer", "value": "1"}]}),
        serde_json::json!({"type": "step_end", "affected_row_count": 0, "last_insert_rowid": null}),
    ];
    let lines = entries.map(|entry| Ok::<_, std::convert::Infallible>(format!("{entry}\n")));
    axum::body::Body::from_stream(futures_util::stream::iter(lines))
}

#[tokio::test]
async fn immutable_account_ids_are_not_reassigned() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    crate::retirement_tests::assert_account_identity(&*backend).await;
}

#[tokio::test]
async fn libsql_rejects_confusable_names() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    crate::validation::tests::assert_username_skeletons(&*backend).await;
}

#[tokio::test]
async fn libsql_concurrent_confusable_registrations_create_only_one_account() {
    let backend = local_backend(MaxUsers::Limited(2)).await;
    let modern = backend.add_or_login("modern", "password");
    let rnodern = backend.add_or_login("rnodern", "password");
    let (first, second) = tokio::join!(modern, rnodern);
    assert_ne!(first.is_ok(), second.is_ok());
    assert_eq!(
        backend
            .list_users()
            .await
            .unwrap()
            .len(),
        1,
    );
}

#[tokio::test]
async fn libsql_password_policy_applies_to_registration_and_login() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    crate::validation::tests::assert_password_policy(&*backend).await;
}

#[tokio::test]
async fn password_updates_preserve_a_concurrent_admin_reset() {
    let backend = local_backend(MaxUsers::Unlimited).await;
    crate::password_login::tests::assert_password_update_keeps_concurrent_resets(&*backend).await;
}

#[tokio::test]
async fn committed_password_changes_revoke_tokens_when_replica_refresh_fails() {
    enum PasswordWrite {
        Admin,
        Profile,
    }
    for write in [PasswordWrite::Admin, PasswordWrite::Profile] {
        let mut backend = local_backend(MaxUsers::Unlimited).await;
        backend.create_user("example-user", "old-password").await.unwrap();
        let id = backend
            .account_id("example-user")
            .await
            .unwrap()
            .unwrap();
        let token = backend.issue(&id).await.unwrap();
        let hash = backend
            .credential("example-user")
            .await
            .unwrap()
            .unwrap()
            .into_password_hash()
            .unwrap();
        backend.backend.is_replica = true;
        let LocalBackend { backend, _dir } = backend;
        let backend = std::sync::Arc::new(backend);
        let auth = crate::AuthState {
            users: std::sync::Arc::clone(&backend) as std::sync::Arc<dyn UserBackend>,
            tokens: std::sync::Arc::clone(&backend) as std::sync::Arc<dyn TokenBackend>,
        };
        let error = match write {
            PasswordWrite::Profile => auth
                .change_password_if_current(&id, "new-password", &hash)
                .await
                .unwrap_err(),
            PasswordWrite::Admin => auth.change_password(&id, "new-password").await.unwrap_err(),
        };
        assert_eq!(error.committed_password_user(), Some(id.as_str()));
        let stored = backend
            .credential("example-user")
            .await
            .unwrap()
            .unwrap()
            .into_password_hash()
            .unwrap();
        assert!(crate::verify_bcrypt("new-password".to_string(), stored).await.unwrap());
        assert_eq!(backend.lookup(&token).await.unwrap(), None);
    }
}

#[tokio::test]
async fn conditional_renames_track_revisions_and_roll_back_unsynced_primary_writes() {
    let mut backend = local_backend(MaxUsers::Unlimited).await;
    let id = backend.provision_user("example-user").await.unwrap();
    assert_eq!(
        backend.account_login(&id).await.unwrap(),
        Some(crate::AccountLogin { username: "example-user".to_string(), revision: 0 }),
    );
    assert_eq!(
        backend.rename_user_if_current(&id, 0, "claimed").await.unwrap(),
        crate::UserRename::Renamed(1),
    );
    backend.rename_user(&id, "admin-named").await.unwrap();
    assert_eq!(
        backend.rename_user_if_current(&id, 1, "stale").await.unwrap(),
        crate::UserRename::CurrentChanged,
    );
    let current = backend
        .account_login(&id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current, crate::AccountLogin { username: "admin-named".to_string(), revision: 2 });
    backend.set_password(&id, "secret123").await.unwrap();
    let active_token = backend.issue(&id).await.unwrap();
    assert_eq!(
        backend.apply_account_status(&id, 1, crate::AccountLifecycle::Deactivated).await.unwrap(),
        crate::AccountStatusOutcome::Applied,
    );
    assert_eq!(backend.lookup(&active_token).await.unwrap(), None);
    assert!(
        backend
            .list_for_user(&id)
            .await
            .unwrap()
            .is_empty(),
    );
    assert_eq!(backend.list_users().await.unwrap(), ["admin-named"]);
    assert_eq!(
        backend
            .list_accounts()
            .await
            .unwrap()
            .len(),
        1,
    );
    assert_eq!(
        backend.apply_account_status(&id, 1, crate::AccountLifecycle::Active).await.unwrap(),
        crate::AccountStatusOutcome::Superseded,
    );
    assert_eq!(
        backend.apply_account_status(&id, 2, crate::AccountLifecycle::Active).await.unwrap(),
        crate::AccountStatusOutcome::Applied,
    );
    assert_eq!(
        backend.credential("admin-named").await.unwrap(),
        Some(crate::AccountCredential::None),
    );
    assert_eq!(
        backend.account_login(&id).await.unwrap(),
        Some(crate::AccountLogin { username: "admin-named".to_string(), revision: 2 }),
    );

    backend.backend.is_replica = true;
    assert!(backend.rename_user_if_current(&id, 2, "unsynced").await.is_err());
    assert_eq!(
        backend
            .account_name(&id)
            .await
            .unwrap()
            .as_deref(),
        Some("admin-named"),
    );
}

#[tokio::test]
async fn deactivation_commits_token_and_password_cleanup_before_replica_sync_failure() {
    let mut backend = local_backend(MaxUsers::Unlimited).await;
    let id = backend.provision_user("replica-user").await.unwrap();
    backend.set_password(&id, "secret123").await.unwrap();
    let token = backend.issue(&id).await.unwrap();

    backend.backend.is_replica = true;
    assert!(
        backend.apply_account_status(&id, 1, crate::AccountLifecycle::Deactivated).await.is_err(),
    );

    backend.backend.is_replica = false;
    assert_eq!(backend.account_status(&id).await.unwrap(), Some(crate::AccountStatus::Deactivated));
    assert_eq!(backend.credential("replica-user").await.unwrap(), None);
    assert_eq!(backend.lookup(&token).await.unwrap(), None);
    assert!(
        backend
            .list_for_user(&id)
            .await
            .unwrap()
            .is_empty(),
    );
    assert_eq!(
        backend.apply_account_status(&id, 1, crate::AccountLifecycle::Deactivated).await.unwrap(),
        crate::AccountStatusOutcome::Applied,
    );
}
