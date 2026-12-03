//! The browser sessions in the database.
//!
//! The database decides every change to the sessions, so they outlive a
//! restart and two replicas cannot disagree about one. Each function here
//! runs one storage transaction and then applies its outcome to the sessions
//! this replica holds in memory, which requests are authenticated against.
//! Replicas reread the stored sessions with the rest of the
//! [managed state](super::managed_state).
//!
//! A session read back is checked against the config, so a binding or a team
//! grant removed from it ends with the next restart, as it did for sessions
//! held only in memory.

use super::{
    AppState,
    RegistryError,
    managed_state::read_with_deadline,
};
use jiff::Timestamp;
use pnpr_auth::oidc::{
    OidcState,
    SessionBinding,
    SessionRecord,
    SessionUser,
};
use pnpr_config::oidc::{
    OidcLogin,
    OidcProvider,
    OidcTeamGrant,
};
use pnpr_storage::database::{
    SessionCaps,
    StoredSession,
};
use std::sync::{
    Mutex,
    PoisonError,
};

#[cfg(test)]
mod tests;

/// How many sessions pnpr keeps. A sign-in past a cap ends the session that
/// expires first, because refusing it would lock everyone out for as long as
/// the sessions live. The account cap keeps one account's repeated sign-ins
/// from filling the total.
const CAPS: SessionCaps = SessionCaps { per_account: 16, total: 16_384 };

/// How far this replica's sessions have followed the stored ones.
#[derive(Debug, Default)]
pub(super) struct SessionState {
    progress: Mutex<Progress>,
}

#[derive(Debug, Default)]
struct Progress {
    /// The generation of the last stored sessions read. `None` before the
    /// first read.
    known: Option<u64>,
    /// The generation of the last change this replica made. Stored sessions
    /// read at an earlier generation lack it.
    changed_at: u64,
}

impl SessionState {
    fn known(&self) -> Option<u64> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner).known
    }

    /// Apply to memory a change this replica committed at `generation`.
    /// Reports whether it did. It does not when memory already holds a later
    /// state, a change or stored sessions, because the change could undo
    /// part of that. Memory then follows no generation until the stored
    /// sessions are read again.
    fn apply_change(&self, generation: u64, apply: impl FnOnce()) -> bool {
        let mut progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        let is_overtaken = generation < progress.changed_at
            || progress.known.is_some_and(|known| generation < known);
        if is_overtaken {
            progress.known = None;
            return false;
        }
        progress.changed_at = generation;
        apply();
        true
    }

    /// Apply to memory the stored sessions read at `generation`, unless a
    /// change this replica made since is missing from them. Reports whether
    /// it applied them.
    fn apply_stored(&self, generation: u64, apply: impl FnOnce()) -> bool {
        let mut progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        if generation < progress.changed_at {
            return false;
        }
        apply();
        progress.known = Some(generation);
        true
    }
}

/// Apply a change committed at `generation` to the sessions held here. When
/// a later state overtook it, the stored sessions are read instead, so
/// memory never keeps what an out-of-order change put back.
async fn apply(state: &AppState, generation: u64, change: impl FnOnce(&OidcState)) {
    let managed = &state.inner.identity.managed;
    let oidc = &state.inner.identity.oidc;
    if managed.sessions.apply_change(generation, || change(oidc)) {
        return;
    }
    if !reload_sessions(state).await {
        managed.schedule_retry();
    }
}

/// Store `record`, the session of a sign-in, and hold it here. `kept` is the
/// session whose write challenge the sign-in answers, which the sign-in must
/// not end to make room.
pub(super) async fn admit_session(
    state: &AppState,
    record: SessionRecord,
    kept: Option<String>,
) -> Result<(), RegistryError> {
    let stored = stored_session(&record)?;
    let added = state.inner.storage
        .add_session(stored, kept, CAPS, now())
        .await?
        .ok_or_else(|| RegistryError::Unauthenticated {
            resource: "an inactive account".to_string(),
        })?;
    apply(state, added.generation, |oidc| {
        oidc.end_stored_sessions(&added.ended);
        oidc.admit_session(record);
    })
    .await;
    Ok(())
}

/// Let the session `raw` write again on the strength of `proof`, a session
/// its account signed in to since, which is spent. Returns the account ID
/// when the session was renewed.
pub(super) async fn renew_session(
    state: &AppState,
    raw: &str,
    proof: &str,
) -> Result<Option<String>, RegistryError> {
    let proof_key = OidcState::session_key(proof);
    let renewal =
        state.inner.storage.renew_session(OidcState::session_key(raw), proof_key.clone(), now())
            .await?;
    let Some(renewal) = renewal else {
        return Ok(None);
    };
    // The proof was stored before the config this replica runs with, which
    // may back less of it by now.
    let providers = &state.inner.config.identity.auth.oidc;
    let renewed = still_bound(providers, session_record(renewal.session)?);
    let account_id = renewed.as_ref().map(|record| record.user.user_id.clone());
    apply(state, renewal.generation, |oidc| {
        oidc.end_stored_sessions(&[proof_key, OidcState::session_key(raw)]);
        if let Some(record) = renewed {
            oidc.admit_session(record);
        }
    })
    .await;
    Ok(account_id)
}

/// End the session `raw`.
pub(super) async fn end_session(state: &AppState, raw: &str) -> Result<(), RegistryError> {
    let key = OidcState::session_key(raw);
    let generation = state.inner.storage.remove_session(&key).await?;
    apply(state, generation, |oidc| oidc.end_stored_sessions(&[key])).await;
    Ok(())
}

/// End every session of the account.
pub(super) async fn end_account_sessions(
    state: &AppState,
    user_id: &str,
) -> Result<(), RegistryError> {
    let generation = state.inner.storage.remove_account_sessions(user_id).await?;
    apply(state, generation, |oidc| {
        oidc.revoke_user_sessions(user_id);
    })
    .await;
    Ok(())
}

/// Read the sessions when their stored generation moved. Reports whether
/// this replica now holds the stored sessions.
pub(super) async fn reload_sessions(state: &AppState) -> bool {
    let sessions = &state.inner.identity.managed.sessions;
    let read = state.inner.storage.read_sessions(sessions.known(), now());
    let stored = match read_with_deadline(read).await {
        Ok(Some(stored)) => stored,
        Ok(None) => return true,
        Err(error) => {
            tracing::warn!(%error, "could not read the stored browser sessions");
            return false;
        }
    };
    let providers = &state.inner.config.identity.auth.oidc;
    let records: Vec<SessionRecord> = stored.sessions
        .into_iter()
        .map(session_record)
        .filter_map(Result::ok)
        .filter_map(|record| still_bound(providers, record))
        .collect();
    let oidc = &state.inner.identity.oidc;
    sessions.apply_stored(stored.generation, || oidc.replace_stored_sessions(records))
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

fn stored_session(record: &SessionRecord) -> Result<StoredSession, RegistryError> {
    let binding = record.user.binding
        .as_ref()
        .ok_or_else(|| RegistryError::Internal {
            reason: "a browser session that no sign-in issued cannot be stored".to_string(),
        })?;
    let grants: Vec<(&str, &str)> = record.user.teams
        .iter()
        .map(|grant| (grant.group.as_str(), grant.team_id.as_str()))
        .collect();
    Ok(StoredSession {
        key: record.key.clone(),
        user_id: record.user.user_id.clone(),
        provider: binding.provider.clone(),
        subject: binding.subject.clone(),
        scim_bound: binding.through_scim,
        expires_at: record.expires,
        writes_until: record.writes_until,
        teams: serde_json::to_string(&grants)?,
    })
}

fn session_record(stored: StoredSession) -> Result<SessionRecord, RegistryError> {
    let grants: Vec<(String, String)> = serde_json::from_str(&stored.teams)
        .inspect_err(|error| {
            tracing::warn!(%error, user_id = stored.user_id, "a stored browser session is unreadable");
        })?;
    let teams = grants
        .into_iter()
        .map(|(group, team_id)| OidcTeamGrant { group, team_id })
        .collect();
    let binding = SessionBinding {
        provider: stored.provider,
        subject: stored.subject,
        through_scim: stored.scim_bound,
    };
    Ok(SessionRecord {
        key: stored.key,
        user: SessionUser { user_id: stored.user_id, teams, binding: Some(binding) },
        expires: stored.expires_at,
        writes_until: stored.writes_until,
    })
}

/// `record` as far as the config still backs it. `None` ends the session
/// here: its provider no longer binds its subject to its account the way the
/// sign-in was bound. A team grant the provider no longer makes is dropped.
fn still_bound(providers: &[OidcProvider], mut record: SessionRecord) -> Option<SessionRecord> {
    let login = bound_login(providers, &record.user)?;
    let granted = login.groups
        .as_ref()
        .map(|groups| groups.teams.as_slice())
        .unwrap_or_default();
    record.user.teams.retain(|grant| granted.contains(grant));
    Some(record)
}

/// The login that `user` signed in through, while it still binds the
/// session's subject to its account. A SCIM-bound session only needs its
/// provider to still bind through SCIM: the write that deprovisions a user or
/// moves it off its subject removes the user's sessions.
fn bound_login<'config>(
    providers: &'config [OidcProvider],
    user: &SessionUser,
) -> Option<&'config OidcLogin> {
    let binding = user.binding.as_ref()?;
    let login = providers
        .iter()
        .find(|provider| provider.name == binding.provider)?
        .login
        .as_ref()?;
    let is_bound = if binding.through_scim {
        login.scim
    } else {
        login.users
            .iter()
            .any(|bound| bound.subject == binding.subject && bound.user_id == user.user_id)
    };
    is_bound.then_some(login)
}
