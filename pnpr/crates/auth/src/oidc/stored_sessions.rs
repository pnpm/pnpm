//! What the server needs to keep the browser sessions in a store that
//! outlives the process: each session as a record, and a way to replace the
//! sessions held here with the store's.

use jiff::Timestamp;

use super::{
    OidcState,
    SessionUser,
    sessions::Session,
};

/// A browser session as a store holds it. Times are Unix seconds.
#[derive(Debug, Clone)]
pub struct SessionRecord {
    /// The [key](OidcState::session_key) of the session's token.
    pub key: String,
    pub user: SessionUser,
    pub expires: i64,
    pub writes_until: i64,
}

impl OidcState {
    /// The key a session is stored under: a hash of its token, so the store
    /// never holds a usable credential.
    #[must_use]
    pub fn session_key(raw: &str) -> String {
        super::super::sha256_hex(raw.as_bytes())
    }

    /// The record of the unexpired session `raw`.
    pub fn session_record(&self, raw: &str) -> Option<SessionRecord> {
        let now = Timestamp::now().as_second();
        let key = Self::session_key(raw);
        let sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        sessions
            .get(&key)
            .filter(|session| session.expires > now)
            .map(|session| SessionRecord {
                key: key.clone(),
                user: session.user.clone(),
                expires: session.expires,
                writes_until: session.writes_until,
            })
    }

    /// Record that the store holds the session `key`.
    pub fn mark_session_stored(&self, key: &str) {
        let mut sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        if let Some(session) = sessions.get_mut(key) {
            session.stored = true;
        }
    }

    /// Replace the sessions held here with `stored`, the store's. A session
    /// issued here that the store does not hold yet is kept, so a reload
    /// between its sign-in and its write does not drop it.
    pub fn replace_stored_sessions(&self, stored: Vec<SessionRecord>) {
        let mut sessions = self.browser.sessions.lock().expect("OIDC session mutex poisoned");
        sessions.retain(|_, session| !session.stored);
        for record in stored {
            let session = Session {
                user: record.user,
                expires: record.expires,
                writes_until: record.writes_until,
                stored: true,
            };
            sessions.entry(record.key).or_insert(session);
        }
    }
}
