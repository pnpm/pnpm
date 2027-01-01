use super::NpmResolutionVerifier;
use jiff::Timestamp;
use pnpm_lockfile::LockfileResolution;
use pnpm_resolving_resolver_base::VerifyCtx;
use rusqlite::{
    Connection,
    OpenFlags,
    params,
};
use sha2::{
    Digest as _,
    Sha256,
};
use std::{
    path::Path,
    sync::Mutex,
    time::Duration,
};

const CACHE_FILE: &str = "v12/verification.db";
// Limit reuse across different lockfiles in case the registry corrects a date.
const MAX_AGE_SECONDS: i64 = 24 * 60 * 60;

#[derive(Clone, Copy)]
pub(super) struct AgeKey<'a> {
    path: &'a Path,
    digest: [u8; 32],
    cutoff: Timestamp,
}

impl NpmResolutionVerifier {
    pub(super) fn age_cache_key(
        &self,
        registry: &str,
        ctx: VerifyCtx<'_>,
        resolution: &LockfileResolution,
    ) -> Option<AgeKey<'_>> {
        let path = self.metadata.cache_dir.as_deref()?;
        let LockfileResolution::Registry(pin) = resolution else { return None };
        // Routed or authenticated metadata can depend on the caller. A pnpr
        // document can clamp timestamps to its own release window.
        if cfg!(target_family = "wasm")
            || self.metadata.offline
            || self.metadata.is_preview()
            || !self.metadata.auth_headers.is_empty()
            || pin.revision.is_some()
            || self.routing.is_pnpr_registry(registry)
        {
            return None;
        }
        let identity = (
            registry,
            ctx.registry_name,
            ctx.name.to_string(),
            ctx.version,
            &pin.integrity,
            self.allows_missing_time(registry),
        );
        let digest = Sha256::digest(serde_json::to_vec(&identity).ok()?).into();
        Some(AgeKey { path, digest, cutoff: self.release_age.cutoff? })
    }
}

#[derive(Default)]
pub(super) struct AgeCache {
    state: Mutex<CacheState>,
}

#[derive(Default)]
enum CacheState {
    #[default]
    Unopened,
    Unavailable,
    Open(Box<Batch>),
}

struct Batch {
    connection: Connection,
    checked_at: i64,
    pending: Vec<([u8; 32], Timestamp)>,
}

impl AgeCache {
    pub(super) fn covers(&self, key: AgeKey<'_>) -> bool {
        let mut state = self.state.lock().expect("age cache lock");
        if matches!(*state, CacheState::Unopened) {
            // Do not retry an unavailable database for every package.
            *state = match Batch::open(key.path) {
                Some(batch) => CacheState::Open(Box::new(batch)),
                None => CacheState::Unavailable,
            };
        }
        matches!(&*state, CacheState::Open(batch) if batch.covers(key))
    }

    pub(super) fn record(&self, key: AgeKey<'_>, upper_bound: Timestamp) {
        if let CacheState::Open(batch) = &mut *self.state.lock().expect("age cache lock") {
            batch.pending.push((key.digest, upper_bound));
        }
    }

    pub(super) fn flush(&self) {
        let state = std::mem::take(&mut *self.state.lock().expect("age cache lock"));
        if let CacheState::Open(batch) = state
            && !batch.pending.is_empty()
            && let Err(error) = batch.save()
        {
            tracing::debug!(%error, "could not save release age evidence");
        }
    }
}

impl Batch {
    fn open(cache_dir: &Path) -> Option<Self> {
        std::fs::create_dir_all(cache_dir.join(CACHE_FILE).parent()?).ok()?;
        // SQLite rejects symlinks in any path component on Unix. Resolve the
        // configured root (including /var on macOS), keeping its children protected.
        #[cfg(unix)]
        let cache_dir = std::fs::canonicalize(cache_dir).ok()?;
        let path = cache_dir.join(CACHE_FILE);
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let connection = Connection::open_with_flags(path, flags).ok()?;
        connection.busy_timeout(Duration::ZERO).ok()?;
        connection
            .execute_batch(
                "PRAGMA trusted_schema=OFF;
                 PRAGMA journal_mode=WAL;
                 PRAGMA synchronous=NORMAL;
                 CREATE TABLE IF NOT EXISTS release_age (
                   key BLOB PRIMARY KEY,
                   upper_bound TEXT NOT NULL,
                   checked_at INTEGER NOT NULL
                 ) WITHOUT ROWID;
                 CREATE INDEX IF NOT EXISTS release_age_expiry ON release_age(checked_at);
                 BEGIN;",
            )
            .ok()?;
        Some(Self { connection, checked_at: Timestamp::now().as_second(), pending: Vec::new() })
    }

    fn covers(&self, key: AgeKey<'_>) -> bool {
        let Ok(mut statement) = self.connection.prepare_cached(
            "SELECT upper_bound FROM release_age WHERE key = ? AND checked_at BETWEEN ? AND ?",
        ) else {
            return false;
        };
        let times = params![key.digest, self.checked_at - MAX_AGE_SECONDS, self.checked_at];
        let Ok(bound) = statement.query_row(times, |row| row.get::<_, String>(0)) else {
            return false;
        };
        // A package-level modified date is only an upper bound. An earlier
        // cutoff needs another lookup before we can reject the release.
        pnpm_time::parse_rfc3339(&bound).is_ok_and(|time| time < key.cutoff)
    }

    fn save(mut self) -> rusqlite::Result<()> {
        self.connection.execute_batch("COMMIT;")?;
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "DELETE FROM release_age WHERE checked_at < ?",
            [self.checked_at - MAX_AGE_SECONDS],
        )?;
        {
            let mut write = transaction.prepare(
                "INSERT OR REPLACE INTO release_age (key, upper_bound, checked_at) VALUES (?, ?, ?)",
            )?;
            for (key, bound) in self.pending {
                write.execute(params![key, bound.to_string(), self.checked_at])?;
            }
        }
        transaction.commit()
    }
}

#[cfg(test)]
mod tests;
