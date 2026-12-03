//! The browser sessions that OIDC sign-ins issue, stored so they outlive the
//! process that issued them and reach every replica.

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

/// One session. Times are Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSession {
    /// The hash of the session's token.
    pub key: String,
    pub user_id: String,
    /// The OIDC provider the session signed in through.
    pub provider: String,
    /// The subject that sign-in verified.
    pub subject: String,
    pub expires_at: i64,
    pub writes_until: i64,
    /// The team grants of the session, encoded by the caller.
    pub teams: String,
}

/// Every unexpired session, sorted by key, as of `generation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSessions {
    pub generation: u64,
    pub sessions: Vec<StoredSession>,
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
                    "SELECT session_key, user_id, provider, subject, expires_at, writes_until, teams
                         FROM sessions WHERE expires_at > ?1 ORDER BY session_key",
                    params![now],
                )?
                .into_iter()
                .map(session_from_row)
                .collect::<Result<Vec<_>>>()?;
            Ok(Some(StoredSessions { generation, sessions }))
        })
        .await
    }

    /// Store each session of `written` in place of the one with its key, and
    /// remove the sessions whose keys `ended` lists and those expired at
    /// `now`.
    pub async fn write_sessions(
        &self,
        written: Vec<StoredSession>,
        ended: Vec<String>,
        now: i64,
    ) -> Result<()> {
        self.database.write(move |connection| {
            let transaction = WriteTransaction::begin(connection)?;
            transaction.execute("DELETE FROM sessions WHERE expires_at <= ?1", params![now])?;
            for key in ended
                .iter()
                .chain(written.iter().map(|session| &session.key))
            {
                transaction.execute("DELETE FROM sessions WHERE session_key = ?1", params![key])?;
            }
            for session in &written {
                transaction.execute(
                    "INSERT INTO sessions
                         (session_key, user_id, provider, subject, expires_at, writes_until, teams)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        &session.key,
                        &session.user_id,
                        &session.provider,
                        &session.subject,
                        session.expires_at,
                        session.writes_until,
                        &session.teams,
                    ],
                )?;
            }
            advance_directory(&*transaction)?;
            transaction.commit()
        })
        .await
    }

    /// Remove every session of the account.
    pub async fn remove_account_sessions(&self, user_id: &str) -> Result<()> {
        let user_id = user_id.to_string();
        self.database.write(move |connection| {
            let transaction = WriteTransaction::begin(connection)?;
            remove_account_sessions(&*transaction, &user_id)?;
            transaction.commit()
        })
        .await
    }
}

/// Remove every session of the account inside the caller's transaction, so
/// the change that ends them and their removal commit together.
pub(super) fn remove_account_sessions(connection: &dyn Connection, user_id: &str) -> Result<()> {
    connection.execute("DELETE FROM sessions WHERE user_id = ?1", params![user_id])?;
    advance_directory(connection)
}

fn directory_generation(connection: &dyn Connection) -> Result<u64> {
    let mut row = connection
        .query_optional("SELECT generation FROM session_directory WHERE singleton = 1", params![])?
        .ok_or_else(|| RegistryError::Internal {
            reason: "the session directory generation is missing".to_string(),
        })?;
    Ok(to_generation(row.get(0)?))
}

fn advance_directory(connection: &dyn Connection) -> Result<()> {
    let generation = advance_record_generation(connection)?;
    connection.execute(
        "UPDATE session_directory SET generation = ?1 WHERE singleton = 1",
        params![generation],
    )
}

fn session_from_row(mut row: Row) -> Result<StoredSession> {
    Ok(StoredSession {
        key: row.get(0)?,
        user_id: row.get(1)?,
        provider: row.get(2)?,
        subject: row.get(3)?,
        expires_at: row.get(4)?,
        writes_until: row.get(5)?,
        teams: row.get(6)?,
    })
}
