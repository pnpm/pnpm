use super::{
    Db,
    storage,
};
use crate::{
    Storage,
    database::{
        NewScimUser,
        SessionCaps,
        StoredBinding,
        StoredSession,
    },
};
use serde_json::{
    Map,
    Value,
    json,
};

const NOW: i64 = 1_000;
const ROOMY: SessionCaps = SessionCaps { per_account: 100, total: 100 };

fn session(key: &str, user_id: &str, expires_at: i64) -> StoredSession {
    StoredSession {
        key: key.to_string(),
        user_id: user_id.to_string(),
        binding: binding(&format!("subject-of-{user_id}"), false),
        expires_at,
        writes_until: expires_at.min(NOW + 60),
        teams: r#"[["eng","platform"]]"#.to_string(),
    }
}

fn binding(subject: &str, through_scim: bool) -> StoredBinding {
    StoredBinding {
        provider: "company".to_string(),
        issuer: "https://identity.example".to_string(),
        subject: subject.to_string(),
        through_scim,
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

/// Store `session` with room to spare. Returns the keys it ended.
async fn add(storage: &Storage, session: StoredSession) -> Vec<String> {
    storage
        .add_session(session, None, ROOMY, NOW)
        .await
        .unwrap()
        .expect("the session is stored")
        .ended
}

async fn stored(storage: &Storage, now: i64) -> Vec<StoredSession> {
    storage
        .read_sessions(None, now)
        .await
        .unwrap()
        .unwrap()
        .sessions
}

async fn keys(storage: &Storage) -> Vec<String> {
    stored(storage, NOW).await
        .into_iter()
        .map(|session| session.key)
        .collect()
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

    add(&first, session("key-b", "u-1", NOW + 500)).await;
    let added = first
        .add_session(session("key-a", "u-2", NOW + 900), None, ROOMY, NOW)
        .await
        .unwrap()
        .unwrap();

    let read = second
        .read_sessions(Some(empty.generation), NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read.generation, added.generation);
    assert_eq!(
        read.sessions,
        [session("key-a", "u-2", NOW + 900), session("key-b", "u-1", NOW + 500)],
    );
    let unchanged = second
        .read_sessions(Some(read.generation), NOW)
        .await
        .unwrap();
    assert_eq!(unchanged, None);
}

async fn adding_a_session_ends_the_ones_that_expire_first_past_a_cap(db: Db) {
    let storage = storage(&db);
    let caps = SessionCaps { per_account: 2, total: 3 };
    let add = |key: &'static str, user_id: &'static str, expires_at: i64, kept: Option<&str>| {
        let (storage, kept) = (&storage, kept.map(str::to_string));
        async move {
            let added = storage.add_session(session(key, user_id, expires_at), kept, caps, NOW);
            added.await.unwrap().unwrap().ended
        }
    };
    assert!(add("a-old", "u-a", NOW + 100, None).await.is_empty());
    assert!(add("a-mid", "u-a", NOW + 200, None).await.is_empty());

    // The account is full: its session that expires first makes room.
    assert_eq!(add("a-new", "u-a", NOW + 300, None).await, ["a-old"]);
    // The kept session is passed over, though it expires first.
    assert_eq!(add("a-newer", "u-a", NOW + 400, Some("a-mid")).await, ["a-new"]);
    assert_eq!(keys(&storage).await, ["a-mid", "a-newer"]);

    // The total is full after one more: the first to expire of all goes.
    assert!(add("b-1", "u-b", NOW + 150, None).await.is_empty());
    assert_eq!(add("c-1", "u-c", NOW + 500, None).await, ["b-1"]);
    assert_eq!(keys(&storage).await, ["a-mid", "a-newer", "c-1"]);

    // A session that expired no longer counts.
    let late = session("d-1", "u-d", NOW + 900);
    let added = storage
        .add_session(late, None, caps, NOW + 250)
        .await
        .unwrap()
        .unwrap();
    assert!(added.ended.is_empty(), "{:?}", added.ended);
}

async fn a_cap_too_small_to_keep_a_session_beside_the_new_one_is_refused(db: Db) {
    let storage = storage(&db);
    for caps in
        [SessionCaps { per_account: 1, total: 100 }, SessionCaps { per_account: 100, total: 1 }]
    {
        let added = storage.add_session(session("key", "u-1", NOW + 900), None, caps, NOW).await;
        assert!(added.is_err(), "{caps:?}");
    }
    assert!(keys(&storage).await.is_empty());
}

async fn a_proof_renews_one_session_of_its_account_once(db: Db) {
    let storage = storage(&db);
    let renewed_at = NOW + 10;
    // A proof that writes past the expiry of the session it renews.
    let proof = |key: &str, user_id: &str| StoredSession {
        binding: binding("newer-subject", false),
        teams: "[]".to_string(),
        writes_until: NOW + 2_000,
        ..session(key, user_id, NOW + 5_000)
    };
    let stale =
        |key: &str| StoredSession { writes_until: NOW - 1, ..session(key, "u-1", NOW + 900) };
    add(&storage, stale("session")).await;
    add(&storage, stale("other-session")).await;
    add(&storage, proof("proof", "u-1")).await;
    add(&storage, proof("their-proof", "u-2")).await;
    add(&storage, session("expired-proof", "u-1", NOW + 5)).await;
    let read_only = StoredSession { writes_until: renewed_at, ..proof("read-only-proof", "u-1") };
    add(&storage, read_only).await;
    let renew = |session_key: &'static str, proof_key: &'static str| {
        let storage = &storage;
        async move {
            let renewed = storage.renew_session(session_key.into(), proof_key.into(), renewed_at);
            renewed.await.unwrap().map(|renewed| renewed.session)
        }
    };
    let before = stored(&storage, NOW).await;

    assert_eq!(renew("session", "their-proof").await, None, "another account's sign-in");
    assert_eq!(renew("session", "expired-proof").await, None);
    assert_eq!(renew("session", "read-only-proof").await, None, "its write window just ended");
    assert_eq!(renew("session", "absent").await, None);
    assert_eq!(renew("absent", "proof").await, None, "a session another replica ended");
    assert_eq!(renew("proof", "proof").await, None);
    assert_eq!(stored(&storage, NOW).await, before, "a refused renewal writes nothing");

    let renewed = renew("session", "proof").await.unwrap();
    let expected = StoredSession {
        // The session keeps its key, account, and expiry. It takes the rest
        // of the proof, with the write window cut to that expiry.
        writes_until: NOW + 900,
        binding: binding("newer-subject", false),
        teams: "[]".to_string(),
        ..session("session", "u-1", NOW + 900)
    };
    assert_eq!(renewed, expected);
    assert_eq!(renew("other-session", "proof").await, None, "the proof is spent");
    let after = keys(&storage).await;
    let expected = ["expired-proof", "other-session", "read-only-proof", "session", "their-proof"];
    assert_eq!(after, expected);
}

/// Two replicas act on the same rows at once. The transactions must leave
/// what one of them alone would: a proof spent once, a cap not exceeded.
async fn concurrent_changes_from_two_instances_keep_the_rules(db: Db) {
    let (first, second) = (storage(&db), storage(&db));
    let stale =
        |key: &str| StoredSession { writes_until: NOW - 1, ..session(key, "u-1", NOW + 900) };
    add(&first, stale("session-a")).await;
    add(&first, stale("session-b")).await;
    add(&first, session("proof", "u-1", NOW + 5_000)).await;

    let renewal_a = first.renew_session("session-a".into(), "proof".into(), NOW + 10);
    let renewal_b = second.renew_session("session-b".into(), "proof".into(), NOW + 10);
    let (renewed_a, renewed_b) = tokio::join!(renewal_a, renewal_b);
    let renewals = [renewed_a.unwrap(), renewed_b.unwrap()];
    let renewed = renewals.iter().flatten().count();
    assert_eq!(renewed, 1, "one proof renews one session: {renewals:?}");

    let caps = SessionCaps { per_account: 3, total: 100 };
    let sign_in = |storage: &Storage, key: String| {
        let storage = storage.clone();
        async move {
            let added = storage.add_session(session(&key, "u-2", NOW + 900), None, caps, NOW);
            added.await.unwrap().unwrap();
        }
    };
    let sign_ins = (0..8).map(|index| {
        let storage = if index % 2 == 0 { &first } else { &second };
        sign_in(storage, format!("u-2-{index}"))
    });
    futures_util::future::join_all(sign_ins).await;
    let held = stored(&first, NOW).await
        .into_iter()
        .filter(|session| session.user_id == "u-2")
        .count();
    assert_eq!(held, 3, "the account cap holds across the two instances");
}

async fn removals_end_one_session_or_all_of_an_account(db: Db) {
    let storage = storage(&db);
    for (key, user_id) in [("a-1", "u-alice"), ("a-2", "u-alice"), ("b-1", "u-bob")] {
        add(&storage, session(key, user_id, NOW + 900)).await;
    }
    let before = storage
        .read_sessions(None, NOW)
        .await
        .unwrap()
        .unwrap();

    let removed_at = storage.remove_session("a-1").await.unwrap();
    assert!(removed_at > before.generation);
    assert_eq!(keys(&storage).await, ["a-2", "b-1"]);

    let account_removed_at = storage.remove_account_sessions("u-alice").await.unwrap();
    assert!(account_removed_at > removed_at);
    let after = storage
        .read_sessions(Some(removed_at), NOW)
        .await
        .unwrap()
        .expect("the removal moved the generation");
    assert_eq!(after.generation, account_removed_at);
    assert_eq!(after.sessions, [session("b-1", "u-bob", NOW + 900)]);
}

async fn deprovisioning_or_rebinding_a_scim_user_ends_its_sessions(db: Db) {
    let storage = storage(&db);
    for user_id in ["u-alice", "u-bob", "u-carol"] {
        storage
            .insert_scim_user(scim_user(user_id, true, Some(user_id)))
            .await
            .unwrap();
        // One session the directory bound, and one a `login.users` entry of
        // another provider bound to the same account.
        let bound = StoredSession {
            binding: binding(user_id, true),
            ..session(&format!("{user_id}-scim"), user_id, NOW + 900)
        };
        add(&storage, bound).await;
        add(&storage, session(&format!("{user_id}-users"), user_id, NOW + 900)).await;
    }
    let of = |user_ids: &[&str]| {
        user_ids
            .iter()
            .flat_map(|user_id| [format!("{user_id}-scim"), format!("{user_id}-users")])
            .collect::<Vec<_>>()
    };

    // A write that keeps the binding and the status keeps the sessions.
    storage
        .replace_scim_user(None, scim_user("u-alice", true, Some("u-alice")))
        .await
        .unwrap();
    assert_eq!(keys(&storage).await, of(&["u-alice", "u-bob", "u-carol"]));

    storage
        .replace_scim_user(None, scim_user("u-alice", false, Some("u-alice")))
        .await
        .unwrap();
    assert_eq!(keys(&storage).await, of(&["u-bob", "u-carol"]));

    storage
        .replace_scim_user(None, scim_user("u-bob", true, Some("other-subject")))
        .await
        .unwrap();
    assert_eq!(keys(&storage).await, of(&["u-carol"]));

    storage.remove_scim_user("u-carol").await.unwrap();
    assert!(keys(&storage).await.is_empty());
}

/// A sign-in resolves its SCIM binding before it stores the session. A
/// deprovision that commits in between must not be undone by the store.
async fn a_scim_bound_session_is_stored_only_while_the_directory_binds_it(db: Db) {
    let storage = storage(&db);
    let bound = |key: &str, user_id: &str, subject: &str| StoredSession {
        binding: binding(subject, true),
        ..session(key, user_id, NOW + 900)
    };
    let add = |session: StoredSession| {
        let storage = &storage;
        async move {
            let added = storage.add_session(session, None, ROOMY, NOW);
            added.await.unwrap().is_some()
        }
    };
    storage
        .insert_scim_user(scim_user("u-alice", true, Some("subject-a")))
        .await
        .unwrap();
    storage
        .insert_scim_user(scim_user("u-bob", false, Some("subject-b")))
        .await
        .unwrap();

    assert!(add(bound("a-1", "u-alice", "subject-a")).await);
    assert!(!add(bound("a-2", "u-alice", "another-subject")).await);
    assert!(!add(bound("b-1", "u-bob", "subject-b")).await, "a deactivated user");
    assert!(!add(bound("c-1", "u-carol", "subject-c")).await, "a user the directory lacks");
    storage.remove_scim_user("u-alice").await.unwrap();
    assert!(!add(bound("a-3", "u-alice", "subject-a")).await, "a removed user");
    // A session a `login.users` entry bound does not depend on the directory.
    assert!(add(session("c-2", "u-carol", NOW + 900)).await);
    assert_eq!(keys(&storage).await, ["c-2"]);
}

conformance!(
    another_instance_reads_sessions_only_after_they_change,
    adding_a_session_ends_the_ones_that_expire_first_past_a_cap,
    a_cap_too_small_to_keep_a_session_beside_the_new_one_is_refused,
    a_proof_renews_one_session_of_its_account_once,
    concurrent_changes_from_two_instances_keep_the_rules,
    removals_end_one_session_or_all_of_an_account,
    deprovisioning_or_rebinding_a_scim_user_ends_its_sessions,
    a_scim_bound_session_is_stored_only_while_the_directory_binds_it,
);
