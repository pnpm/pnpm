use jiff::Timestamp;
use std::{
    collections::HashMap,
    sync::Mutex,
    time::Duration,
};

use serde::{
    Deserialize,
    Serialize,
};

use super::{
    MAX_ENTRIES,
    OidcState,
    RegistryError,
    Result,
    SESSION_PREFIX,
    SessionUser,
    handoffs::Handoff,
    random_secret,
    rejected,
    unavailable,
    web_login::WebLogins,
};

/// Browser sign-ins on this process: the sessions pnpr issued, the
/// handoff codes that carry a session to the web UI, and pending web login
/// sessions for CLI authentication.
#[derive(Default)]
pub(super) struct BrowserSessions {
    pub(super) sessions: Mutex<HashMap<String, Session>>,
    pub(super) handoffs: Mutex<HashMap<String, Handoff>>,
    pub(super) web_logins: Mutex<WebLogins>,
}

/// How long after a sign-in its session may write, unless the ID token
/// expires first.
const WRITE_WINDOW: Duration = Duration::from_hours(1);

/// How many sessions one account holds. A further sign-in ends the one that
/// expires first, so repeated sign-ins cannot fill [`MAX_ENTRIES`].
pub(super) const MAX_ACCOUNT_SESSIONS: usize = 16;

pub(super) struct Session {
    user: SessionUser,
    /// When the session stops authenticating requests, in Unix seconds.
    pub(super) expires: i64,
    /// When the session stops authenticating writes, never after `expires`.
    pub(super) writes_until: i64,
}

/// What an unexpired browser session may still do, in Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionLimits {
    pub expires: i64,
    /// `None` once the session can only read.
    pub writes_until: Option<i64>,
}

pub struct LoginSession {
    pub token: String,
    pub expires: i64,
    pub returns_to: LoginReturn,
}

/// Where a browser goes after signing in.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginReturn {
    /// A page that shows the token, to copy into an `.npmrc`.
    #[default]
    Token,
    /// The web UI, which redeems a [handoff code](OidcState::hand_off) for
    /// the token.
    Ui,
    /// The CLI web login (`/-/v1/login`) that a browser claimed with its
    /// user code.
    Cli { login_id: String },
}

impl OidcState {
    /// Resolves only pnpr-issued browser sessions. Unknown or expired session tokens fail closed.
    pub fn session(&self, raw: &str) -> Result<Option<SessionUser>> {
        if !raw.starts_with(SESSION_PREFIX) {
            return Ok(None);
        }
        let now = Timestamp::now().as_second();
        let mut sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        let hash = super::super::sha256_hex(raw.as_bytes());
        if let Some(session) = sessions.get(&hash)
            && session.expires > now
        {
            return Ok(Some(session.user.clone()));
        }
        sessions.remove(&hash);
        Err(rejected())
    }

    /// The limits of the unexpired browser session `raw`.
    pub fn session_limits(&self, raw: &str) -> Option<SessionLimits> {
        if !raw.starts_with(SESSION_PREFIX) {
            return None;
        }
        let now = Timestamp::now().as_second();
        let sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        sessions
            .get(&super::super::sha256_hex(raw.as_bytes()))
            .filter(|session| session.expires > now)
            .map(|session| SessionLimits {
                expires: session.expires,
                writes_until: Some(session.writes_until).filter(|until| *until > now),
            })
    }

    /// Let the session `raw` write again on the strength of `proof`, a
    /// session its account signed in to since. `raw` takes the write window
    /// and team grants of `proof`, and `proof` is revoked. Returns whether
    /// `raw` was renewed.
    pub fn renew_session_writes(&self, raw: &str, proof: &str) -> bool {
        if !proof.starts_with(SESSION_PREFIX) {
            return false;
        }
        let now = Timestamp::now().as_second();
        let session_hash = super::super::sha256_hex(raw.as_bytes());
        let proof_hash = super::super::sha256_hex(proof.as_bytes());
        let mut sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        let proves = |session: &Session, proof: &Session| {
            session.expires > now
                && proof.writes_until > now
                && proof.user.user_id == session.user.user_id
        };
        let renews = session_hash != proof_hash
            && sessions
                .get(&session_hash)
                .zip(sessions.get(&proof_hash))
                .is_some_and(|(session, proof)| proves(session, proof));
        if !renews {
            return false;
        }
        let proof = sessions.remove(&proof_hash).expect("the proof was just read");
        let session = sessions.get_mut(&session_hash).expect("the session was just read");
        session.writes_until = proof.writes_until.min(session.expires);
        session.user.teams = proof.user.teams;
        true
    }

    pub fn revoke_session(&self, raw: &str) -> bool {
        self.browser.sessions
            .lock()
            .expect("OIDC session mutex poisoned")
            .remove(&super::super::sha256_hex(raw.as_bytes()))
            .is_some()
    }

    /// Revoke every browser session `user_id` holds on this process,
    /// returning how many there were.
    pub fn revoke_user_sessions(&self, user_id: &str) -> usize {
        let mut sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        let before = sessions.len();
        sessions.retain(|_, session| session.user.user_id != user_id);
        before - sessions.len()
    }

    /// Revoke browser sessions when a failed password operation still committed.
    pub fn revoke_committed_password_sessions(&self, error: &RegistryError) -> usize {
        error
            .committed_password_user()
            .map(|user_id| self.revoke_user_sessions(user_id))
            .unwrap_or(0)
    }

    /// Issue a session for a sign-in whose ID token expires at
    /// `token_expiration`. The session writes until the earlier of that and
    /// [`WRITE_WINDOW`], and authenticates requests for `lifetime`, or for
    /// as long as it writes when `lifetime` is `None`.
    pub(super) fn issue_session(
        &self,
        user: SessionUser,
        token_expiration: i64,
        lifetime: Option<Duration>,
        returns_to: LoginReturn,
    ) -> Result<LoginSession> {
        let now = Timestamp::now().as_second();
        let writes_until = token_expiration.min(now.saturating_add(seconds(WRITE_WINDOW)));
        if writes_until <= now {
            return Err(rejected());
        }
        let expires =
            lifetime.map_or(writes_until, |lifetime| now.saturating_add(seconds(lifetime)));
        let limits = SessionLimits { expires, writes_until: Some(writes_until.min(expires)) };
        let token = self.store_session(user, limits)?;
        Ok(LoginSession { token, expires, returns_to })
    }

    /// Store a session with `limits` and return its token.
    fn store_session(&self, user: SessionUser, limits: SessionLimits) -> Result<String> {
        let now = Timestamp::now().as_second();
        let token = format!("{SESSION_PREFIX}{}", random_secret()?);
        let mut sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        sessions.retain(|_, session| session.expires > now);
        end_surplus_sessions(&mut sessions, &user.user_id);
        if sessions.len() >= MAX_ENTRIES {
            return Err(unavailable());
        }
        let session = Session {
            user,
            expires: limits.expires,
            writes_until: limits.writes_until.unwrap_or(now),
        };
        sessions.insert(super::super::sha256_hex(token.as_bytes()), session);
        Ok(token)
    }

    /// A session with `limits` that no sign-in backs, for tests of the code
    /// that authenticates requests.
    #[cfg(feature = "testing")]
    pub fn issue_session_for_tests(
        &self,
        user: SessionUser,
        limits: SessionLimits,
    ) -> Result<String> {
        self.store_session(user, limits)
    }
}

/// End the sessions of `user_id` that expire first until one more fits under
/// [`MAX_ACCOUNT_SESSIONS`].
fn end_surplus_sessions(sessions: &mut HashMap<String, Session>, user_id: &str) {
    let mut held: Vec<(i64, String)> = sessions
        .iter()
        .filter(|(_, session)| session.user.user_id == user_id)
        .map(|(hash, session)| (session.expires, hash.clone()))
        .collect();
    let surplus = (held.len() + 1).saturating_sub(MAX_ACCOUNT_SESSIONS);
    held.sort_unstable();
    for (_, hash) in held.into_iter().take(surplus) {
        sessions.remove(&hash);
    }
}

fn seconds(duration: Duration) -> i64 {
    i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
}
