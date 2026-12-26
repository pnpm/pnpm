//! The browser sessions in the database.
//!
//! The database decides every change to the sessions, so they outlive a
//! restart and two replicas cannot disagree about one. Each function here
//! runs one storage transaction and then applies its outcome, with the
//! generation it committed at, to the sessions this replica holds in memory,
//! which requests are authenticated against. Replicas reread the stored
//! sessions with the rest of the [managed state](super::managed_state).
//! Memory orders all of that by generation, so none of it takes a lock.
//!
//! A session read back is checked against the config, so a binding or a team
//! grant removed from it ends with the next restart, as it did for sessions
//! held only in memory.

use super::{
    AppState,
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
use pnpr_error::RegistryError;
use pnpr_storage::database::{
    SessionCaps,
    StoredBinding,
    StoredSession,
};
#[cfg(test)]
mod tests;

/// How many sessions pnpr keeps. A sign-in past a cap ends the session that
/// expires first, because refusing it would lock everyone out for as long as
/// the sessions live. The account cap keeps one account's repeated sign-ins
/// from filling the total.
const CAPS: SessionCaps = SessionCaps { per_account: 16, total: 16_384 };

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
    let oidc = &state.inner.identity.oidc;
    oidc.end_stored_sessions(&added.ended, added.generation);
    oidc.admit_session(record, added.generation);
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
    // Anything else, such as a one-time password, renews nothing and is not
    // worth the database's write lock.
    if !OidcState::is_session_token(proof) {
        return Ok(None);
    }
    let (session_key, proof_key) = (OidcState::session_key(raw), OidcState::session_key(proof));
    let renewal =
        state.inner.storage.renew_session(session_key.clone(), proof_key.clone(), now()).await?;
    let Some(renewal) = renewal else {
        return Ok(None);
    };
    let oidc = &state.inner.identity.oidc;
    oidc.end_stored_sessions(&[proof_key], renewal.generation);
    // The proof was stored before the config this replica runs with, which
    // may back less of it by now.
    let providers = &state.inner.config.identity.auth.oidc;
    let Some(renewed) = still_bound(providers, session_record(renewal.session)?) else {
        oidc.end_stored_sessions(&[session_key], renewal.generation);
        return Ok(None);
    };
    let account_id = renewed.user.user_id.clone();
    oidc.admit_session(renewed, renewal.generation);
    Ok(Some(account_id))
}

/// End the session `raw`.
pub(super) async fn end_session(state: &AppState, raw: &str) -> Result<(), RegistryError> {
    let key = OidcState::session_key(raw);
    let generation = state.inner.storage.remove_session(&key).await?;
    state.inner.identity.oidc.end_stored_sessions(&[key], generation);
    Ok(())
}

/// End every session of the account.
pub(super) async fn end_account_sessions(
    state: &AppState,
    user_id: &str,
) -> Result<(), RegistryError> {
    let generation = state.inner.storage.remove_account_sessions(user_id).await?;
    state.inner.identity.oidc.end_account_sessions(user_id, generation);
    Ok(())
}

/// Run `change`, which changes the password of `user_id`, and end the
/// account's sessions on either side of it.
///
/// - Before, so the sessions end even when the change or the second removal
///   fails, and a failure of this removal changes nothing.
/// - After, so a sign-in that finished while the change ran ends too. This
///   removal runs whatever `change` returned, because a change that reports
///   an error may have stored the password. Its own failure is logged and
///   does not fail a change that succeeded.
///
/// Callers validate the new password first, so a refused one ends no
/// session.
pub(super) async fn end_sessions_around(
    state: &AppState,
    user_id: &str,
    change: impl Future<Output = Result<(), RegistryError>>,
) -> Result<(), RegistryError> {
    end_account_sessions(state, user_id).await?;
    let changed = change.await;
    if let Err(error) = end_account_sessions(state, user_id).await {
        tracing::error!(
            %error,
            user_id,
            "could not end the sessions signed in during a password change",
        );
    }
    changed
}

/// Read the sessions when their stored generation moved. Reports whether
/// the read succeeded.
pub(super) async fn reload_sessions(state: &AppState) -> bool {
    let oidc = &state.inner.identity.oidc;
    let read = state.inner.storage.read_sessions(oidc.stored_generation(), now());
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
    oidc.replace_stored_sessions(records, stored.generation);
    true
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
        binding: StoredBinding {
            provider: binding.provider.clone(),
            issuer: binding.issuer.clone(),
            subject: binding.subject.clone(),
            through_scim: binding.through_scim,
        },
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
    let binding = session_binding(stored.binding);
    Ok(SessionRecord {
        key: stored.key,
        user: SessionUser { user_id: stored.user_id, teams, binding: Some(binding) },
        expires: stored.expires_at,
        writes_until: stored.writes_until,
    })
}

fn session_binding(stored: StoredBinding) -> SessionBinding {
    SessionBinding {
        provider: stored.provider,
        issuer: stored.issuer,
        subject: stored.subject,
        through_scim: stored.through_scim,
    }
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

/// The login that `user` signed in through, while its provider still has
/// the issuer of the sign-in and binds the session's subject to its account.
/// A SCIM-bound session only needs its provider to still bind through SCIM:
/// the write that deprovisions a user or moves it off its subject removes
/// the user's sessions.
fn bound_login<'config>(
    providers: &'config [OidcProvider],
    user: &SessionUser,
) -> Option<&'config OidcLogin> {
    let binding = user.binding.as_ref()?;
    let login = providers
        .iter()
        .filter(|provider| provider.issuer == binding.issuer)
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
