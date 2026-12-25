use pnpm_reporter::{
    Reporter,
    emit_global_warning,
};
use std::{
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Mutex,
    time::Duration,
};

/// How long an install waits for another install's linking phase under
/// the same modules directory before it replaces unserialized. A linking
/// phase that runs
/// longer than this, as a large cold install on a slow disk can, leaves
/// the waiter to the tolerant swap, which accepts or replaces an
/// equivalent concurrent import on its own.
const WAIT: Duration = Duration::from_mins(10);
/// How much of [`WAIT`] passes before the install says what it is
/// waiting for. Most linking phases end sooner.
const QUIET_WAIT: Duration = Duration::from_secs(5);
/// Past how long an install's linking phase can legitimately take, so a
/// holder that cannot prove it is alive never has its lock stolen
/// mid-install.
const ABANDONED_AFTER: Duration = Duration::from_hours(2);

/// The lock an install holds while it replaces package directories under
/// one modules directory, so that two installs replacing the same
/// directories at once take turns instead of undoing each other's work.
///
/// Taken when a private import replaces or repairs a directory (on any
/// forced import, when an incomplete directory is rebuilt, or when a
/// lock-free rename into an absent target meets a directory another
/// install placed first) and held until [`Self::release`]: at most one
/// acquisition per linking phase, however many packages it imports, and
/// none for an uncontended cold isolated install. The workers of one
/// install share the held lock. The linking phase releases it before any
/// lifecycle script runs, so an install a script starts in the same
/// project does not wait on its parent. An install that cannot take it,
/// because the per-user lock root is unusable or the wait ran out,
/// replaces unserialized for the rest of its life: the replacement
/// tolerates a concurrent importer on its own, so a lock-directory
/// problem must not fail the install, and must not cost every later
/// import another wait.
#[derive(Debug)]
pub struct ModulesSwapLock {
    modules_dir: PathBuf,
    warn: fn(&str),
    state: Mutex<State>,
}

#[derive(Debug)]
enum State {
    /// Not held; the next [`ModulesSwapLock::hold`] takes it.
    Free,
    /// Held for as long as the value lives; nothing reads it.
    Held { _lock: pnpm_fs::DirLock },
    /// Could not be taken; no later [`ModulesSwapLock::hold`] tries again.
    Unserialized,
}

impl ModulesSwapLock {
    #[must_use]
    pub fn new<Reporter: self::Reporter>(modules_dir: PathBuf) -> Self {
        ModulesSwapLock {
            modules_dir,
            warn: emit_global_warning::<Reporter>,
            state: Mutex::new(State::Free),
        }
    }

    /// Take the lock unless this install already holds it or already
    /// failed to take it, and report whether it holds it. `false` means
    /// its replacements run unserialized.
    pub fn hold(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(*state, State::Free) {
            *state = match acquire(&self.modules_dir, self.warn, WAIT) {
                Some(lock) => State::Held { _lock: lock },
                None => State::Unserialized,
            };
        }
        matches!(*state, State::Held { .. })
    }

    /// Give the lock back, so that another install's replacements can
    /// run while this one goes on to work that may start installs of
    /// its own. A later [`Self::hold`] takes it again.
    pub fn release(&self) {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(*state, State::Held { .. }) {
            *state = State::Free;
        }
    }
}

/// Take the lock for `modules_dir`, waiting up to `wait` and warning once
/// [`QUIET_WAIT`] of it has passed.
fn acquire(modules_dir: &Path, warn: fn(&str), wait: Duration) -> Option<pnpm_fs::DirLock> {
    match wait_for_lock(modules_dir, warn, wait) {
        Ok(Some(lock)) => Some(lock),
        Ok(None) => {
            warn(&format!(
                "Timed out waiting for another pnpm process to finish replacing packages in {}. Continuing without waiting.",
                displayed(modules_dir),
            ));
            None
        }
        Err(error) => {
            tracing::debug!(
                target: "pnpm::import_indexed_dir",
                ?modules_dir,
                %error,
                "could not take the modules swap lock; replacing packages unserialized",
            );
            None
        }
    }
}

fn wait_for_lock(
    modules_dir: &Path,
    warn: fn(&str),
    wait: Duration,
) -> io::Result<Option<pnpm_fs::DirLock>> {
    let lock_path = lock_path(modules_dir)?;
    let quiet_wait = QUIET_WAIT.min(wait);
    if let Some(lock) =
        pnpm_fs::DirLock::acquire_user_lock(lock_path.clone(), quiet_wait, ABANDONED_AFTER)?
    {
        return Ok(Some(lock));
    }
    warn(&format!(
        "Waiting for another pnpm process to finish replacing packages in {}",
        displayed(modules_dir),
    ));
    pnpm_fs::DirLock::acquire_user_lock(lock_path, wait.saturating_sub(quiet_wait), ABANDONED_AFTER)
}

/// `modules_dir` as a warning shows it. A project chooses the path, so it
/// may hold terminal control characters.
fn displayed(modules_dir: &Path) -> String {
    pnpm_text_sanitize::sanitize_inline(&modules_dir.display().to_string()).into_owned()
}

/// The lock file standing for `modules_dir` in the per-user lock
/// directory. The directory is resolved first, so every alias of one
/// location shares the lock; a directory that does not exist yet
/// resolves through its deepest existing ancestor.
fn lock_path(modules_dir: &Path) -> io::Result<PathBuf> {
    let resolved = pnpm_fs::realpath_missing(&pnpm_fs::lexical_normalize(modules_dir))?;
    pnpm_fs::secure_user_lock_file_path("pnpm-modules-swaps", &resolved, "lock")
}

#[cfg(test)]
mod tests;
