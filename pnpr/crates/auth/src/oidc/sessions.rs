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
    OidcState,
    Result,
    SESSION_PREFIX,
    SessionUser,
    handoffs::Handoff,
    random_secret,
    rejected,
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

/// How many sessions one account holds, so its repeated sign-ins cannot fill
/// [`MAX_SESSIONS`].
pub(super) const MAX_ACCOUNT_SESSIONS: usize = 16;

/// How many sessions the process holds. Past either limit a sign-in ends the
/// session that expires first, because refusing it would lock everyone out
/// for as long as the sessions live.
pub(super) const MAX_SESSIONS: usize = 16_384;

pub(super) struct Session {
    pub(super) user: SessionUser,
    /// When the session stops authenticating requests, in Unix seconds.
    pub(super) expires: i64,
    /// When the session stops authenticating writes, never after `expires`.
    pub(super) writes_until: i64,
    /// Whether the session store holds the session. A session issued here
    /// is not stored until the server has written it.
    pub(super) stored: bool,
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
    /// The keys of the sessions that issuing this one ended to make room.
    pub ended: Vec<String>,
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
    /// session its account signed in to since. `raw` takes the write window,
    /// team grants, and binding of `proof`, and `proof` is revoked. Returns the
    /// account ID when `raw` was renewed.
    pub fn renew_session_writes(&self, raw: &str, proof: &str) -> Option<String> {
        if !proof.starts_with(SESSION_PREFIX) {
            return None;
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
            return None;
        }
        let proof = sessions.remove(&proof_hash).expect("the proof was just read");
        let session = sessions.get_mut(&session_hash).expect("the session was just read");
        session.writes_until = proof.writes_until.min(session.expires);
        session.user.teams = proof.user.teams;
        session.user.binding = proof.user.binding;
        Some(session.user.user_id.clone())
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

    /// Issue a session for a sign-in whose ID token expires at
    /// `token_expiration`. The session authenticates requests for `lifetime`,
    /// and writes until the earliest of its expiry, `token_expiration`, and
    /// [`WRITE_WINDOW`] from now.
    pub(super) fn issue_session(
        &self,
        user: SessionUser,
        token_expiration: i64,
        lifetime: Duration,
        returns_to: LoginReturn,
    ) -> Result<LoginSession> {
        let now = Timestamp::now().as_second();
        let expires = now.saturating_add(seconds(lifetime));
        let writes_until = token_expiration
            .min(now.saturating_add(seconds(WRITE_WINDOW)))
            .min(expires);
        if writes_until <= now {
            return Err(rejected());
        }
        let limits = SessionLimits { expires, writes_until: Some(writes_until) };
        let renews = self.session_to_renew(&returns_to);
        let (token, ended) = self.keep_session(user, limits, renews.as_deref())?;
        Ok(LoginSession { token, expires, returns_to, ended })
    }

    /// The hash of the session that a sign-in returning to `returns_to` is to
    /// renew, when it answers a write challenge.
    fn session_to_renew(&self, returns_to: &LoginReturn) -> Option<String> {
        let LoginReturn::Cli { login_id } = returns_to else {
            return None;
        };
        let logins = self.browser.web_logins.lock().expect("OIDC web login mutex poisoned");
        logins.entries.get(login_id).and_then(|login| login.renews.clone())
    }

    /// Keep a session with `limits`. Returns its token and the keys of the
    /// sessions ended to make room for it, which never include `kept`.
    fn keep_session(
        &self,
        user: SessionUser,
        limits: SessionLimits,
        kept: Option<&str>,
    ) -> Result<(String, Vec<String>)> {
        let now = Timestamp::now().as_second();
        let token = format!("{SESSION_PREFIX}{}", random_secret()?);
        let mut sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        sessions.retain(|_, session| session.expires > now);
        let mut ended = make_room(&mut sessions, (MAX_ACCOUNT_SESSIONS, kept), |session| {
            session.user.user_id == user.user_id
        });
        ended.extend(make_room(&mut sessions, (MAX_SESSIONS, kept), |_| true));
        let session = Session {
            user,
            expires: limits.expires,
            writes_until: limits.writes_until.unwrap_or(now),
            stored: false,
        };
        sessions.insert(super::super::sha256_hex(token.as_bytes()), session);
        Ok((token, ended))
    }

    /// A session with `limits` that no sign-in backs, for tests of the code
    /// that authenticates requests.
    #[cfg(feature = "testing")]
    pub fn issue_session_for_tests(
        &self,
        user: SessionUser,
        limits: SessionLimits,
    ) -> Result<String> {
        self.keep_session(user, limits, None).map(|(token, _)| token)
    }
}

/// End the sessions that `counts` selects and that expire first, until one
/// more of them fits under `limit`. The session hashed `kept` counts but is
/// never ended. Returns the keys of the ended sessions.
fn make_room(
    sessions: &mut HashMap<String, Session>,
    (limit, kept): (usize, Option<&str>),
    counts: impl Fn(&Session) -> bool,
) -> Vec<String> {
    let mut counted = sessions
        .values()
        .filter(|session| counts(session))
        .count();
    let mut ended = Vec::new();
    while counted >= limit {
        let first_to_expire = sessions
            .iter()
            .filter(|(hash, _)| Some(hash.as_str()) != kept)
            .filter(|(_, session)| counts(session))
            .min_by_key(|&(hash, session)| (session.expires, hash))
            .map(|(hash, _)| hash.clone());
        let Some(hash) = first_to_expire else {
            break;
        };
        sessions.remove(&hash);
        ended.push(hash);
        counted -= 1;
    }
    ended
}

fn seconds(duration: Duration) -> i64 {
    i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
}
