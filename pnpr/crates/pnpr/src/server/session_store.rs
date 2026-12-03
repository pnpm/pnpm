//! The browser sessions in the database.
//!
//! A request is authenticated against the sessions this replica holds in
//! memory. The database holds them too, so they outlive a restart and reach
//! every replica, which rereads them with the rest of the
//! [managed state](super::managed_state). Each function here changes both
//! under the reload lock, so a reload that read the database before the
//! change cannot publish its older copy after it.
//!
//! A SCIM write that ends an account's sessions removes their rows in its
//! own transaction, so those paths only drop them from memory. A session
//! read back is checked against the config, so a binding or a team grant
//! removed from it ends with the next restart, as it did for sessions held
//! only in memory.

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
use pnpr_storage::database::StoredSession;
use std::sync::{
    Mutex,
    PoisonError,
};

#[cfg(test)]
mod tests;

/// Which generation of the stored sessions this replica holds.
#[derive(Debug, Default)]
pub(super) struct SessionState {
    /// `None` before the first read.
    generation: Mutex<Option<u64>>,
}

impl SessionState {
    fn generation(&self) -> Option<u64> {
        *self.generation.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_generation(&self, generation: u64) {
        *self.generation.lock().unwrap_or_else(PoisonError::into_inner) = Some(generation);
    }
}

/// Store the session `raw`, which a sign-in just issued, and remove the
/// sessions whose keys `ended` lists, which the sign-in ended to make room.
pub(super) async fn store_session(
    state: &AppState,
    raw: &str,
    ended: Vec<String>,
) -> Result<(), RegistryError> {
    let _edit = state.inner.identity.managed.reload.lock().await;
    write_session(state, raw, ended).await
}

/// Let the session `raw` write again on the strength of `proof`, as
/// [`OidcState::renew_session_writes`] decides, and store the outcome.
/// Returns the account ID when the session was renewed.
pub(super) async fn renew_session(
    state: &AppState,
    raw: &str,
    proof: &str,
) -> Result<Option<String>, RegistryError> {
    let _edit = state.inner.identity.managed.reload.lock().await;
    let Some(account_id) = state.inner.identity.oidc.renew_session_writes(raw, proof) else {
        return Ok(None);
    };
    write_session(state, raw, vec![OidcState::session_key(proof)]).await?;
    Ok(Some(account_id))
}

/// Write the session `raw` as memory holds it and remove the sessions whose
/// keys `ended` lists. The caller holds the reload lock.
async fn write_session(
    state: &AppState,
    raw: &str,
    ended: Vec<String>,
) -> Result<(), RegistryError> {
    let oidc = &state.inner.identity.oidc;
    let record = oidc
        .session_record(raw)
        .ok_or_else(|| RegistryError::Unauthenticated {
            resource: "OIDC browser session".to_string(),
        })?;
    let key = record.key.clone();
    let written = vec![stored_session(record)?];
    state.inner.storage.write_sessions(written, ended, now()).await?;
    oidc.mark_session_stored(&key);
    Ok(())
}

/// End the session `raw`. Returns whether this replica held it.
pub(super) async fn end_session(state: &AppState, raw: &str) -> Result<bool, RegistryError> {
    let _edit = state.inner.identity.managed.reload.lock().await;
    if !state.inner.identity.oidc.revoke_session(raw) {
        return Ok(false);
    }
    let ended = vec![OidcState::session_key(raw)];
    state.inner.storage.write_sessions(Vec::new(), ended, now()).await?;
    Ok(true)
}

/// End every session of the account, on this replica and in the database.
pub(super) async fn end_account_sessions(
    state: &AppState,
    user_id: &str,
) -> Result<(), RegistryError> {
    let _edit = state.inner.identity.managed.reload.lock().await;
    state.inner.identity.oidc.revoke_user_sessions(user_id);
    state.inner.storage.remove_account_sessions(user_id).await
}

/// End the sessions of the account whose password `error` reports as changed
/// although the operation failed. `error` is what the caller answers with,
/// so a failure to remove the rows is only logged.
pub(super) async fn end_committed_password_sessions(state: &AppState, error: &RegistryError) {
    let Some(user_id) = error.committed_password_user() else {
        return;
    };
    if let Err(error) = end_account_sessions(state, user_id).await {
        tracing::warn!(%error, user_id, "could not remove the stored browser sessions");
    }
}

/// Read the sessions when their stored generation moved. Reports whether
/// this replica now holds the stored sessions.
pub(super) async fn reload_sessions(state: &AppState) -> bool {
    let sessions = &state.inner.identity.managed.sessions;
    let read = state.inner.storage.read_sessions(sessions.generation(), now());
    match read_with_deadline(read).await {
        Ok(Some(stored)) => {
            let providers = &state.inner.config.identity.auth.oidc;
            let records = stored.sessions
                .into_iter()
                .filter_map(|session| session_record(providers, session))
                .collect();
            state.inner.identity.oidc.replace_stored_sessions(records);
            sessions.set_generation(stored.generation);
            true
        }
        Ok(None) => true,
        Err(error) => {
            tracing::warn!(%error, "could not read the stored browser sessions");
            false
        }
    }
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

fn stored_session(record: SessionRecord) -> Result<StoredSession, RegistryError> {
    let binding = record.user.binding.ok_or_else(|| RegistryError::Internal {
        reason: "a browser session that no sign-in issued cannot be stored".to_string(),
    })?;
    let grants: Vec<(&str, &str)> = record.user.teams
        .iter()
        .map(|grant| (grant.group.as_str(), grant.team_id.as_str()))
        .collect();
    Ok(StoredSession {
        key: record.key,
        expires_at: record.expires,
        writes_until: record.writes_until,
        teams: serde_json::to_string(&grants)?,
        user_id: record.user.user_id,
        provider: binding.provider,
        subject: binding.subject,
    })
}

/// The record of a stored session, as far as the config still backs it.
/// `None` ends the session here: its provider no longer binds its subject to
/// its account, or its team grants cannot be read. A team grant the provider
/// no longer makes is dropped.
fn session_record(providers: &[OidcProvider], stored: StoredSession) -> Option<SessionRecord> {
    let login = bound_login(providers, &stored)?;
    let grants: Vec<(String, String)> = match serde_json::from_str(&stored.teams) {
        Ok(grants) => grants,
        Err(error) => {
            tracing::warn!(%error, user_id = stored.user_id, "a stored browser session is unreadable");
            return None;
        }
    };
    let granted = login.groups
        .as_ref()
        .map(|groups| groups.teams.as_slice())
        .unwrap_or_default();
    let teams = grants
        .into_iter()
        .map(|(group, team_id)| OidcTeamGrant { group, team_id })
        .filter(|grant| granted.contains(grant))
        .collect();
    let binding = SessionBinding { provider: stored.provider, subject: stored.subject };
    Some(SessionRecord {
        key: stored.key,
        user: SessionUser { user_id: stored.user_id, teams, binding: Some(binding) },
        expires: stored.expires_at,
        writes_until: stored.writes_until,
    })
}

/// The login of the provider `stored` signed in through, while it still
/// binds the session's subject to its account. A SCIM-bound login is not
/// checked here: the write that moves a user off its subject removes the
/// user's sessions.
fn bound_login<'config>(
    providers: &'config [OidcProvider],
    stored: &StoredSession,
) -> Option<&'config OidcLogin> {
    let login = providers
        .iter()
        .find(|provider| provider.name == stored.provider)?
        .login
        .as_ref()?;
    let is_bound = login.scim
        || login.users
            .iter()
            .any(|bound| bound.subject == stored.subject && bound.user_id == stored.user_id);
    is_bound.then_some(login)
}
