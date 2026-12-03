use super::{
    Db,
    storage,
};
use crate::database::{
    NewScimUser,
    StoredSession,
};
use serde_json::{
    Map,
    Value,
    json,
};

const NOW: i64 = 1_000;

fn session(key: &str, user_id: &str, expires_at: i64) -> StoredSession {
    StoredSession {
        key: key.to_string(),
        user_id: user_id.to_string(),
        provider: "company".to_string(),
        subject: format!("subject-of-{user_id}"),
        expires_at,
        writes_until: expires_at.min(NOW + 60),
        teams: r#"[["eng","platform"]]"#.to_string(),
    }
}

fn scim_user(user_id: &str, active: bool, external_id: Option<&str>) -> NewScimUser {
    let mut attributes = Map::new();
    if let Some(external_id) = external_id {
        attributes.insert("externalId".to_string(), json!(external_id));
    }
    attributes.insert("userName".to_string(), Value::String(user_id.to_string()));
    NewScimUser { user_id: user_id.to_string(), active, attributes }
}

async fn another_instance_reads_sessions_only_after_they_change(db: Db) {
    let first = storage(&db);
    let second = storage(&db);
    let empty = second
        .read_sessions(None, NOW)
        .await
        .unwrap()
        .unwrap();
    assert!(empty.sessions.is_empty());
    let unchanged = second
        .read_sessions(Some(empty.generation), NOW)
        .await
        .unwrap();
    assert_eq!(unchanged, None);

    let written = vec![session("key-b", "u-1", NOW + 500), session("key-a", "u-2", NOW + 900)];
    first
        .write_sessions(written, Vec::new(), NOW)
        .await
        .unwrap();

    let stored = second
        .read_sessions(Some(empty.generation), NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.sessions,
        [session("key-a", "u-2", NOW + 900), session("key-b", "u-1", NOW + 500)],
    );
    let unchanged = second
        .read_sessions(Some(stored.generation), NOW)
        .await
        .unwrap();
    assert_eq!(unchanged, None);
}

async fn a_write_replaces_ends_and_expires_sessions(db: Db) {
    let storage = &storage(&db);
    let sessions = |now: i64| async move {
        storage
            .read_sessions(None, now)
            .await
            .unwrap()
            .unwrap()
            .sessions
    };
    let written = vec![
        session("renewed", "u-1", NOW + 900),
        session("proof", "u-1", NOW + 900),
        session("short", "u-2", NOW + 10),
    ];
    storage
        .write_sessions(written, Vec::new(), NOW)
        .await
        .unwrap();

    let renewed = StoredSession {
        writes_until: NOW + 400,
        teams: "[]".to_string(),
        ..session("renewed", "u-1", NOW + 900)
    };
    storage
        .write_sessions(vec![renewed.clone()], vec!["proof".to_string()], NOW + 20)
        .await
        .unwrap();

    assert_eq!(sessions(NOW + 20).await, std::slice::from_ref(&renewed));
    assert_eq!(sessions(NOW).await, [renewed], "the write removed the expired row too");
}

async fn removing_an_account_removes_only_its_sessions(db: Db) {
    let storage = storage(&db);
    let written = vec![
        session("a-1", "u-alice", NOW + 900),
        session("a-2", "u-alice", NOW + 900),
        session("b-1", "u-bob", NOW + 900),
    ];
    storage
        .write_sessions(written, Vec::new(), NOW)
        .await
        .unwrap();
    let before = storage
        .read_sessions(None, NOW)
        .await
        .unwrap()
        .unwrap();

    storage.remove_account_sessions("u-alice").await.unwrap();

    let after = storage
        .read_sessions(Some(before.generation), NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.sessions, [session("b-1", "u-bob", NOW + 900)]);
}

async fn deprovisioning_or_rebinding_a_scim_user_ends_its_sessions(db: Db) {
    let storage = &storage(&db);
    let keys = || async move {
        storage
            .read_sessions(None, NOW)
            .await
            .unwrap()
            .unwrap()
            .sessions
            .into_iter()
            .map(|session| session.key)
            .collect::<Vec<_>>()
    };
    let sign_in = |key: &'static str, user_id: &'static str| async move {
        storage
            .write_sessions(vec![session(key, user_id, NOW + 900)], Vec::new(), NOW)
            .await
            .unwrap();
    };
    for user_id in ["u-alice", "u-bob", "u-carol"] {
        storage
            .insert_scim_user(scim_user(user_id, true, Some(user_id)))
            .await
            .unwrap();
        sign_in(user_id, user_id).await;
    }

    // A write that keeps the binding and the status keeps the sessions.
    storage
        .replace_scim_user(None, scim_user("u-alice", true, Some("u-alice")))
        .await
        .unwrap();
    assert_eq!(keys().await, ["u-alice", "u-bob", "u-carol"]);

    storage
        .replace_scim_user(None, scim_user("u-alice", false, Some("u-alice")))
        .await
        .unwrap();
    assert_eq!(keys().await, ["u-bob", "u-carol"]);

    storage
        .replace_scim_user(None, scim_user("u-bob", true, Some("other-subject")))
        .await
        .unwrap();
    assert_eq!(keys().await, ["u-carol"]);

    storage.remove_scim_user("u-carol").await.unwrap();
    assert!(keys().await.is_empty());
}

conformance!(
    another_instance_reads_sessions_only_after_they_change,
    a_write_replaces_ends_and_expires_sessions,
    removing_an_account_removes_only_its_sessions,
    deprovisioning_or_rebinding_a_scim_user_ends_its_sessions,
);
