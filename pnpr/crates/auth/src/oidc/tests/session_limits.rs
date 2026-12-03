use super::{
    Duration,
    LoginReturn,
    OidcState,
    SessionUser,
    Timestamp,
};
use crate::oidc::SessionRecord;

const HOUR: i64 = 3600;
const DAY: Duration = Duration::from_hours(24);

fn state() -> OidcState {
    OidcState::new(&[], "https://registry.example").unwrap()
}

fn user(name: &str) -> SessionUser {
    SessionUser { user_id: name.to_string(), teams: Vec::new(), binding: None }
}

/// The session of a sign-in of `name` with `lifetime`, held by `state`.
fn sign_in(state: &OidcState, name: &str, lifetime: Duration) -> String {
    let token_expiration = Timestamp::now().as_second() + 2 * HOUR;
    state
        .issue_session(user(name), token_expiration, lifetime, LoginReturn::Token)
        .unwrap()
        .token
}

/// The record of a session of `name` with the token `token`.
fn record(token: &str, name: &str) -> SessionRecord {
    let now = Timestamp::now().as_second();
    SessionRecord {
        key: OidcState::session_key(token),
        user: user(name),
        expires: now + HOUR,
        writes_until: now + 60,
    }
}

fn keys(tokens: &[&str]) -> Vec<String> {
    tokens
        .iter()
        .map(|token| OidcState::session_key(token))
        .collect()
}

#[test]
fn a_session_lifetime_outlasts_the_write_window() {
    let state = state();
    let now = Timestamp::now().as_second();
    let limits = state
        .session_limits(&sign_in(&state, "alice", DAY))
        .unwrap();
    assert!((now + 24 * HOUR..=now + 24 * HOUR + 5).contains(&limits.expires), "{limits:?}");
    let writes_until = limits.writes_until.unwrap();
    assert!((now + HOUR..=now + HOUR + 5).contains(&writes_until), "{limits:?}");
}

#[test]
fn a_session_never_writes_past_its_lifetime() {
    let state = state();
    let session = sign_in(&state, "alice", Duration::from_mins(1));
    let limits = state.session_limits(&session).unwrap();
    assert_eq!(limits.writes_until, Some(limits.expires));
}

#[test]
fn a_session_past_its_write_window_still_authenticates() {
    let state = state();
    let stale = SessionRecord {
        writes_until: Timestamp::now().as_second() - 1,
        ..record("pnpr_oidc_stale", "alice")
    };
    state.admit_session(stale, 1);
    let limits = state.session_limits("pnpr_oidc_stale").unwrap();
    assert_eq!(limits.writes_until, None);
    let held = state
        .session("pnpr_oidc_stale")
        .unwrap()
        .unwrap();
    assert_eq!(held.user_id, "alice");
}

#[test]
fn the_sessions_held_follow_the_store() {
    let state = state();
    state.admit_session(record("pnpr_oidc_a", "alice"), 1);
    state.admit_session(record("pnpr_oidc_b", "bob"), 2);
    assert_eq!(state.stored_generation(), None);

    state.end_stored_sessions(&keys(&["pnpr_oidc_a"]), 3);
    assert!(state.session("pnpr_oidc_a").is_err());
    assert!(state.session("pnpr_oidc_b").is_ok());

    assert!(state.replace_stored_sessions(vec![record("pnpr_oidc_c", "carol")], 4));
    assert_eq!(state.stored_generation(), Some(4));
    assert!(state.session("pnpr_oidc_c").is_ok());
    assert!(state.session("pnpr_oidc_b").is_err(), "the store no longer holds it");
}

/// The store commits a renewal at generation 5 and a sign-out of the same
/// session at 6, and they reach this process the other way round.
#[test]
fn a_change_that_arrives_after_a_later_one_does_not_undo_it() {
    let state = state();
    state.admit_session(record("pnpr_oidc_a", "alice"), 4);

    state.end_stored_sessions(&keys(&["pnpr_oidc_a"]), 6);
    state.admit_session(record("pnpr_oidc_a", "alice"), 5);
    assert!(state.session("pnpr_oidc_a").is_err(), "the earlier renewal brings nothing back");

    // The same for an account's sessions that were all ended.
    state.end_account_sessions("bob", 8);
    state.admit_session(record("pnpr_oidc_b", "bob"), 7);
    assert!(state.session("pnpr_oidc_b").is_err());
    state.admit_session(record("pnpr_oidc_b2", "bob"), 9);
    assert!(state.session("pnpr_oidc_b2").is_ok(), "a sign-in after it is held");
}

#[test]
fn ending_an_accounts_sessions_keeps_the_ones_admitted_since() {
    let state = state();
    state.admit_session(record("pnpr_oidc_old", "alice"), 2);
    state.admit_session(record("pnpr_oidc_new", "alice"), 6);
    state.admit_session(record("pnpr_oidc_bob", "bob"), 3);

    state.end_account_sessions("alice", 5);

    assert!(state.session("pnpr_oidc_old").is_err());
    assert!(state.session("pnpr_oidc_new").is_ok());
    assert!(state.session("pnpr_oidc_bob").is_ok());
}

/// Stored sessions are read at one generation and can be applied after
/// changes the store committed later.
#[test]
fn stored_sessions_do_not_undo_what_is_newer_than_them() {
    let state = state();
    state.admit_session(record("pnpr_oidc_new", "alice"), 7);
    state.end_stored_sessions(&keys(&["pnpr_oidc_ended"]), 8);
    state.end_account_sessions("carol", 9);
    let stored = || {
        vec![
            record("pnpr_oidc_ended", "alice"),
            record("pnpr_oidc_carol", "carol"),
            record("pnpr_oidc_bob", "bob"),
        ]
    };

    // Read at generation 6: it lacks the sign-in and still lists what ended.
    assert!(state.replace_stored_sessions(stored(), 6));
    assert!(state.session("pnpr_oidc_new").is_ok());
    assert!(state.session("pnpr_oidc_ended").is_err());
    assert!(state.session("pnpr_oidc_carol").is_err());
    assert!(state.session("pnpr_oidc_bob").is_ok());

    // Read at generation 9, the stored sessions decide all of it.
    assert!(state.replace_stored_sessions(vec![record("pnpr_oidc_new", "alice")], 9));
    assert!(state.session("pnpr_oidc_new").is_ok());
    assert!(state.session("pnpr_oidc_bob").is_err());
    state.admit_session(record("pnpr_oidc_carol", "carol"), 10);
    assert!(state.session("pnpr_oidc_carol").is_ok());
}

#[test]
fn stored_sessions_older_than_the_ones_applied_are_left_out() {
    let state = state();
    assert!(state.replace_stored_sessions(vec![record("pnpr_oidc_a", "alice")], 8));

    // Another replica signed the session out at 8, and a read from 7 lands last.
    assert!(!state.replace_stored_sessions(vec![record("pnpr_oidc_gone", "alice")], 7));

    assert_eq!(state.stored_generation(), Some(8));
    assert!(state.session("pnpr_oidc_gone").is_err());
    assert!(state.session("pnpr_oidc_a").is_ok());
}

/// The stored sessions at a generation reflect every change up to it, so a
/// sign-in from before them that arrives later is one the store has ended.
#[test]
fn a_change_older_than_the_stored_sessions_applied_adds_nothing() {
    let state = state();
    state.admit_session(record("pnpr_oidc_a", "alice"), 3);
    state.end_stored_sessions(&keys(&["pnpr_oidc_a"]), 4);
    assert!(state.replace_stored_sessions(Vec::new(), 4));

    state.admit_session(record("pnpr_oidc_a", "alice"), 3);
    state.admit_session(record("pnpr_oidc_late", "alice"), 4);

    assert!(state.session("pnpr_oidc_a").is_err());
    assert!(state.session("pnpr_oidc_late").is_err());
    state.admit_session(record("pnpr_oidc_new", "alice"), 5);
    assert!(state.session("pnpr_oidc_new").is_ok());
}

/// Applying the same stored sessions twice keeps them.
#[test]
fn stored_sessions_applied_again_at_their_generation_are_kept() {
    let state = state();
    assert!(state.replace_stored_sessions(vec![record("pnpr_oidc_a", "alice")], 4));
    assert!(state.replace_stored_sessions(vec![record("pnpr_oidc_a", "alice")], 4));
    assert!(state.session("pnpr_oidc_a").is_ok());
}

#[test]
fn revoking_an_account_here_drops_only_its_sessions() {
    let state = state();
    state.admit_session(record("pnpr_oidc_a", "alice"), 1);
    state.admit_session(record("pnpr_oidc_a2", "alice"), 2);
    state.admit_session(record("pnpr_oidc_b", "bob"), 3);

    assert!(state.replace_stored_sessions(Vec::new(), 0));
    assert_eq!(state.stored_generation(), Some(0));

    assert_eq!(state.revoke_user_sessions("alice"), 2);

    assert!(state.session("pnpr_oidc_a").is_err());
    assert!(state.session("pnpr_oidc_b").is_ok());
    // The store has not confirmed the removal, so its sessions are read
    // whether or not their generation moved.
    assert_eq!(state.stored_generation(), None);
    assert_eq!(state.revoke_user_sessions("carol"), 0);
    let restored = vec![record("pnpr_oidc_a2", "alice"), record("pnpr_oidc_b", "bob")];
    assert!(state.replace_stored_sessions(restored, 3));
    assert_eq!(state.stored_generation(), Some(3));
    assert!(state.session("pnpr_oidc_a2").is_ok(), "the store still holds it");
    assert!(state.session("pnpr_oidc_a").is_err());
}
