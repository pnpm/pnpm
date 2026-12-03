//! The browser sessions that OIDC sign-ins issue, stored so they outlive the
//! process that issued them and reach every replica.
//!
//! Each change is one transaction that checks what it depends on, so two
//! replicas cannot both spend one proof, exceed a limit between them, or
//! store a session again after another one ended it.

use super::{
    adapter::{
        Connection,
        Row,
    },
    batch::WriteTransaction,
    records::advance_record_generation,
    to_generation,
    transactions::Freshness,
};
use crate::Storage;
use pnpr_error::{
    RegistryError,
    Result,
};
use serde_json::Value;

const COLUMNS: &str =
    "session_key, user_id, provider, issuer, subject, scim_bound, expires_at, writes_until, teams";

/// One session. Times are Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSession {
    /// The hash of the session's token.
    pub key: String,
    pub user_id: String,
    pub binding: StoredBinding,
    pub expires_at: i64,
    pub writes_until: i64,
    /// The team grants of the session, encoded by the caller.
    pub teams: String,
}

/// The sign-in that bound a session to its account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBinding {
    /// The OIDC provider the session signed in through.
    pub provider: String,
    /// That provider's issuer at the sign-in.
    pub issuer: String,
    /// The subject the sign-in verified.
    pub subject: String,
    /// Whether the SCIM directory bound the subject to the account.
    pub through_scim: bool,
}

/// Every unexpired session, sorted by key, as of `generation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSessions {
    pub generation: u64,
    pub sessions: Vec<StoredSession>,
}

/// How many sessions [`Storage::add_session`] leaves stored. Each is at
/// least [`SessionCaps::MIN`]: the session `add_session` keeps is never
/// ended, so a smaller cap could not make room beside it.
#[derive(Debug, Clone, Copy)]
pub struct SessionCaps {
    pub per_account: usize,
    pub total: usize,
}

impl SessionCaps {
    pub const MIN: usize = 2;
}

/// A session [`Storage::add_session`] stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedSession {
    /// The generation of the sessions after the addition.
    pub generation: u64,
    /// The keys of the sessions it removed to stay within the caps.
    pub ended: Vec<String>,
}

/// A session [`Storage::renew_session`] renewed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewedSession {
    /// The generation of the sessions after the renewal.
    pub generation: u64,
    pub session: StoredSession,
}

impl Storage {
    /// The sessions that expire after `now`, or `None` while their
    /// generation is still `known`.
    pub async fn read_sessions(
        &self,
        known: Option<u64>,
        now: i64,
    ) -> Result<Option<StoredSessions>> {
        self.database.read(String::new(), Freshness::Current, move |connection, _| {
            let generation = directory_generation(connection)?;
            if known == Some(generation) {
                return Ok(None);
            }
            let sessions = connection
                .query(
                    &format!(
                        "SELECT {COLUMNS} FROM sessions WHERE expires_at > ?1 ORDER BY session_key",
                    ),
                    params![now],
                )?
                .into_iter()
                .map(session_from_row)
                .collect::<Result<Vec<_>>>()?;
            Ok(Some(StoredSessions { generation, sessions }))
        })
        .await
    }

    /// Store `session`, a new one. To stay within `caps`, the sessions that
    /// expire first are removed, of its account and then of all, but never
    /// the one keyed `kept`.
    ///
    /// `None` when the session is SCIM-bound and the SCIM directory no longer
    /// binds its subject to its active account, which a deprovision that
    /// commits during the sign-in causes.
    pub async fn add_session(
        &self,
        session: StoredSession,
        kept: Option<String>,
        caps: SessionCaps,
        now: i64,
    ) -> Result<Option<AddedSession>> {
        self.database.write(move |connection| {
            if caps.per_account.min(caps.total) < SessionCaps::MIN {
                return Err(RegistryError::Internal {
                    reason: "a session cap below the minimum".to_string(),
                });
            }
            let transaction = WriteTransaction::begin(connection)?;
            if session.binding.through_scim && !scim_binds(&*transaction, &session)? {
                return Ok(None);
            }
            transaction.execute("DELETE FROM sessions WHERE expires_at <= ?1", params![now])?;
            let of_account = Scope::Account(&session.user_id);
            let kept = kept.as_ref();
            let mut ended = make_room(&*transaction, &of_account, caps.per_account, kept)?;
            ended.extend(make_room(&*transaction, &Scope::All, caps.total, kept)?);
            insert_session(&*transaction, &session)?;
            let generation = advance_directory(&*transaction)?;
            transaction.commit()?;
            Ok(Some(AddedSession { generation, ended }))
        })
        .await
    }

    /// Let the session `session_key` write again on the strength of the
    /// session `proof_key`, which its account signed in to since. The
    /// session takes the write window, team grants, and binding of the
    /// proof, and the proof is removed, so it renews one session.
    ///
    /// `None` when either is not stored or expired at `now`, they belong to
    /// different accounts, or the proof can no longer write.
    pub async fn renew_session(
        &self,
        session_key: String,
        proof_key: String,
        now: i64,
    ) -> Result<Option<RenewedSession>> {
        self.database.write(move |connection| {
            let transaction = WriteTransaction::begin(connection)?;
            let Some(session) = renewed(&*transaction, &session_key, &proof_key, now)? else {
                return Ok(None);
            };
            for key in [&session_key, &proof_key] {
                transaction.execute("DELETE FROM sessions WHERE session_key = ?1", params![key])?;
            }
            insert_session(&*transaction, &session)?;
            let generation = advance_directory(&*transaction)?;
            transaction.commit()?;
            Ok(Some(RenewedSession { generation, session }))
        })
        .await
    }

    /// Remove the session `key`. Returns the generation of the sessions
    /// after the removal.
    pub async fn remove_session(&self, key: &str) -> Result<u64> {
        let key = key.to_string();
        self.database.write(move |connection| {
            let transaction = WriteTransaction::begin(connection)?;
            transaction.execute("DELETE FROM sessions WHERE session_key = ?1", params![&key])?;
            let generation = advance_directory(&*transaction)?;
            transaction.commit()?;
            Ok(generation)
        })
        .await
    }

    /// Remove every session of the account. Returns the generation of the
    /// sessions after the removal.
    pub async fn remove_account_sessions(&self, user_id: &str) -> Result<u64> {
        let user_id = user_id.to_string();
        self.database.write(move |connection| {
            let transaction = WriteTransaction::begin(connection)?;
            let generation = remove_account_sessions(&*transaction, &user_id)?;
            transaction.commit()?;
            Ok(generation)
        })
        .await
    }
}

/// Remove every session of the account inside the caller's transaction, so
/// the change that ends them and their removal commit together.
pub(super) fn remove_account_sessions(connection: &dyn Connection, user_id: &str) -> Result<u64> {
    connection.execute("DELETE FROM sessions WHERE user_id = ?1", params![user_id])?;
    advance_directory(connection)
}

/// The sessions a cap counts: those of one account, or all of them.
enum Scope<'account> {
    Account(&'account str),
    All,
}

impl Scope<'_> {
    fn count(&self, connection: &dyn Connection) -> Result<usize> {
        let mut row = match self {
            Scope::Account(user_id) => connection.query_one(
                "SELECT COUNT(*) FROM sessions WHERE user_id = ?1",
                params![*user_id],
            )?,
            Scope::All => connection.query_one("SELECT COUNT(*) FROM sessions", params![])?,
        };
        Ok(usize::try_from(row.get::<i64>(0)?).unwrap_or(usize::MAX))
    }

    /// The keys of the `limit` sessions that expire first.
    fn first_to_expire(&self, connection: &dyn Connection, limit: usize) -> Result<Vec<String>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = match self {
            Scope::Account(user_id) => connection.query(
                "SELECT session_key FROM sessions WHERE user_id = ?1
                     ORDER BY expires_at, session_key LIMIT ?2",
                params![*user_id, limit],
            )?,
            Scope::All => connection.query(
                "SELECT session_key FROM sessions ORDER BY expires_at, session_key LIMIT ?1",
                params![limit],
            )?,
        };
        rows.into_iter()
            .map(|mut row| row.get(0))
            .collect()
    }
}

/// Remove the sessions of `scope` that expire first until one more fits
/// under `cap`, never the one keyed `kept`. Returns the removed keys.
fn make_room(
    connection: &dyn Connection,
    scope: &Scope<'_>,
    cap: usize,
    kept: Option<&String>,
) -> Result<Vec<String>> {
    let surplus = (scope.count(connection)? + 1).saturating_sub(cap);
    if surplus == 0 {
        return Ok(Vec::new());
    }
    // One more than the surplus, in case `kept` is among the first.
    let ended: Vec<String> = scope
        .first_to_expire(connection, surplus.saturating_add(1))?
        .into_iter()
        .filter(|key| kept != Some(key))
        .take(surplus)
        .collect();
    for key in &ended {
        connection.execute("DELETE FROM sessions WHERE session_key = ?1", params![key])?;
    }
    Ok(ended)
}

/// The session `session_key` as the proof `proof_key` renews it, when the
/// proof may: see [`Storage::renew_session`].
fn renewed(
    connection: &dyn Connection,
    session_key: &str,
    proof_key: &str,
    now: i64,
) -> Result<Option<StoredSession>> {
    if session_key == proof_key {
        return Ok(None);
    }
    let (Some(session), Some(proof)) =
        (unexpired(connection, session_key, now)?, unexpired(connection, proof_key, now)?)
    else {
        return Ok(None);
    };
    if proof.user_id != session.user_id || proof.writes_until <= now {
        return Ok(None);
    }
    Ok(Some(StoredSession {
        key: session.key,
        user_id: session.user_id,
        expires_at: session.expires_at,
        writes_until: proof.writes_until.min(session.expires_at),
        ..proof
    }))
}

fn unexpired(connection: &dyn Connection, key: &str, now: i64) -> Result<Option<StoredSession>> {
    connection
        .query_optional(
            &format!("SELECT {COLUMNS} FROM sessions WHERE session_key = ?1 AND expires_at > ?2"),
            params![key, now],
        )?
        .map(session_from_row)
        .transpose()
}

/// Whether the SCIM directory binds the subject of `session` to its account
/// and the account is active.
fn scim_binds(connection: &dyn Connection, session: &StoredSession) -> Result<bool> {
    let Some(mut row) = connection.query_optional(
        "SELECT attributes FROM scim_users WHERE user_id = ?1 AND active = 1 AND removed = 0",
        params![&session.user_id],
    )?
    else {
        return Ok(false);
    };
    let attributes: String = row.get(0)?;
    let bound = serde_json::from_str::<Value>(&attributes)
        .ok()
        .and_then(|attributes| {
            attributes
                .get("externalId")?
                .as_str()
                .map(str::to_owned)
        });
    Ok(bound.as_deref() == Some(session.binding.subject.as_str()))
}

fn insert_session(connection: &dyn Connection, session: &StoredSession) -> Result<()> {
    connection.execute(
        &format!("INSERT INTO sessions ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"),
        params![
            &session.key,
            &session.user_id,
            &session.binding.provider,
            &session.binding.issuer,
            &session.binding.subject,
            i64::from(session.binding.through_scim),
            session.expires_at,
            session.writes_until,
            &session.teams,
        ],
    )
}

fn directory_generation(connection: &dyn Connection) -> Result<u64> {
    let mut row = connection
        .query_optional("SELECT generation FROM session_directory WHERE singleton = 1", params![])?
        .ok_or_else(|| RegistryError::Internal {
            reason: "the session directory generation is missing".to_string(),
        })?;
    Ok(to_generation(row.get(0)?))
}

fn advance_directory(connection: &dyn Connection) -> Result<u64> {
    let generation = advance_record_generation(connection)?;
    connection.execute(
        "UPDATE session_directory SET generation = ?1 WHERE singleton = 1",
        params![generation],
    )?;
    Ok(to_generation(generation))
}

fn session_from_row(mut row: Row) -> Result<StoredSession> {
    Ok(StoredSession {
        key: row.get(0)?,
        user_id: row.get(1)?,
        binding: StoredBinding {
            provider: row.get(2)?,
            issuer: row.get(3)?,
            subject: row.get(4)?,
            through_scim: row.get::<i64>(5)? != 0,
        },
        expires_at: row.get(6)?,
        writes_until: row.get(7)?,
        teams: row.get(8)?,
    })
}
