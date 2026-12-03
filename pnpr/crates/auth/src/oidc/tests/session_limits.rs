use super::{
    Duration,
    LoginReturn,
    OidcState,
    SessionUser,
    Timestamp,
};
use pnpr_config::oidc::OidcTeamGrant;

const HOUR: i64 = 3600;
const DAY: Duration = Duration::from_hours(24);

fn state() -> OidcState {
    OidcState::new(&[], "https://registry.example").unwrap()
}

fn user(name: &str) -> SessionUser {
    SessionUser { user_id: name.to_string(), teams: Vec::new(), binding: None }
}

/// A session of `name` that a sign-in just issued with `lifetime`.
fn sign_in(state: &OidcState, name: &str, lifetime: Duration) -> String {
    let token_expiration = Timestamp::now().as_second() + 2 * HOUR;
    state
        .issue_session(user(name), token_expiration, lifetime, LoginReturn::Token)
        .unwrap()
        .token
}

/// End the write window of every session, as an hour passing does.
fn end_write_windows(state: &OidcState) {
    state.browser.sessions
        .lock()
        .unwrap()
        .values_mut()
        .for_each(|session| session.writes_until = 0);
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
    let session = sign_in(&state, "alice", DAY);
    end_write_windows(&state);
    assert_eq!(state.session_limits(&session).unwrap().writes_until, None);
    assert_eq!(
        state
            .session(&session)
            .unwrap()
            .unwrap()
            .user_id,
        "alice",
    );
}

#[test]
fn a_newer_sign_in_of_the_account_renews_the_write_window() {
    let state = state();
    let session = sign_in(&state, "alice", DAY);
    end_write_windows(&state);
    let grant = OidcTeamGrant { group: "eng".to_string(), team_id: "platform".to_string() };
    let proof = state
        .issue_session(
            SessionUser { user_id: "alice".to_string(), teams: vec![grant.clone()], binding: None },
            Timestamp::now().as_second() + 2 * HOUR,
            DAY,
            LoginReturn::Token,
        )
        .unwrap()
        .token;

    assert_eq!(state.renew_session_writes(&session, &proof).as_deref(), Some("alice"));
    let renewed = state.session_limits(&session).unwrap();
    assert!(renewed.writes_until.is_some());
    assert_eq!(
        state
            .session(&session)
            .unwrap()
            .unwrap()
            .teams,
        [grant],
    );
    assert!(state.session(&proof).is_err(), "a proof renews one session");
    assert_eq!(state.renew_session_writes(&session, &proof), None);
}

#[test]
fn only_a_writable_session_of_the_same_account_renews() {
    let state = state();
    let session = sign_in(&state, "alice", DAY);
    let stale_proof = sign_in(&state, "alice", DAY);
    end_write_windows(&state);
    let other_account = sign_in(&state, "bob", DAY);

    assert_eq!(state.renew_session_writes(&session, &other_account), None);
    assert_eq!(state.renew_session_writes(&session, &stale_proof), None);
    assert_eq!(state.renew_session_writes(&session, &session), None);
    assert_eq!(state.renew_session_writes(&session, "pnpr_oidc_unknown"), None);
    assert_eq!(state.renew_session_writes(&session, "123456"), None);
    assert_eq!(state.session_limits(&session).unwrap().writes_until, None);
    assert!(state.session(&other_account).is_ok(), "a refused proof stays valid");
}

#[test]
fn an_account_holds_a_bounded_number_of_sessions() {
    let state = state();
    let bob = sign_in(&state, "bob", DAY);
    let first = sign_in(&state, "alice", Duration::from_hours(1));
    let later: Vec<String> = (0..super::super::sessions::MAX_ACCOUNT_SESSIONS)
        .map(|_| sign_in(&state, "alice", DAY))
        .collect();

    assert!(state.session(&first).is_err(), "the session that expires first ends");
    for session in &later {
        assert!(state.session(session).is_ok());
    }
    assert!(state.session(&bob).is_ok());
}

/// The sign-in that answers a write challenge must not end the challenged
/// session to make room for itself, or nothing is left to renew.
#[test]
fn answering_a_challenge_at_the_account_limit_keeps_the_challenged_session() {
    let state = state();
    let challenged = sign_in(&state, "alice", Duration::from_hours(2));
    let next_to_expire = sign_in(&state, "alice", Duration::from_hours(3));
    for _ in 2..super::super::sessions::MAX_ACCOUNT_SESSIONS {
        sign_in(&state, "alice", DAY);
    }
    end_write_windows(&state);

    let login = state.create_renewal_web_login(&challenged).unwrap();
    let login_id = state.claim_web_login(&login.user_code).unwrap();
    let proof = state
        .issue_session(
            user("alice"),
            Timestamp::now().as_second() + 2 * HOUR,
            DAY,
            LoginReturn::Cli { login_id },
        )
        .unwrap()
        .token;

    assert!(state.session(&next_to_expire).is_err(), "another session made room");
    assert!(state.renew_session_writes(&challenged, &proof).is_some());
}

#[test]
fn a_full_process_ends_the_session_that_expires_first() {
    let state = state();
    let first = sign_in(&state, "account-first", Duration::from_hours(1));
    let later: Vec<String> = (1..super::super::sessions::MAX_SESSIONS)
        .map(|index| sign_in(&state, &format!("account-{index}"), DAY))
        .collect();
    assert!(state.session(&first).is_ok());

    let newest = sign_in(&state, "account-newest", DAY);

    assert!(state.session(&first).is_err());
    assert!(state.session(&newest).is_ok());
    assert!(state.session(&later[0]).is_ok());
    let held = state.browser.sessions
        .lock()
        .unwrap()
        .len();
    assert_eq!(held, super::super::sessions::MAX_SESSIONS);
}
