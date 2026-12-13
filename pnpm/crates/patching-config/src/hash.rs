use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use sha2::{
    Digest,
    Sha256,
};
use std::{
    collections::BTreeMap,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Error reading a patch file from disk during hashing.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum CalcPatchHashError {
    #[display("Patch file not found: {}", path.display())]
    #[diagnostic(code(ERR_PNPM_PATCH_NOT_FOUND))]
    PatchNotFound { path: PathBuf },

    #[display("Failed to read patch file {}: {source}", path.display())]
    ReadFile {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },
}

/// SHA-256 hex digest of one patch file, with CRLF normalized to LF.
pub fn create_hex_hash_from_file(path: &Path) -> Result<String, CalcPatchHashError> {
    let mut file = fs::File::open(path).map_err(|source| map_read_error(path, source))?;
    hash_normalized_reader(&mut file).map_err(|source| map_read_error(path, source))
}

fn map_read_error(path: &Path, source: io::Error) -> CalcPatchHashError {
    match source.kind() {
        io::ErrorKind::NotFound => CalcPatchHashError::PatchNotFound { path: path.to_path_buf() },
        _ => CalcPatchHashError::ReadFile { path: path.to_path_buf(), source },
    }
}

fn hash_normalized_reader(reader: &mut impl io::Read) -> io::Result<String> {
    const CHUNK_BYTES: usize = 64 * 1024;
    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; CHUNK_BYTES];
    let mut carry_len = 0_usize;
    let mut pending_cr = false;

    loop {
        let read_len = read_with_retry(reader, &mut buf[carry_len..])?;
        let total = carry_len + read_len;
        if read_len == 0 {
            flush_utf8_lossy(&buf[..total], &mut hasher, &mut pending_cr);
            break;
        }
        carry_len = feed_utf8_chunks(&mut buf, total, &mut hasher, &mut pending_cr);
    }

    if pending_cr {
        hasher.update(b"\r");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn read_with_retry(reader: &mut impl io::Read, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match reader.read(buf) {
            Ok(read_len) => return Ok(read_len),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

fn feed_utf8_chunks(
    buf: &mut [u8],
    total: usize,
    hasher: &mut Sha256,
    pending_cr: &mut bool,
) -> usize {
    let mut offset = 0_usize;
    while offset < total {
        match std::str::from_utf8(&buf[offset..total]) {
            Ok(valid) => {
                feed_crlf_normalized(hasher, pending_cr, valid);
                return 0;
            }
            Err(err) => {
                let valid_end = offset + err.valid_up_to();
                if let Ok(valid) = std::str::from_utf8(&buf[offset..valid_end]) {
                    feed_crlf_normalized(hasher, pending_cr, valid);
                }
                let Some(error_len) = err.error_len() else {
                    let carry = total - valid_end;
                    buf.copy_within(valid_end..total, 0);
                    return carry;
                };
                feed_crlf_normalized(
                    hasher,
                    pending_cr,
                    char::REPLACEMENT_CHARACTER.encode_utf8(&mut [0_u8; 4]),
                );
                offset = valid_end + error_len;
            }
        }
    }
    0
}

fn flush_utf8_lossy(mut slice: &[u8], hasher: &mut Sha256, pending_cr: &mut bool) {
    while !slice.is_empty() {
        match std::str::from_utf8(slice) {
            Ok(valid) => {
                feed_crlf_normalized(hasher, pending_cr, valid);
                break;
            }
            Err(err) => {
                if let Ok(valid) = std::str::from_utf8(&slice[..err.valid_up_to()]) {
                    feed_crlf_normalized(hasher, pending_cr, valid);
                }
                feed_crlf_normalized(
                    hasher,
                    pending_cr,
                    char::REPLACEMENT_CHARACTER.encode_utf8(&mut [0_u8; 4]),
                );
                let skip = err.valid_up_to()
                    + err
                        .error_len()
                        .unwrap_or_else(|| slice.len() - err.valid_up_to());
                slice = &slice[skip..];
            }
        }
    }
}

fn feed_crlf_normalized(hasher: &mut Sha256, pending_cr: &mut bool, mut text: &str) {
    if text.is_empty() {
        return;
    }
    if *pending_cr {
        if !text.starts_with('\n') {
            hasher.update(b"\r");
        }
        *pending_cr = false;
    }
    if let Some(stripped) = text.strip_suffix('\r') {
        *pending_cr = true;
        text = stripped;
    }
    if !text.contains("\r\n") {
        hasher.update(text.as_bytes());
        return;
    }
    for (idx, part) in text.split("\r\n").enumerate() {
        if idx > 0 {
            hasher.update(b"\n");
        }
        hasher.update(part.as_bytes());
    }
}

/// SHA-256 hex digests for every patch file in `patches`.
///
/// The map keys are passed through verbatim; those are the
/// `patchedDependencies` keys (e.g. `lodash@4.17.21`); the values
/// are absolute patch file paths and are replaced with their
/// per-file hex digests.
pub fn calc_patch_hashes<Iter>(
    patches: Iter,
) -> Result<BTreeMap<String, String>, CalcPatchHashError>
where
    Iter: IntoIterator<Item = (String, PathBuf)>,
{
    let mut result = BTreeMap::new();
    for (key, path) in patches {
        let hash = create_hex_hash_from_file(&path)?;
        result.insert(key, hash);
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
