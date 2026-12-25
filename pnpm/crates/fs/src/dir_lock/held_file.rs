//! The file whose OS lock proves that a lock directory's holder is alive.

use super::{
    HELD_MARKER,
    RELEASE_RETRY_BUDGET,
    is_transient_release_error,
};
use std::{
    fs::{
        self,
        File,
        TryLockError,
    },
    io::{
        self,
        Read as _,
        Seek as _,
        SeekFrom,
        Write as _,
    },
    path::{
        Path,
        PathBuf,
    },
    time::Instant,
};

/// The per-user lock directory the held files live in.
const HELD_FILES_DIR: &str = "pnpm-dir-locks";

const HELD_FILE_EXTENSION: &str = "held";

/// What the OS lock on the held file says about the lock directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Liveness {
    /// This process holds the file lock: no process that proves its
    /// liveness through it holds the directory.
    Proven,
    /// Another process holds the file lock, and with it the directory
    /// or the right to claim it.
    Busy,
    /// The file lock cannot be taken here, so the directory is the whole
    /// lock, as for an older pnpm.
    Unavailable,
}

/// The held file standing for the lock directory, locked on the first
/// poll that finds it free.
///
/// On Windows the file handle is dropped before returning
/// [`Liveness::Busy`], so a waiting process never keeps an unlocked
/// handle open across [`super::POLL_INTERVAL`] and holds a released held file
/// in the delete-pending state. On Unix an open descriptor does not
/// keep an unlinked path alive, so a waiting process reuses its open
/// handle across polls until the inode is unlinked or locked.
pub(super) struct HeldFile {
    lock_path: PathBuf,
    pub(super) held_path: Option<PathBuf>,
    #[cfg(not(windows))]
    waiting: Option<File>,
    locked: Option<LockedHeldFile>,
    pub(super) open_retry_started: Option<Instant>,
}

#[derive(Debug)]
pub(super) struct LockedHeldFile {
    file: File,
    path: PathBuf,
    id: String,
}

impl LockedHeldFile {
    /// Unlink the held file while still holding its OS lock, then drop
    /// the handle so the lock releases only after the path is gone.
    pub(super) fn remove_and_unlock(self) {
        let _ = fs::remove_file(&self.path);
        drop(self.file);
    }
}

impl HeldFile {
    pub(super) fn open(lock_path: &Path) -> Self {
        Self {
            lock_path: lock_path.to_path_buf(),
            held_path: held_path(lock_path).ok(),
            #[cfg(not(windows))]
            waiting: None,
            locked: None,
            open_retry_started: None,
        }
    }

    pub(super) fn lock(&mut self) -> Liveness {
        if self.locked.is_some() {
            return Liveness::Proven;
        }
        let Some(held_path) = self.held_path.clone() else {
            return Liveness::Unavailable;
        };
        for _ in 0..4 {
            match self.try_lock_once(&held_path) {
                Ok(Some(locked)) => {
                    self.locked = Some(locked);
                    return Liveness::Proven;
                }
                Ok(None) => {}
                Err(liveness) => return liveness,
            }
        }
        Liveness::Busy
    }

    /// Open and lock `path` once, returning `Ok(None)` when the previous
    /// holder unlinked the inode between our open and our lock.
    fn try_lock_once(&mut self, path: &Path) -> Result<Option<LockedHeldFile>, Liveness> {
        #[cfg(not(windows))]
        let file = if let Some(file) = self.waiting.take() {
            file
        } else {
            let Some(file) = self.open_file(path)? else {
                return Ok(None);
            };
            file
        };
        #[cfg(windows)]
        let Some(file) = self.open_file(path)? else {
            return Ok(None);
        };

        match crate::try_lock_file(&file, crate::LockMode::Exclusive) {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                if !crate::copy_file_exclusive::path_still_names(&file, path) {
                    return Ok(None);
                }
                #[cfg(not(windows))]
                {
                    self.waiting = Some(file);
                }
                return Err(Liveness::Busy);
            }
            Err(TryLockError::Error(_)) => {
                self.held_path = None;
                return Err(Liveness::Unavailable);
            }
        }
        if !crate::copy_file_exclusive::path_still_names(&file, path) {
            return Ok(None);
        }
        let id = held_file_id(&file)
            .map_err(|_| {
                self.held_path = None;
                Liveness::Unavailable
            })?;
        Ok(Some(LockedHeldFile { file, path: path.to_path_buf(), id }))
    }

    pub(super) fn open_file(&mut self, path: &Path) -> Result<Option<File>, Liveness> {
        match crate::open_secure_lock_file(path) {
            Ok(file) => {
                self.open_retry_started = None;
                Ok(Some(file))
            }
            // On Unix, a held file unlinked by the releasing holder between
            // `open` and `fstat` has `nlink == 0` and fails validation with
            // `NotFound`; retry opening within the release retry budget.
            Err(error) if error.kind() == io::ErrorKind::NotFound && self.within_retry_budget() => {
                Ok(None)
            }
            Err(error) => Err(self.classify_open_error(&error)),
        }
    }

    pub(super) fn classify_open_error(&mut self, error: &io::Error) -> Liveness {
        if is_transient_release_error(error) && self.within_retry_budget() {
            return Liveness::Busy;
        }
        self.held_path = None;
        Liveness::Unavailable
    }

    fn within_retry_budget(&mut self) -> bool {
        self.open_retry_started.get_or_insert_with(Instant::now).elapsed() < RELEASE_RETRY_BUDGET
    }

    /// The identity of the held file this process holds the lock on.
    pub(super) fn id(&self) -> Option<&str> {
        self.locked.as_ref().map(|held| held.id.as_str())
    }

    pub(super) fn take_locked(&mut self) -> Option<LockedHeldFile> {
        self.locked.take()
    }
}

impl Drop for HeldFile {
    fn drop(&mut self) {
        let Some(held) = self.locked.take() else {
            return;
        };
        let dir_records_held = fs::read_to_string(self.lock_path.join(HELD_MARKER))
            .is_ok_and(|marker| marker == held.id);
        if !dir_records_held {
            held.remove_and_unlock();
        }
    }
}

/// The held file standing for `lock_path`.
///
/// The path is resolved first, so every alias of the lock directory
/// shares one held file.
pub(super) fn held_path(lock_path: &Path) -> io::Result<PathBuf> {
    let resolved = crate::realpath_missing(&crate::lexical_normalize(lock_path))?;
    crate::secure_user_lock_file_path(HELD_FILES_DIR, &resolved, HELD_FILE_EXTENSION)
}

/// The identity recorded in a held file, written the first time the
/// file is locked.
#[expect(
    clippy::verbose_file_reads,
    reason = "the locking handle is the only one Windows lets at a locked file"
)]
fn held_file_id(mut file: &File) -> io::Result<String> {
    let mut id = String::new();
    file.seek(SeekFrom::Start(0))?;
    file.read_to_string(&mut id)?;
    if id.is_empty() {
        id = mint_held_file_id()?;
        file.write_all(id.as_bytes())?;
    }
    Ok(id)
}

/// An identity no held file on any host shares. It decides whether a
/// waiter's file lock speaks for a directory's holder, so it comes from
/// the operating system's randomness rather than from the clock and
/// the pid, which two hosts can agree on.
fn mint_held_file_id() -> io::Result<String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes
        .iter()
        .flat_map(|byte| [HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 0xf)]])
        .map(char::from)
        .collect())
}
