//! Lock waits that tell the user what a command is waiting for.

use crate::{
    LockMode,
    lock_file,
    try_lock_file,
};
use std::{
    fs::{
        File,
        TryLockError,
    },
    io,
    thread::sleep,
    time::{
        Duration,
        Instant,
    },
};

/// How long a wait counts as short and stays quiet.
const QUIET_WAIT: Duration = Duration::from_secs(5);

const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Wait up to `wait` for a lock, calling `on_wait` once it stops being
/// short. `attempt` tries to take the lock for the time it is given and
/// returns `None` when that time runs out.
pub fn announce_lock_wait<Lock>(
    wait: Duration,
    on_wait: impl FnOnce(),
    mut attempt: impl FnMut(Duration) -> io::Result<Option<Lock>>,
) -> io::Result<Option<Lock>> {
    let quiet_wait = QUIET_WAIT.min(wait);
    if let Some(lock) = attempt(quiet_wait)? {
        return Ok(Some(lock));
    }
    on_wait();
    attempt(wait.saturating_sub(quiet_wait))
}

/// [`lock_file`], calling `on_wait` once the wait stops being short.
pub fn lock_file_announcing_wait(
    file: &File,
    mode: LockMode,
    on_wait: impl FnOnce(),
) -> io::Result<()> {
    let deadline = Instant::now() + QUIET_WAIT;
    loop {
        match try_lock_file(file, mode) {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => sleep(POLL_INTERVAL),
            Err(TryLockError::WouldBlock) => {
                on_wait();
                return lock_file(file, mode);
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests;
