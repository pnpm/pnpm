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
    SESSION_PREFIX,
    SessionUser,
    handoffs::Handoff,
    random_secret,
    rejected,
    stored_sessions::{
        HeldSessions,
        SessionRecord,
    },
    web_login::WebLogins,
};
use pnpr_error::Result;

/// Browser sign-ins on this process: the sessions pnpr issued, the
/// handoff codes that carry a session to the web UI, and pending web login
/// sessions for CLI authentication.
#[derive(Default)]
pub(super) struct BrowserSessions {
    pub(super) sessions: Mutex<HeldSessions>,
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

impl Session {
    fn limits(&self, now: i64) -> SessionLimits {
        SessionLimits {
            expires: self.expires,
            writes_until: Some(self.writes_until).filter(|until| *until > now),
        }
    }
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

#[expect(
    clippy::missing_panics_doc,
    reason = "the session lock guards maps whose updates do not panic"
)]
impl OidcState {
    /// Resolves only pnpr-issued browser sessions. Unknown or expired session tokens fail closed.
    pub fn session(&self, raw: &str) -> Result<Option<SessionUser>> {
        if !raw.starts_with(SESSION_PREFIX) {
            return Ok(None);
        }
        self.read_session(&Self::session_key(raw), |session, _| session.user.clone())
            .map(Some)
            .ok_or_else(rejected)
    }

    /// The limits of the unexpired browser session `raw`.
    pub fn session_limits(&self, raw: &str) -> Option<SessionLimits> {
        if !raw.starts_with(SESSION_PREFIX) {
            return None;
        }
        self.read_session(&Self::session_key(raw), Session::limits)
    }

    /// The user and limits of the unexpired browser session stored under
    /// [`key`](Self::session_key), for a credential that names its session
    /// without carrying its token.
    pub fn session_by_key(&self, key: &str) -> Option<(SessionUser, SessionLimits)> {
        self.read_session(key, |session, now| (session.user.clone(), session.limits(now)))
    }

    /// What `read` takes from the session under `key` and the current time in
    /// Unix seconds, while the session is unexpired.
    fn read_session<Read>(
        &self,
        key: &str,
        read: impl FnOnce(&Session, i64) -> Read,
    ) -> Option<Read> {
        let now = Timestamp::now().as_second();
        let sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        sessions
            .get(key)
            .filter(|session| session.expires > now)
            .map(|session| read(session, now))
    }

    /// Stop holding the browser sessions of `user_id` on this process,
    /// returning how many there were. For the paths that react to a change
    /// of the SCIM directory, whose write removes the stored sessions. The
    /// stored sessions applied next restore any that the store still holds.
    pub fn revoke_user_sessions(&self, user_id: &str) -> usize {
        self.browser.sessions
            .lock()
            .expect("OIDC session mutex poisoned")
            .forget_account(user_id)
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
