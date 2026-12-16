use super::{
    COPY_BUFFER_SIZE,
    WriteCasFileFromReaderError,
    WrittenFile,
    commit_or_repair_temp_file_locked,
    readers_have_equal_contents,
    stream_into_temp_file,
    write_cas_error,
};
use crate::{
    FileHash,
    StoreDir,
};
use pnpm_fs::{
    FileMode,
    StoreFile,
    TempFile,
    cas_write_lock,
    create_exclusive_temp_file,
    file_mode::EXEC_MODE,
};
use sha2::{
    Digest,
    Sha512,
};
use std::{
    fs,
    io::{
        self,
        Read,
        Seek,
    },
    path::Path,
};

impl StoreDir {
    /// Stream a seekable regular `file` into the store directory without
    /// buffering its contents in memory or writing a temp file on warm hits.
    ///
    /// Hashing the opened file first lets a cache hit stream-compare directly
    /// against the existing CAS blob under the per-path lock with no temp-file
    /// writes. On a miss, the temp file is created directly in the destination
    /// shard directory (`files/XX/`) so inherited permissions match
    /// [`StoreDir::write_cas_file`].
    pub fn write_cas_file_from_file(
        &self,
        file: &mut fs::File,
        executable: bool,
    ) -> Result<WrittenFile, WriteCasFileFromReaderError> {
        let (file_hash, size) = hash_seekable_file(file)?;
        let file_path = self.cas_file_path(file_hash, executable);
        self.ensure_shard_dir(&file_path, file_hash[0])
            .map_err(WriteCasFileFromReaderError::Write)?;
        let blob_mode = commit_seekable_file(file, file_hash, executable, size, &file_path)?;
        Ok(WrittenFile { file: StoreFile::with_mode(file_path, blob_mode), hash: file_hash, size })
    }
}

fn hash_seekable_file(file: &mut fs::File) -> Result<(FileHash, u64), WriteCasFileFromReaderError> {
    let mut hasher = Sha512::new();
    let mut buffer = vec![0u8; COPY_BUFFER_SIZE];
    let mut size: u64 = 0;
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                hasher.update(&buffer[..read]);
                size += read as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(WriteCasFileFromReaderError::Read(error)),
        }
    }
    Ok((hasher.finalize(), size))
}

fn commit_seekable_file(
    file: &mut fs::File,
    file_hash: FileHash,
    executable: bool,
    size: u64,
    file_path: &Path,
) -> Result<Option<FileMode>, WriteCasFileFromReaderError> {
    let lock = cas_write_lock(file_path);
    let _guard = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

    let existing_meta = fs::symlink_metadata(file_path).ok();
    if existing_blob_matches(file, existing_meta.as_ref(), file_path, size) {
        return Ok(existing_meta.as_ref().and_then(pnpm_fs::file_mode::metadata_mode));
    }

    file.rewind().map_err(WriteCasFileFromReaderError::Read)?;
    let shard_dir = file_path.parent().expect("CAS file path always has a parent shard dir");
    let mode = executable.then_some(EXEC_MODE);
    let TempFile {
        path: tmp_path,
        file: tmp_file,
        mode: tmp_mode,
    } = create_exclusive_temp_file(shard_dir, "stream", mode).map_err(write_cas_error)?;
    let streamed = stream_into_temp_file(file, tmp_file, &tmp_path, Some(size));
    let Ok((copied_hash, _)) = streamed else {
        let _ = fs::remove_file(&tmp_path);
        return Err(streamed.expect_err("err already checked"));
    };
    if copied_hash != file_hash {
        let _ = fs::remove_file(&tmp_path);
        return Err(WriteCasFileFromReaderError::Read(io::Error::other(
            "source file changed while writing to CAS",
        )));
    }
    commit_or_repair_temp_file_locked(&tmp_path, tmp_mode, file_path, existing_meta.as_ref(), size)
}

fn existing_blob_matches(
    file: &mut fs::File,
    existing_meta: Option<&fs::Metadata>,
    file_path: &Path,
    size: u64,
) -> bool {
    let Some(meta) = existing_meta else { return false };
    if !meta.file_type().is_file() || meta.len() != size {
        return false;
    }
    if file.rewind().is_err() {
        return false;
    }
    let Ok(mut existing) = fs::File::open(file_path) else {
        return false;
    };
    readers_have_equal_contents(file, &mut existing)
}
