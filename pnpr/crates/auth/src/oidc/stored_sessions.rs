//! The browser sessions this process holds are a copy of the session store,
//! which decides every change. The server applies what the store accepted
//! through the functions here.

use super::{
    OidcState,
    SessionUser,
    sessions::Session,
};

/// A browser session as the store holds it. Times are Unix seconds.
#[derive(Debug, Clone)]
pub struct SessionRecord {
    /// The [key](OidcState::session_key) of the session's token.
    pub key: String,
    pub user: SessionUser,
    pub expires: i64,
    pub writes_until: i64,
}

impl From<SessionRecord> for Session {
    fn from(record: SessionRecord) -> Self {
        Session { user: record.user, expires: record.expires, writes_until: record.writes_until }
    }
}

impl OidcState {
    /// The key a session is stored under: a hash of its token, so the store
    /// never holds a usable credential.
    #[must_use]
    pub fn session_key(raw: &str) -> String {
        super::super::sha256_hex(raw.as_bytes())
    }

    /// Hold `record`, which the store accepted, in place of any session with
    /// its key.
    pub fn admit_session(&self, record: SessionRecord) {
        let mut sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        sessions.insert(record.key.clone(), record.into());
    }

    /// End the sessions with these keys, which the store no longer holds.
    pub fn end_stored_sessions(&self, keys: &[String]) {
        let mut sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        for key in keys {
            sessions.remove(key);
        }
    }

    /// Replace the sessions held here with `stored`, the store's.
    pub fn replace_stored_sessions(&self, stored: Vec<SessionRecord>) {
        let replacement = stored
            .into_iter()
            .map(|record| (record.key.clone(), record.into()))
            .collect();
        *self.browser.sessions.lock().expect("OIDC session mutex poisoned") = replacement;
    }
}
