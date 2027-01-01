use std::io;

/// Whether `err`, returned by a directory removal such as
/// [`std::fs::remove_dir`], means the directory still holds entries.
///
/// POSIX lets `rmdir` report that as either `ENOTEMPTY` or `EEXIST`.
/// Linux, macOS and Windows use the former. illumos and Solaris use the
/// latter, which Rust maps to [`io::ErrorKind::AlreadyExists`]. Only pass
/// errors from a directory removal: from other calls `AlreadyExists` has
/// its usual meaning.
#[must_use]
pub fn is_dir_not_empty(err: &io::Error) -> bool {
    matches!(err.kind(), io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::AlreadyExists)
}

#[cfg(test)]
mod tests;
