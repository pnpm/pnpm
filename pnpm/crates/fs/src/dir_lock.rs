//! A cross-process advisory lock over a shared directory.
//!
//! Creating a directory is atomic on every platform pacquet supports, so
//! the winner of a `create_dir` race owns the lock and everyone else
//! waits. Nothing enforces it: a lock only protects a resource whose
//! every writer takes the same lock.
//!
//! A directory outlives the process that created it, so on its own it
//! cannot tell a waiter whether its holder is still at work or died
//! holding it, interrupted by `Ctrl+C`, say. The holder therefore also
//! keeps an OS file lock on the held file standing for the directory in
//! the per-user lock directory, for as long as it holds the lock. The OS
//! releases that lock when the holder's process ends, however it ends.
//! Only the process holding the file lock creates, removes, or takes
//! over the directory, so a waiter that gets the file lock and still
//! finds the directory there knows its holder is gone, and takes it
//! over at once instead of sitting out its whole wait.
//!
//! The held file lives outside the guarded directory because an OS file
//! lock makes the file unreadable to every other handle on Windows, and
//! the guarded directory may be one pnpm reads through while holding the
//! lock, such as the global bin directory. A holder records the held
//! file's identity in its directory, and removes the held file while
//! still holding the OS lock on it once the directory is gone, so the
//! per-user lock directory does not accumulate one file per path ever
//! locked. A holder that dies without releasing leaves both the
//! directory and the held file behind; the next waiter locks that held
//! file, reads the same identity, and takes over the directory at once.
//! A waiter that opens a held file the previous holder unlinked just
//! before unlocking detects via [`crate::copy_file_exclusive::path_still_names`]
//! that its handle no longer names the path and reopens it. A holder on
//! another host, whose lock directory is on a shared filesystem, has a
//! held file of its own and is judged by age.
//!
//! The directory stays the lock a pnpm without the file lock (an older
//! release, or one on a filesystem that cannot hold OS locks) agrees on.
//! Such a holder's liveness cannot be told, so its directory's age decides
//! when it counts as gone.
//!
//! An empty directory names no holder at all: it is either a claim that
//! is about to be recorded or the remains of a release that could not
//! remove the directory itself. A claimer with the file lock keeps every
//! waiter from getting that lock, so a waiter that has it gives any other
//! claimer [`UNRECORDED_GRACE`] to record itself and then removes the
//! directory.
//!
//! The lock is advisory in a second sense. [`DirLock::acquire`] gives
//! up after a bounded wait and reports that it could not take the lock,
//! so a caller can proceed unserialized rather than fail. A lock is
//! there to avoid a race, and a race lost is better than a command that
//! refuses to run.

use crate::{
    FsRemoveDirAll,
    Host,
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
    sync::atomic::{
        AtomicU64,
        Ordering,
    },
    thread::sleep,
    time::{
        Duration,
        Instant,
        SystemTime,
        UNIX_EPOCH,
    },
};

/// How often the lock directory is retried while another process holds
/// it.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How long a Windows lock-directory release may keep a competing
/// `create_dir` in the delete-pending state.
const RELEASE_RETRY_BUDGET: Duration = Duration::from_secs(1);

/// How long a waiter leaves an empty lock directory to a claimer that
/// has yet to record itself. The claimer writes its record right after
/// creating the directory, so this only has to cover a slow filesystem.
const UNRECORDED_GRACE: Duration = Duration::from_secs(2);

/// Names the file inside the lock directory that records who took it.
const OWNER_FILE: &str = "owner";

/// Names the file inside the lock directory that records which held
/// file its holder keeps the OS lock on.
const HELD_MARKER: &str = "held";

/// The per-user lock directory the held files live in.
const HELD_FILES_DIR: &str = "pnpm-dir-locks";

const HELD_FILE_EXTENSION: &str = "held";

/// A held lock. Released on drop.
#[derive(Debug)]
pub struct DirLock {
    path: PathBuf,
    /// Identifies this acquisition, so releasing can tell "the lock I
    /// took" from "a lock someone else took at the same path after mine
    /// was declared abandoned". Without it a slow holder would release
    /// its successor's lock on drop.
    token: String,
    /// The OS lock on the held file, kept for as long as the lock is.
    /// `None` when no held file could be locked; the directory is then
    /// the whole lock, and waiters judge it by its age.
    held: Option<LockedHeldFile>,
}

impl DirLock {
    /// Take the lock at `path`, waiting up to `wait` for whoever holds
    /// it. Returns `None` when the wait ran out.
    ///
    /// A lock directory whose holder's process has ended is taken over
    /// at once. When that cannot be told (the holder is an older pnpm,
    /// or the filesystem cannot hold an OS file lock) a directory older
    /// than `abandoned_after` is treated as left behind by a process
    /// that died holding it, and is taken over. That bound has to exceed
    /// how long the guarded work can legitimately take, or a slow holder
    /// gets its lock stolen, which is why it is the caller's to choose
    /// and not tied to `wait`.
    ///
    /// `Ok(None)` is a lock someone else holds; `Err` is one that could
    /// not be established at all. Callers that degrade rather than fail
    /// need to tell those apart.
    pub fn acquire(
        path: PathBuf,
        wait: Duration,
        abandoned_after: Duration,
    ) -> io::Result<Option<DirLock>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let deadline = Instant::now() + wait;
        let mut acquisition = Acquisition {
            held: HeldFile::open(&path),
            path,
            abandoned_after,
            deadline,
            release_retry_started: None,
            unrecorded: None,
        };
        loop {
            match acquisition.poll()? {
                CreateAttempt::Claimed => return acquisition.claim().map(Some),
                CreateAttempt::Retry => continue,
                CreateAttempt::Held => {}
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            sleep(POLL_INTERVAL);
        }
    }

    /// Reports whether this acquisition still owns the lock after a possible takeover.
    pub fn is_owner(&self) -> io::Result<bool> {
        match fs::read_to_string(self.path.join(OWNER_FILE)) {
            Ok(owner) => Ok(owner == self.token),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// One process's attempt to take the lock at `path`, polled until it
/// succeeds or the deadline passes.
struct Acquisition {
    path: PathBuf,
    held: HeldFile,
    abandoned_after: Duration,
    deadline: Instant,
    release_retry_started: Option<Instant>,
    unrecorded: Option<UnrecordedDir>,
}

/// An empty lock directory, as first seen by this acquisition.
struct UnrecordedDir {
    /// Tells the directory apart from another one created at its path
    /// between two polls.
    modified: SystemTime,
    since: Instant,
}

impl Acquisition {
    /// One poll: create the directory, remove one whose holder is gone so
    /// that the next poll can, or find it held.
    fn poll(&mut self) -> io::Result<CreateAttempt> {
        if self.held.lock() == Liveness::Busy {
            return Ok(CreateAttempt::Held);
        }
        match try_create_lock_dir(&self.path, self.deadline, &mut self.release_retry_started)? {
            CreateAttempt::Held => {}
            attempt => return Ok(attempt),
        }
        // Best-effort: a removal that fails is retried on the next poll,
        // and a directory already gone was removed by a process without
        // the held file.
        if is_abandoned(&self.path, self.abandoned_after, self.held.id())
            && remove_lock_dir::<Host>(&self.path).is_ok()
        {
            return Ok(CreateAttempt::Retry);
        }
        if self.unrecorded_grace_expired() && remove_empty_dir(&self.path).is_ok() {
            self.unrecorded = None;
            return Ok(CreateAttempt::Retry);
        }
        Ok(CreateAttempt::Held)
    }

    /// Whether this process holds the file lock and the directory has
    /// been empty for [`UNRECORDED_GRACE`]. Timed by this process's own
    /// clock, since the directory's timestamp may come from another
    /// host's.
    fn unrecorded_grace_expired(&mut self) -> bool {
        let Some(modified) = self.held.id().and_then(|_| empty_dir_modified(&self.path)) else {
            self.unrecorded = None;
            return false;
        };
        match &self.unrecorded {
            Some(seen) if seen.modified == modified => seen.since.elapsed() >= UNRECORDED_GRACE,
            _ => {
                self.unrecorded = Some(UnrecordedDir { modified, since: Instant::now() });
                false
            }
        }
    }

    fn claim(self) -> io::Result<DirLock> {
        claim(self.path, self.held)
    }
}

/// What the OS lock on the held file says about the lock directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Liveness {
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
/// handle open across [`POLL_INTERVAL`] and holds a released held file
/// in the delete-pending state. On Unix an open descriptor does not
/// keep an unlinked path alive, so a waiting process reuses its open
/// handle across polls until the inode is unlinked or locked.
struct HeldFile {
    lock_path: PathBuf,
    held_path: Option<PathBuf>,
    #[cfg(not(windows))]
    waiting: Option<File>,
    locked: Option<LockedHeldFile>,
    open_retry_started: Option<Instant>,
}

#[derive(Debug)]
struct LockedHeldFile {
    file: File,
    path: PathBuf,
    id: String,
}

impl LockedHeldFile {
    /// Unlink the held file while still holding its OS lock, then drop
    /// the handle so the lock releases only after the path is gone.
    fn remove_and_unlock(self) {
        let _ = fs::remove_file(&self.path);
        drop(self.file);
    }
}

impl HeldFile {
    fn open(lock_path: &Path) -> Self {
        Self {
            lock_path: lock_path.to_path_buf(),
            held_path: held_path(lock_path).ok(),
            #[cfg(not(windows))]
            waiting: None,
            locked: None,
            open_retry_started: None,
        }
    }

    fn lock(&mut self) -> Liveness {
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

    fn open_file(&mut self, path: &Path) -> Result<Option<File>, Liveness> {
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

    fn classify_open_error(&mut self, error: &io::Error) -> Liveness {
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
    fn id(&self) -> Option<&str> {
        self.locked.as_ref().map(|held| held.id.as_str())
    }

    fn take_locked(&mut self) -> Option<LockedHeldFile> {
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
fn held_path(lock_path: &Path) -> io::Result<PathBuf> {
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

/// What one attempt at creating the lock directory settled.
enum CreateAttempt {
    /// The directory is ours.
    Claimed,
    /// The attempt should be repeated at once: a release was still in
    /// flight and slept out, or an abandoned directory was removed.
    Retry,
    /// Someone else holds the lock.
    Held,
}

/// Try to create the lock directory once.
///
/// On Windows a directory being released is briefly un-creatable, which is
/// retried within its own budget rather than reported as contention.
fn try_create_lock_dir(
    path: &Path,
    deadline: Instant,
    release_retry_started: &mut Option<Instant>,
) -> io::Result<CreateAttempt> {
    let error = match fs::create_dir(path) {
        Ok(()) => return Ok(CreateAttempt::Claimed),
        Err(error) => error,
    };
    if is_transient_release_error(&error) {
        let started = release_retry_started.get_or_insert_with(Instant::now);
        if Instant::now() >= deadline || started.elapsed() >= RELEASE_RETRY_BUDGET {
            return Err(error);
        }
        sleep(POLL_INTERVAL);
        return Ok(CreateAttempt::Retry);
    }
    if error.kind() != io::ErrorKind::AlreadyExists {
        return Err(error);
    }
    *release_retry_started = None;
    Ok(CreateAttempt::Held)
}

fn is_transient_release_error(
    #[cfg_attr(not(windows), allow(unused, reason = "only inspected on Windows"))]
    error: &io::Error,
) -> bool {
    #[cfg(windows)]
    {
        matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::ResourceBusy)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

impl Drop for DirLock {
    fn drop(&mut self) {
        // Only release a lock that is still ours. A holder judged by age
        // alone (because it or its successor lacks the held file) may
        // have had its directory removed and replaced by the next process
        // in line; removing that one would hand the resource to two
        // processes at once.
        //
        // Reading the record and removing the directory are two steps, so
        // a takeover landing between them is still removable, the check
        // narrows the window from the whole guarded operation to a couple
        // of syscalls, it does not close it. Closing it needs an atomic
        // compare-and-remove no portable filesystem API offers. The
        // residual is acceptable because reaching it requires a takeover
        // by age, which requires this holder to have already run past
        // `abandoned_after`, a bound the caller sizes well above the
        // work being guarded.
        match fs::read_to_string(self.path.join(OWNER_FILE)) {
            Ok(owner) if owner != self.token => return,
            Err(error) if error.kind() != io::ErrorKind::NotFound => return,
            _ => {}
        }
        if release_lock_dir::<Host>(&self.path).is_ok()
            && let Some(held) = self.held.take()
        {
            // Unlinked under the OS lock and unlocked only now, so no
            // waiter gets the file lock while the directory is still
            // there or mistakes the released inode for the active path.
            held.remove_and_unlock();
        }
    }
}

/// Record this process as the owner of a lock directory it just created.
/// A lock that cannot be recorded is given back, since [`Drop`] would
/// have no way to tell at release time whether it is still ours.
fn claim(path: PathBuf, mut held: HeldFile) -> io::Result<DirLock> {
    let token = mint_token();
    if let Err(error) = record_claim(&path, &token, held.id()) {
        let _ = release_lock_dir::<Host>(&path);
        return Err(error);
    }
    Ok(DirLock { path, token, held: held.take_locked() })
}

/// The marker goes in before the record, so a claimer that dies between
/// the two is taken over at once rather than judged by age.
fn record_claim(path: &Path, token: &str, held_id: Option<&str>) -> io::Result<()> {
    if let Some(held_id) = held_id {
        fs::write(path.join(HELD_MARKER), held_id)?;
    }
    fs::write(path.join(OWNER_FILE), token)
}

/// A value no concurrent acquisition shares. The clock supplies
/// cross-process (and cross-host, for a store on a network filesystem)
/// distinctness that a pid alone cannot, and the counter separates two
/// acquisitions within the same clock tick.
fn mint_token() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}-{nanos}-{}", crate::process_id(), COUNTER.fetch_add(1, Ordering::Relaxed))
}

/// Whether the lock directory at `path` belongs to nobody any more.
///
/// Holding the file lock on the held file whose identity the directory
/// records settles it: its holder would hold that lock if it were still
/// running. Any other directory is judged by its age.
fn is_abandoned(path: &Path, abandoned_after: Duration, held_id: Option<&str>) -> bool {
    if let Some(held_id) = held_id
        && fs::read_to_string(path.join(HELD_MARKER)).is_ok_and(|marker| marker == held_id)
    {
        return true;
    }
    is_older_than(path, abandoned_after)
}

fn is_older_than(path: &Path, age: Duration) -> bool {
    let Ok(modified) = fs::metadata(path).and_then(|meta| meta.modified()) else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|elapsed| elapsed > age)
}

/// When the directory at `path` was last modified, or `None` when it is
/// not empty or cannot be read.
fn empty_dir_modified(path: &Path) -> Option<SystemTime> {
    let modified = fs::metadata(path).and_then(|meta| meta.modified()).ok()?;
    fs::read_dir(path)
        .ok()?
        .next()
        .is_none()
        .then_some(modified)
}

/// Remove this process's own lock directory, waiting out a handle that
/// another program briefly holds on it. Nobody else retries the removal
/// once the lock is released.
fn release_lock_dir<Sys: FsRemoveDirAll>(path: &Path) -> io::Result<()> {
    crate::retry::retry_fs_operation_for(
        || remove_lock_dir::<Sys>(path),
        crate::is_transient_file_lock_error,
        RELEASE_RETRY_BUDGET,
    )
}

/// Remove a lock directory once. A directory that is already gone counts
/// as removed, and the next `create_dir` decides who claims it.
///
/// Where Windows virtualizes the per-user directories, `remove_dir_all`
/// deletes the entries and then fails with a sharing violation on the
/// directory itself, every time, while a plain `remove_dir` succeeds.
fn remove_lock_dir<Sys: FsRemoveDirAll>(path: &Path) -> io::Result<()> {
    match Sys::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            remove_empty_dir(path).map_err(|_| error)
        }
        _ => Ok(()),
    }
}

/// Remove `path` only if it is an empty directory. The check and the
/// removal are one step, so a claim recorded meanwhile is left alone.
fn remove_empty_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
