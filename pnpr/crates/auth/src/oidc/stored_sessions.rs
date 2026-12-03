//! The browser sessions this process holds are a copy of the session store,
//! which decides every change. The server applies what the store accepted:
//! single changes as it makes them, and the whole of the stored sessions as
//! it rereads them.
//!
//! Those can arrive in another order than the store committed them. Every
//! entry therefore keeps the generation of the store it came from, and what
//! arrives only replaces what is older, so the copy ends up the same in any
//! order.

use std::collections::HashMap;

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

/// The sessions held, by key.
#[derive(Default)]
pub(super) struct HeldSessions {
    entries: HashMap<String, Held>,
    /// The generation at which each account's sessions were last all ended,
    /// until stored sessions at least that new are applied. A session of the
    /// account from before it is not held.
    account_ends: HashMap<String, u64>,
    /// The generation of the stored sessions last applied. They reflect
    /// every change the store committed up to it.
    stored_at: Option<u64>,
    /// Whether sessions were dropped without a change of the store behind
    /// it, and no stored sessions were applied since. The store decides
    /// which of them stay ended.
    is_unconfirmed: bool,
}

struct Held {
    /// `None` marks a session ended at `generation`, kept until stored
    /// sessions at least that new are applied, so an earlier change that
    /// arrives later does not bring it back.
    session: Option<Session>,
    generation: u64,
}

impl HeldSessions {
    pub(super) fn get(&self, key: &str) -> Option<&Session> {
        self.entries.get(key)?.session.as_ref()
    }

    /// How many sessions are held.
    pub(super) fn len(&self) -> usize {
        self.entries
            .values()
            .filter(|held| held.session.is_some())
            .count()
    }

    #[cfg(test)]
    pub(super) fn live_mut(&mut self) -> impl Iterator<Item = &mut Session> {
        self.entries.values_mut().filter_map(|held| held.session.as_mut())
    }

    /// Stop holding the sessions of `user_id`, without a change of the store
    /// behind it. Returns how many there were.
    pub(super) fn forget_account(&mut self, user_id: &str) -> usize {
        let before = self.len();
        self.entries.retain(|_, held| !held.is_of(user_id));
        let forgotten = before - self.len();
        self.is_unconfirmed |= forgotten > 0;
        forgotten
    }

    /// Whether the stored sessions last applied reflect a change the store
    /// committed at `generation`, which then has nothing to add here.
    fn reflects(&self, generation: u64) -> bool {
        self.stored_at.is_some_and(|stored_at| generation <= stored_at)
    }

    fn is_newer_than_held(&self, key: &str, generation: u64) -> bool {
        self.entries
            .get(key)
            .is_none_or(|held| held.generation < generation)
    }

    fn admit(&mut self, record: SessionRecord, generation: u64) {
        let ended_since = self.account_ends
            .get(&record.user.user_id)
            .is_some_and(|ended_at| *ended_at > generation);
        if self.reflects(generation)
            || ended_since
            || !self.is_newer_than_held(&record.key, generation)
        {
            return;
        }
        self.hold(record, generation);
    }

    fn hold(&mut self, record: SessionRecord, generation: u64) {
        let key = record.key.clone();
        self.entries.insert(key, Held { session: Some(record.into()), generation });
    }

    fn end(&mut self, key: &str, generation: u64) {
        if !self.reflects(generation) && self.is_newer_than_held(key, generation) {
            self.entries.insert(key.to_string(), Held { session: None, generation });
        }
    }

    fn end_account(&mut self, user_id: &str, generation: u64) {
        if self.reflects(generation) {
            return;
        }
        self.entries.retain(|_, held| !held.is_of(user_id) || held.generation > generation);
        let ended_at = self.account_ends.entry(user_id.to_string()).or_default();
        *ended_at = (*ended_at).max(generation);
    }

    /// Hold `stored`, the store's sessions at `generation`, in place of
    /// everything that is not newer. Reports whether it did: stored sessions
    /// older than the ones last applied are left out.
    fn replace(&mut self, stored: Vec<SessionRecord>, generation: u64) -> bool {
        if self.stored_at.is_some_and(|stored_at| generation < stored_at) {
            return false;
        }
        // What stays is newer than `stored` and wins over it.
        self.entries.retain(|_, held| held.generation > generation);
        self.account_ends.retain(|_, ended_at| *ended_at > generation);
        for record in stored {
            let is_superseded = self.entries.contains_key(&record.key)
                || self.account_ends.contains_key(&record.user.user_id);
            if !is_superseded {
                self.hold(record, generation);
            }
        }
        self.stored_at = Some(generation);
        self.is_unconfirmed = false;
        true
    }
}

impl Held {
    fn is_of(&self, user_id: &str) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.user.user_id == user_id)
    }
}

impl OidcState {
    /// The key a session is stored under: a hash of its token, so the store
    /// never holds a usable credential.
    #[must_use]
    pub fn session_key(raw: &str) -> String {
        super::super::sha256_hex(raw.as_bytes())
    }

    /// Whether `raw` has the shape of a session token, so a store lookup for
    /// it can find something.
    #[must_use]
    pub fn is_session_token(raw: &str) -> bool {
        raw.starts_with(super::SESSION_PREFIX)
    }

    fn held(&self) -> std::sync::MutexGuard<'_, HeldSessions> {
        self.browser.sessions.lock().expect("OIDC session mutex poisoned")
    }

    /// The generation of the stored sessions last
    /// [applied](Self::replace_stored_sessions), while they are still what
    /// decides the sessions held. `None` before the first, and after
    /// [`Self::revoke_user_sessions`] dropped sessions, which leaves the
    /// store to say which of them ended.
    pub fn stored_generation(&self) -> Option<u64> {
        let held = self.held();
        held.stored_at.filter(|_| !held.is_unconfirmed)
    }

    /// Hold `record`, which the store accepted at `generation`.
    pub fn admit_session(&self, record: SessionRecord, generation: u64) {
        self.held().admit(record, generation);
    }

    /// End the sessions with these keys, which the store removed at
    /// `generation`.
    pub fn end_stored_sessions(&self, keys: &[String], generation: u64) {
        let mut held = self.held();
        for key in keys {
            held.end(key, generation);
        }
    }

    /// End the sessions of `user_id`, all of which the store removed at
    /// `generation`.
    pub fn end_account_sessions(&self, user_id: &str, generation: u64) {
        self.held().end_account(user_id, generation);
    }

    /// Hold `stored`, the store's sessions at `generation`, in place of what
    /// is held and not newer. Reports whether it did: stored sessions older
    /// than the ones last applied are left out.
    pub fn replace_stored_sessions(&self, stored: Vec<SessionRecord>, generation: u64) -> bool {
        self.held().replace(stored, generation)
    }
}
