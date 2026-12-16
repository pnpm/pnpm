mod from_file;

use crate::{
    CafsFileInfo,
    FileHash,
    StoreDir,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_fs::{
    EnsureFileError,
    FileMode,
    StoreFile,
    TempFile,
    cas_write_lock,
    create_exclusive_temp_file,
    ensure_cas_file,
    ensure_parent_dir,
    file_mode::{
        EXEC_MODE,
        is_executable,
    },
    overwrite_file_in_place,
    rename_with_retry,
};
use sha2::{
    Digest,
    Sha512,
};
use std::{
    fs,
    io::{
        self,
        BufRead as _,
        Read,
        Write,
    },
    path::{
        Path,
        PathBuf,
    },
};

impl StoreDir {
    /// Path to a file in the store directory.
    #[expect(
        clippy::missing_panics_doc,
        reason = "a sha-512 digest renders to exactly the 128 ASCII hex digits the buffer holds"
    )]
    pub fn cas_file_path(&self, hash: FileHash, executable: bool) -> PathBuf {
        // Sha-512 → 64 bytes → 128 hex chars. Render into a stack
        // buffer so the per-file path build doesn't pay a String
        // allocation just for the digest. `write!` of `{:02x}` is
        // identical on the wire to `format!("{hash:x}")` for the
        // `digest::Output<Sha512>` value (a fixed-size byte array
        // whose `LowerHex` impl emits each byte as `%02x`).
        use std::io::Write as _;
        let mut hex_buf = [0u8; 128];
        let mut writer = &mut hex_buf[..];
        for byte in &hash {
            // `write!` on `&mut [u8]` never errors when the buffer is
            // large enough, 128 bytes is exactly the digest length.
            write!(writer, "{byte:02x}").expect("hex buffer sized for full sha-512 digest");
        }
        let hex = std::str::from_utf8(&hex_buf).expect("LowerHex of byte digest is ASCII");
        let suffix = if executable { "-exec" } else { "" };
        self.file_path_by_hex_str(hex, suffix)
    }

    /// Path to a content-addressed file given its pre-computed hex digest
    /// (from the `SQLite` store index) and its POSIX mode. Uses the same
    /// CAFS path layout pnpm does, so index entries written by either
    /// tool resolve to the same path.
    ///
    /// Returns `None` when `hex` is too short or not ASCII-hex.
    ///
    /// We require *more* than two hex chars, the first two become the
    /// shard directory `files/XX/`, and the rest is the file component.
    /// A two-char input produces an empty tail, which on disk is the
    /// shard directory itself (usually present), so without this tighter
    /// check a caller would hand a directory path back as if it were a
    /// CAFS file path. The ASCII-hex requirement additionally guards the
    /// `hex[..2]` slice inside `file_path_by_hex_str` from panicking on
    /// non-UTF-8-char-boundary input.
    pub fn cas_file_path_by_mode(&self, hex: &str, mode: u32) -> Option<PathBuf> {
        if hex.len() <= 2 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        // Same executable-bit rule the write side uses
        // (`pnpm_fs::file_mode::is_executable`), so a blob written as
        // `-exec` is read back as `-exec` and vice versa.
        let suffix = if is_executable(FileMode::from_mode(mode)) { "-exec" } else { "" };
        Some(self.file_path_by_hex_str(hex, suffix))
    }
}

/// A file [`StoreDir::write_cas_file`] or
/// [`StoreDir::write_cas_file_from_reader`] committed to the store.
#[derive(Debug)]
pub struct WrittenFile {
    /// The blob, with its mode (see [`ensure_cas_file`]).
    pub file: StoreFile,
    pub hash: FileHash,
    /// Byte count of the content.
    pub size: u64,
}

impl WrittenFile {
    /// The store index row for this file. `mode` is the mode the package
    /// declares, which the index keeps even though the blob's path keeps
    /// only its executable bit.
    pub fn index_entry(&self, mode: u32, checked_at: Option<u64>) -> CafsFileInfo {
        CafsFileInfo { digest: format!("{:x}", self.hash), mode, size: self.size, checked_at }
    }
}

/// Error type of [`StoreDir::write_cas_file`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum WriteCasFileError {
    WriteFile(EnsureFileError),
}

/// Error type of [`StoreDir::write_cas_file_from_reader`]. Splits the
/// reader side from the store side so the caller can attribute a
/// mid-stream failure to its actual origin, a tar/gzip decode error is
/// not a store-write error.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum WriteCasFileFromReaderError {
    /// The source reader failed while its bytes were being streamed in.
    Read(io::Error),
    /// The content-addressed store rejected the write.
    Write(WriteCasFileError),
}

impl StoreDir {
    /// Write a file from an npm package to the store directory.
    pub fn write_cas_file(
        &self,
        buffer: &[u8],
        executable: bool,
    ) -> Result<WrittenFile, WriteCasFileError> {
        let file_hash = Sha512::digest(buffer);
        let file_path = self.cas_file_path(file_hash, executable);
        let mode = executable.then_some(EXEC_MODE);

        self.ensure_shard_dir(&file_path, file_hash[0])?;

        let blob_mode =
            ensure_cas_file(&file_path, buffer, mode).map_err(WriteCasFileError::WriteFile)?;
        Ok(WrittenFile {
            file: StoreFile::with_mode(file_path, blob_mode),
            hash: file_hash,
            size: buffer.len() as u64,
        })
    }

    /// Stream a file from an npm package into the store directory
    /// without buffering it in memory.
    ///
    /// The content hash (and therefore the CAS path) is only known
    /// once the reader is exhausted, so the bytes stream into an
    /// exclusively-created temp file in the `files/` directory (same
    /// filesystem as the shards, so the final rename never crosses a
    /// mount) while the SHA-512 is computed incrementally, and the temp
    /// file is renamed to its content-addressed path at the end. Peak
    /// memory is one fixed copy buffer regardless of file size.
    ///
    /// A reader that yields the same bytes as a `buffer` handed to
    /// [`StoreDir::write_cas_file`] lands at the same path with the same
    /// guarantees: an existing regular file at the target is kept
    /// as the live entry only after a byte-compare against the streamed
    /// content, a corrupt regular file is repaired in place so its
    /// inode (and every hard link to it) survives (pnpm/pnpm#3445),
    /// and anything else is atomically replaced.
    ///
    /// When `expected_size` is given, a reader that yields any other
    /// number of bytes fails with the `Read` variant *before* anything
    /// reaches a content-addressed path, a truncated source (e.g. a
    /// cut-short archive) must not commit its partial content to the
    /// store, even though such a blob would be correctly addressed.
    pub fn write_cas_file_from_reader(
        &self,
        reader: &mut dyn Read,
        executable: bool,
        expected_size: Option<u64>,
    ) -> Result<WrittenFile, WriteCasFileFromReaderError> {
        let files_dir = self.files_dir();
        ensure_parent_dir(files_dir).map_err(write_cas_error)?;
        let mode = executable.then_some(EXEC_MODE);
        let TempFile {
            path: tmp_path,
            file,
            mode: tmp_mode,
        } = create_exclusive_temp_file(files_dir, "stream", mode).map_err(write_cas_error)?;

        let streamed = stream_into_temp_file(reader, file, &tmp_path, expected_size);
        let (file_hash, size) = match streamed {
            Ok(streamed) => streamed,
            Err(error) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(error);
            }
        };

        let file_path = self.cas_file_path(file_hash, executable);
        if let Err(error) = self.ensure_shard_dir(&file_path, file_hash[0]) {
            let _ = fs::remove_file(&tmp_path);
            return Err(WriteCasFileFromReaderError::Write(error));
        }

        let blob_mode = commit_streamed_temp_file(&tmp_path, tmp_mode, &file_path, size)?;
        Ok(WrittenFile { file: StoreFile::with_mode(file_path, blob_mode), hash: file_hash, size })
    }

    /// Ensure the shard directory (`files/XX/`) exists.
    pub(super) fn ensure_shard_dir(
        &self,
        file_path: &Path,
        shard_byte: u8,
    ) -> Result<(), WriteCasFileError> {
        if !self.shard_already_ensured(shard_byte) {
            let parent = file_path.parent().expect("CAS file path always has a parent shard dir");
            ensure_parent_dir(parent).map_err(WriteCasFileError::WriteFile)?;
            self.mark_shard_ensured(shard_byte);
        }
        Ok(())
    }
}

pub(super) fn write_cas_error(error: EnsureFileError) -> WriteCasFileFromReaderError {
    WriteCasFileFromReaderError::Write(WriteCasFileError::WriteFile(error))
}

/// Commit a fully streamed temp file to its content-addressed path,
/// consuming the temp in every outcome.
///
/// A regular file already at the hash-derived target is kept
/// (preserving its inode) only after its bytes are verified against the
/// freshly streamed temp, the same guarantee [`ensure_cas_file`]'s
/// byte-compare gives the buffered writer. A corrupt regular file is
/// repaired in place. Anything else (missing or torn blob, symlink or
/// other non-regular dirent, refused in-place write) is atomically
/// replaced by the rename, which is self-healing in every such state.
/// Returns the blob's mode: the existing blob's when it kept it, or
/// `tmp_mode` when it renamed the temp file into place.
fn commit_streamed_temp_file(
    tmp_path: &Path,
    tmp_mode: Option<FileMode>,
    file_path: &Path,
    size: u64,
) -> Result<Option<FileMode>, WriteCasFileFromReaderError> {
    // Serialize with buffer-based writers ([`ensure_cas_file`]) and
    // verifiers of the same path, per [`cas_write_lock`]'s
    // coordination contract.
    let lock = cas_write_lock(file_path);
    let _guard = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

    let existing_meta = fs::symlink_metadata(file_path).ok();
    let existing_is_live = existing_meta
        .as_ref()
        .filter(|meta| meta.file_type().is_file())
        .is_some_and(|meta| meta.len() == size)
        && files_have_equal_contents(tmp_path, file_path);
    if existing_is_live {
        let _ = fs::remove_file(tmp_path);
        return Ok(existing_meta.as_ref().and_then(pnpm_fs::file_mode::metadata_mode));
    }
    commit_or_repair_temp_file_locked(tmp_path, tmp_mode, file_path, existing_meta.as_ref(), size)
}

pub(super) fn commit_or_repair_temp_file_locked(
    tmp_path: &Path,
    tmp_mode: Option<FileMode>,
    file_path: &Path,
    existing_meta: Option<&fs::Metadata>,
    size: u64,
) -> Result<Option<FileMode>, WriteCasFileFromReaderError> {
    let existing_is_regular =
        existing_meta.map(fs::Metadata::file_type).is_some_and(|file_type| file_type.is_file());
    if existing_is_regular && repair_in_place(tmp_path, file_path, size) {
        let _ = fs::remove_file(tmp_path);
        return Ok(existing_meta.and_then(pnpm_fs::file_mode::metadata_mode));
    }
    if let Err(error) = rename_with_retry(tmp_path, file_path) {
        let _ = fs::remove_file(tmp_path);
        return Err(write_cas_error(EnsureFileError::RenameFile {
            tmp_path: tmp_path.to_path_buf(),
            file_path: file_path.to_path_buf(),
            error,
        }));
    }
    Ok(tmp_mode)
}

/// Overwrite the corrupt regular file at `file_path` in place with the
/// bytes just streamed into `tmp_path`, keeping the inode so hard links
/// to it from other projects' `node_modules` are healed by the same
/// write (pnpm/pnpm#3445). Returns false (the caller falls back to the
/// atomic rename) when the in-place write is refused or the result
/// fails a byte-compare against the temp, which covers a concurrent
/// process still mid-write on the same path.
fn repair_in_place(tmp_path: &Path, file_path: &Path, size: u64) -> bool {
    let Ok(mut tmp_reader) = fs::File::open(tmp_path) else { return false };
    overwrite_file_in_place(file_path, &mut tmp_reader, size)
        && files_have_equal_contents(tmp_path, file_path)
}

/// Copy the reader into the temp file, hashing as it goes, and return the
/// content hash and byte count.
///
/// The caller removes the temp file on every error.
pub(super) fn stream_into_temp_file(
    reader: &mut dyn Read,
    file: fs::File,
    tmp_path: &Path,
    expected_size: Option<u64>,
) -> Result<(FileHash, u64), WriteCasFileFromReaderError> {
    // Bytes arrive in decompressor-sized chunks (tens of KB);
    // BufWriter coalesces them so the kernel sees fewer, larger
    // writes.
    let mut writer = io::BufWriter::with_capacity(COPY_BUFFER_SIZE, file);
    let mut hasher = Sha512::new();
    let mut copy_buffer = vec![0u8; COPY_BUFFER_SIZE];
    let mut size: u64 = 0;
    let io_write_error = |error| {
        write_cas_error(EnsureFileError::WriteFile { file_path: tmp_path.to_path_buf(), error })
    };

    loop {
        match reader.read(&mut copy_buffer) {
            Ok(0) => break,
            Ok(read) => {
                hasher.update(&copy_buffer[..read]);
                writer
                    .write_all(&copy_buffer[..read])
                    .map_err(io_write_error)?;
                size += read as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(WriteCasFileFromReaderError::Read(error)),
        }
    }
    writer
        .into_inner()
        .map_err(io::IntoInnerError::into_error)
        .map_err(io_write_error)?;

    if let Some(expected) = expected_size
        && size != expected
    {
        return Err(WriteCasFileFromReaderError::Read(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!("reader yielded {size} bytes where {expected} were expected"),
        )));
    }
    Ok((hasher.finalize(), size))
}

/// Chunk size for [`StoreDir::write_cas_file_from_reader`]'s read loop
/// and its `BufWriter`. 128 KB keeps syscall count low without a
/// per-file allocation worth worrying about, the streaming path only
/// runs for large entries.
pub(super) const COPY_BUFFER_SIZE: usize = 128 * 1024;

/// Stream-compare two files' contents without loading either into
/// memory. Any open or read failure counts as "not equal"; every
/// caller's recovery for inequality (an atomic rename over the target)
/// is safe in each such state, so distinguishing them buys nothing.
fn files_have_equal_contents(left: &Path, right: &Path) -> bool {
    let Ok(mut file_a) = fs::File::open(left) else { return false };
    let Ok(mut file_b) = fs::File::open(right) else { return false };
    readers_have_equal_contents(&mut file_a, &mut file_b)
}

pub(super) fn readers_have_equal_contents(left: &mut fs::File, right: &mut fs::File) -> bool {
    let mut reader_a = io::BufReader::with_capacity(COPY_BUFFER_SIZE, left);
    let mut reader_b = io::BufReader::with_capacity(COPY_BUFFER_SIZE, right);
    loop {
        let (Ok(chunk_a), Ok(chunk_b)) = (reader_a.fill_buf(), reader_b.fill_buf()) else {
            return false;
        };
        if chunk_a.is_empty() || chunk_b.is_empty() {
            return chunk_a.is_empty() && chunk_b.is_empty();
        }
        let len = chunk_a.len().min(chunk_b.len());
        if chunk_a[..len] != chunk_b[..len] {
            return false;
        }
        reader_a.consume(len);
        reader_b.consume(len);
    }
}

#[cfg(test)]
mod tests;
