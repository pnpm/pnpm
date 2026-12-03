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
    let now = Timestamp::now().as_second();
    let record = SessionRecord {
        key: OidcState::session_key("pnpr_oidc_stale"),
        user: user("alice"),
        expires: now + HOUR,
        writes_until: now - 1,
    };
    state.admit_session(record);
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
    let now = Timestamp::now().as_second();
    let record = |token: &str, name: &str| SessionRecord {
        key: OidcState::session_key(token),
        user: user(name),
        expires: now + HOUR,
        writes_until: now + 60,
    };
    let unstored = sign_in(&state, "alice", DAY);
    state.admit_session(record("pnpr_oidc_a", "alice"));
    state.admit_session(record("pnpr_oidc_b", "bob"));

    state.end_stored_sessions(&[OidcState::session_key("pnpr_oidc_a")]);
    assert!(state.session("pnpr_oidc_a").is_err());
    assert!(state.session("pnpr_oidc_b").is_ok());

    state.replace_stored_sessions(vec![record("pnpr_oidc_c", "carol")]);
    assert!(state.session("pnpr_oidc_c").is_ok());
    assert!(state.session("pnpr_oidc_b").is_err(), "the store no longer holds it");
    assert!(state.session(&unstored).is_err());
}
