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
    stored_sessions::SessionRecord,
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

pub(super) struct Session {
    pub(super) user: SessionUser,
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

/// A verified sign-in. Its session authenticates no request until the
/// server has stored `record` and [admitted](OidcState::admit_session) it.
pub struct LoginSession {
    pub token: String,
    pub expires: i64,
    pub returns_to: LoginReturn,
    /// The session of the sign-in.
    pub record: SessionRecord,
    /// The key of the session whose write challenge the sign-in answers.
    pub renews: Option<String>,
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

    /// The session of a sign-in whose ID token expires at
    /// `token_expiration`. It authenticates requests for `lifetime`, and
    /// writes until the earliest of its expiry, `token_expiration`, and
    /// [`WRITE_WINDOW`] from now.
    pub(super) fn prepare_session(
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
        let token = format!("{SESSION_PREFIX}{}", random_secret()?);
        let record = SessionRecord { key: Self::session_key(&token), user, expires, writes_until };
        let renews = self.session_to_renew(&returns_to);
        Ok(LoginSession { token, expires, returns_to, record, renews })
    }

    /// The key of the session that a sign-in returning to `returns_to` is to
    /// renew, when it answers a write challenge.
    fn session_to_renew(&self, returns_to: &LoginReturn) -> Option<String> {
        let LoginReturn::Cli { login_id } = returns_to else {
            return None;
        };
        let logins = self.browser.web_logins.lock().expect("OIDC web login mutex poisoned");
        logins.entries.get(login_id).and_then(|login| login.renews.clone())
    }
}

fn seconds(duration: Duration) -> i64 {
    i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
}
