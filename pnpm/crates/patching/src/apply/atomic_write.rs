use pnpm_fs::CopyPermissions as Permissions;
use std::{
    borrow::Cow,
    ffi::OsStr,
};
#[cfg(not(target_os = "wasi"))]
use std::{
    fs::{
        self,
        OpenOptions,
    },
    sync::atomic::{
        AtomicU64,
        Ordering,
    },
};

use diffy::patch_set::FileMode;
use std::{
    io::{
        self,
        Write,
    },
    path::Path,
};

/// Atomic write: stage `content` in a sibling temp file (with
/// `permissions` applied before the rename so the final file has the
/// right mode atomically), then `rename` over `target`. Mirrors the
/// pattern in
/// [`pnpm_lockfile::save_lockfile::write_atomic`](../../lockfile/src/save_lockfile.rs):
/// `create_new(true)` rather than `create + truncate` so we never
/// follow a symlink or truncate a file an attacker (or a crashed prior
/// install) pre-seeded at our predicted temp path; on `AlreadyExists`
/// the counter advances and we retry up to `MAX_TEMP_ATTEMPTS` times.
///
/// `rename` is atomic on Unix and replaces in-place on Windows, so an
/// IO failure mid-write leaves either the original file or the
/// rewritten one, never an empty dirent. **This is atomic against IO
/// errors, not against power loss**: we don't `fsync` the temp file
/// or the parent directory, so a host crash between rename and the
/// kernel's writeback flush can lose the rename. This matches Node's
/// `fs.writeFileSync` semantics; it doesn't fsync either, and a
/// partially-written patched install is recoverable by re-running
/// `pnpm install` anyway.
///
/// As a side effect, `rename` creates a fresh inode at `target`,
/// breaking any hardlink the path previously shared with the content-
/// addressable store; the store inode (and every other hardlink to it)
/// stays untouched.
#[cfg(not(target_os = "wasi"))]
pub(super) fn write_atomic_with_mode(
    target: &Path,
    content: &[u8],
    permissions: Option<&Permissions>,
) -> io::Result<()> {
    /// Sixteen fresh counter values is plenty, under benign
    /// conditions we never collide; under shared-store-across-
    /// containers the chance of 16 consecutive same-pid same-counter
    /// collisions is negligible. Matches the constant in
    /// `pnpm_lockfile::save_lockfile::write_atomic`.
    const MAX_TEMP_ATTEMPTS: usize = 16;

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let pid = crate::process::id();
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let file_name = target
        .file_name()
        .map(OsStr::to_string_lossy)
        .map(Cow::into_owned)
        .unwrap_or_else(|| String::from("patched"));

    let mut last_already_exists: Option<io::Error> = None;
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".{file_name}.{pid}.{counter}.pacquet-tmp"));

        let file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                last_already_exists = Some(error);
                continue;
            }
            Err(error) => return Err(error),
        };

        return stage_and_replace(file, &tmp, target, content, permissions);
    }

    Err(last_already_exists.unwrap_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "exhausted temp-path attempts for atomic patch write",
        )
    }))
}

#[cfg(not(target_os = "wasi"))]
fn stage_and_replace(
    mut file: fs::File,
    tmp: &Path,
    target: &Path,
    content: &[u8],
    permissions: Option<&Permissions>,
) -> io::Result<()> {
    if let Err(error) = file.write_all(content) {
        drop(file);
        let _ = fs::remove_file(tmp);
        return Err(error);
    }

    if let Some(permissions) = permissions
        && let Err(error) = permissions.apply_to_file(&file)
    {
        drop(file);
        let _ = fs::remove_file(tmp);
        return Err(error);
    }

    // Close before rename. Required on Windows: `MoveFileEx`
    // over a still-open source handle fails with a sharing
    // violation.
    drop(file);

    fs::rename(tmp, target)
        .inspect_err(|_| {
            let _ = fs::remove_file(tmp);
        })
}

#[cfg(target_os = "wasi")]
pub(super) fn write_atomic_with_mode(
    target: &Path,
    content: &[u8],
    permissions: Option<&Permissions>,
) -> io::Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let mut temporary = if let Some(permissions) = permissions {
        tempfile::Builder::new()
            .make_in(parent, |path| pnpm_fs::create_new_with_mode(path, permissions.mode()))?
    } else {
        pnpm_fs::umask_named_tempfile_in(parent)?
    };
    temporary.write_all(content)?;
    if let Some(permissions) = permissions {
        permissions.apply_to_file(temporary.as_file())?;
    }
    temporary.persist(target).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(any(unix, target_os = "wasi"))]
pub(super) fn create_permissions(new_mode: Option<&FileMode>) -> Option<Permissions> {
    new_mode
        .copied()
        .and_then(file_mode_bits)
        .map(Permissions::from_mode)
}

#[cfg(not(any(unix, target_os = "wasi")))]
pub(super) fn create_permissions(_new_mode: Option<&FileMode>) -> Option<Permissions> {
    None
}

pub(super) fn modify_permissions(
    target: &Path,
    new_mode: Option<&FileMode>,
) -> io::Result<Permissions> {
    #[cfg(any(unix, target_os = "wasi"))]
    if let Some(bits) = new_mode.copied().and_then(file_mode_bits) {
        return Ok(Permissions::from_mode(bits));
    }
    #[cfg(not(any(unix, target_os = "wasi")))]
    let _ = new_mode;
    #[cfg(not(target_os = "wasi"))]
    return Ok(Permissions::of_metadata(&fs::metadata(target)?));
    #[cfg(target_os = "wasi")]
    pnpm_fs::copy_permissions(target)
}

#[cfg(unix)]
pub(super) fn needs_mode_change(target: &Path, new_mode: Option<&FileMode>) -> bool {
    let Some(bits) = new_mode.copied().and_then(file_mode_bits) else {
        return false;
    };
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(target)
        .map(|metadata| (metadata.permissions().mode() & 0o777) != bits)
        .unwrap_or(true)
}

#[cfg(target_os = "wasi")]
pub(super) fn needs_mode_change(target: &Path, new_mode: Option<&FileMode>) -> bool {
    let Some(bits) = new_mode.copied().and_then(file_mode_bits) else {
        return false;
    };
    pnpm_fs::copy_permissions(target)
        .map(|permissions| permissions.mode() & 0o777 != bits)
        .unwrap_or(true)
}

#[cfg(not(any(unix, target_os = "wasi")))]
pub(super) fn needs_mode_change(_target: &Path, _new_mode: Option<&FileMode>) -> bool {
    false
}

#[cfg(any(unix, target_os = "wasi"))]
fn file_mode_bits(mode: FileMode) -> Option<u32> {
    match mode {
        FileMode::Executable => Some(0o755),
        FileMode::Regular => Some(0o644),
        _ => None,
    }
}
