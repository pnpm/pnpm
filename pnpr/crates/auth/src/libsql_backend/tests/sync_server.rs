//! The auth database on a local primary that serves libsql's newer sync
//! protocol, as Turso Cloud does, read directly or through an embedded replica.

use super::super::{
    super::{
        TokenBackend,
        UpsertOutcome,
        UserBackend,
        UserRemoval,
    },
    LibsqlAuth,
};
use libsql::Builder;
use pnpr_config::{
    LibsqlSettings,
    MaxUsers,
};
use pnpr_libsql::testing::serve_primary;
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::atomic::Ordering,
    time::Duration,
};

fn replica_settings(
    address: SocketAddr,
    replica_path: PathBuf,
    sync_interval_secs: Option<u64>,
) -> LibsqlSettings {
    LibsqlSettings {
        url: format!("http://{address}"),
        auth_token: None,
        replica_path: Some(replica_path),
        sync_interval_secs,
        max_connections: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn embedded_replica_follows_a_primary_on_the_newer_sync_protocol() {
    let directory = tempfile::tempdir().unwrap();
    let (primary, address, server) = serve_primary(directory.path().join("primary.db")).await;
    let db = Builder::new_local(&primary.path).build().await.unwrap();
    let backend = LibsqlAuth::from_database(db, MaxUsers::Unlimited, 4).await.unwrap();
    backend.add_or_login("alice", "secret123").await.unwrap();
    let alice_id = backend
        .account_id("alice")
        .await
        .unwrap()
        .unwrap();

    for (index, sync_interval_secs) in [Some(1), Some(0)].into_iter().enumerate() {
        let token = backend.issue(&alice_id).await.unwrap();
        let replica_path = directory
            .path()
            .join(format!("replica{index}"))
            .join("auth.db");
        let settings = replica_settings(address, replica_path, sync_interval_secs);
        let pipelines_before_connect = primary.round_trips.count();
        let replica = LibsqlAuth::connect(&settings, MaxUsers::Unlimited).await.unwrap();

        assert_eq!(
            primary.exports.load(Ordering::SeqCst),
            index + 1,
            "bootstrapped from the primary's export",
        );
        let pipelines_after_connect = primary.round_trips.count();
        assert!(
            pipelines_after_connect > pipelines_before_connect,
            "schema setup writes go to the primary",
        );

        let owner = replica.lookup(&token).await.unwrap();
        assert_eq!(owner.as_deref(), Some(alice_id.as_str()));
        let stored = replica
            .stored_account("alice")
            .await
            .unwrap()
            .expect("alice synced to replica");
        assert_eq!(
            primary.round_trips.count(),
            pipelines_after_connect,
            "reads are served from the local replica",
        );
        crate::verify_returning_user(
            "alice",
            "secret123",
            &stored.credential,
            crate::DEFAULT_BCRYPT_COST,
        )
        .await
        .unwrap();

        let issued = replica.issue(&alice_id).await.unwrap();
        assert!(primary.round_trips.count() > pipelines_after_connect, "writes go to the primary");
        let owner = backend.lookup(&issued).await.unwrap();
        assert_eq!(owner.as_deref(), Some(alice_id.as_str()));
        let owner = replica.lookup(&issued).await.unwrap();
        assert_eq!(owner.as_deref(), Some(alice_id.as_str()), "own write visible");

        let mut tokens = vec![token, issued];
        if sync_interval_secs == Some(1) {
            let fresh = backend.issue(&alice_id).await.unwrap();
            let owner = wait_for_token(&replica, &fresh).await;
            assert_eq!(
                owner.as_deref(),
                Some(alice_id.as_str()),
                "background sync pulls the write",
            );
            tokens.push(fresh);
        }

        let revoked = replica.revoke_all_for_user(&alice_id).await.unwrap();
        assert_eq!(revoked, tokens.len());
        for token in &tokens {
            assert_eq!(backend.lookup(token).await.unwrap(), None);
            assert_eq!(replica.lookup(token).await.unwrap(), None, "own bulk revoke visible");
        }
    }
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn embedded_replica_sets_up_the_schema_on_an_empty_primary() {
    let directory = tempfile::tempdir().unwrap();
    let (primary, address, server) = serve_primary(directory.path().join("primary.db")).await;
    let replica_path = directory
        .path()
        .join("replica")
        .join("auth.db");
    let settings = replica_settings(address, replica_path, None);
    let replica = LibsqlAuth::connect(&settings, MaxUsers::Limited(2)).await.unwrap();

    let (outcome, carol_id) = replica.add_or_login("carol", "secret123").await.unwrap();
    assert!(matches!(outcome, UpsertOutcome::Created));
    let token = replica.issue(&carol_id).await.unwrap();
    let owner = replica.lookup(&token).await.unwrap();
    assert_eq!(owner.as_deref(), Some(carol_id.as_str()));

    let mut rows = primary.conn
        .query("SELECT value FROM auth_counters WHERE name = 'users'", ())
        .await
        .unwrap();
    let counter: i64 = rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(counter, 1, "the capped registration claimed a slot on the primary");
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_revocation_refreshes_a_replica_whose_tokens_went_elsewhere() {
    let directory = tempfile::tempdir().unwrap();
    let (primary, address, server) = serve_primary(directory.path().join("primary.db")).await;
    let db = Builder::new_local(&primary.path).build().await.unwrap();
    let backend = LibsqlAuth::from_database(db, MaxUsers::Unlimited, 4).await.unwrap();
    backend.add_or_login("alice", "secret123").await.unwrap();
    let alice_id = backend
        .account_id("alice")
        .await
        .unwrap()
        .unwrap();
    let replica_path = directory
        .path()
        .join("replica")
        .join("auth.db");
    let settings = replica_settings(address, replica_path, Some(0));
    let replica = LibsqlAuth::connect(&settings, MaxUsers::Unlimited).await.unwrap();

    let stale = backend.issue(&alice_id).await.unwrap();
    replica.issue(&alice_id).await.unwrap();
    assert_eq!(
        replica
            .lookup(&stale)
            .await
            .unwrap()
            .as_deref(),
        Some(alice_id.as_str()),
    );
    assert_eq!(backend.revoke_all_for_user(&alice_id).await.unwrap(), 2);

    let revoked = replica.revoke_all_for_user(&alice_id).await.unwrap();
    assert_eq!(revoked, 0, "the primary had nothing left to revoke");
    assert_eq!(replica.lookup(&stale).await.unwrap(), None, "the replica caught up");
    server.abort();
}

/// A primary that restarted rejects the streams pooled connections still
/// hold. Readiness, a token lookup, and a login all run again on new
/// connections.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_primary_without_a_replica_serves_after_it_forgets_its_streams() {
    let directory = tempfile::tempdir().unwrap();
    let (primary, address, server) = serve_primary(directory.path().join("primary.db")).await;
    let settings =
        LibsqlSettings { replica_path: None, ..replica_settings(address, PathBuf::new(), None) };
    let backend = LibsqlAuth::connect(&settings, MaxUsers::Unlimited).await.unwrap();
    backend.add_or_login("alice", "secret123").await.unwrap();
    let alice_id = backend
        .account_id("alice")
        .await
        .unwrap()
        .unwrap();
    let token = backend.issue(&alice_id).await.unwrap();
    TokenBackend::check_readiness(&backend).await.unwrap();

    primary.restart();
    let ready = TokenBackend::check_readiness(&backend).await;
    primary.restart();
    let owner = backend.lookup(&token).await;
    primary.restart();
    let login = backend.add_or_login("alice", "secret123").await;
    let rejections = primary.stale_stream_rejections();
    server.abort();
    ready.unwrap();
    assert_eq!(owner.unwrap().as_deref(), Some(alice_id.as_str()));
    assert_eq!(login.unwrap().0, UpsertOutcome::LoggedIn);
    assert!(rejections > 0, "the pooled connections held streams");
}

/// Poll `replica` for `token` until it is visible or the wait runs out.
async fn wait_for_token(replica: &LibsqlAuth, token: &str) -> Option<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let owner = replica.lookup(token).await.unwrap();
        if owner.is_some() || tokio::time::Instant::now() > deadline {
            return owner;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retiring_a_passwordless_account_syncs_its_identity() {
    let directory = tempfile::tempdir().unwrap();
    let (_primary, address, server) = serve_primary(directory.path().join("primary.db")).await;
    let settings = replica_settings(address, directory.path().join("replica/auth.db"), Some(0));
    let replica = LibsqlAuth::connect(&settings, MaxUsers::Unlimited).await.unwrap();
    let id = replica.provision_user("oidc-member").await.unwrap();
    assert_eq!(replica.delete_user(&id).await.unwrap(), UserRemoval::Removed);
    assert_eq!(replica.account_name(&id).await.unwrap(), None);
    let replacement = replica.provision_user("oidc-member").await.unwrap();
    assert_ne!(id, replacement);
    assert_eq!(replica.account_id("oidc-member").await.unwrap(), Some(replacement));
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_replicas_distinguish_exact_and_confusable_account_conflicts() {
    let directory = tempfile::tempdir().unwrap();
    let (_primary, address, server) = serve_primary(directory.path().join("primary.db")).await;
    let first = LibsqlAuth::connect(
        &replica_settings(address, directory.path().join("first/auth.db"), Some(0)),
        MaxUsers::Unlimited,
    )
    .await
    .unwrap();
    let second = LibsqlAuth::connect(
        &replica_settings(address, directory.path().join("second/auth.db"), Some(0)),
        MaxUsers::Unlimited,
    )
    .await
    .unwrap();
    let other = second.provision_user("other").await.unwrap();
    first.provision_user("modern").await.unwrap();
    let error = second.provision_user("modern").await.unwrap_err();
    assert!(matches!(error, pnpr_error::RegistryError::AdminConflict { .. }), "{error:?}");
    let error = second.provision_user("rnodern").await.unwrap_err();
    assert!(matches!(error, pnpr_error::RegistryError::BadRequest { .. }), "{error:?}");
    first.provision_user("scope").await.unwrap();
    let error = second.rename_user(&other, "scope").await.unwrap_err();
    assert!(matches!(error, pnpr_error::RegistryError::AdminConflict { .. }), "{error:?}");
    for confusable in ["Scope", "sc0pe"] {
        let error = second.rename_user(&other, confusable).await.unwrap_err();
        assert!(matches!(error, pnpr_error::RegistryError::BadRequest { .. }), "{error:?}");
        assert_eq!(error.to_string(), crate::validation::confusable_username().to_string());
    }
    server.abort();
}
