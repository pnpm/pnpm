//! Extracting a downloaded `.tar.zst` archive.

use super::{
    IgnoreEntryFilter,
    TarLimits,
    TarballError,
};
use crate::extract::{
    drain_after_archive,
    extract_tarball_entries_streaming,
};
use pnpm_store_dir::{
    PackageFilesIndex,
    StoreDir,
};
use std::io::{
    self,
    Read,
};

/// The largest zstd window an archive may use, as `log2` of its size:
/// 128 MiB, the window `zstd --long=27` writes and the default limit of the
/// `zstd` CLI. Release archives are not bound by the smaller window a
/// `Content-Encoding: zstd` response may use.
#[cfg(not(target_family = "wasm"))]
const ZSTD_ARCHIVE_WINDOW_LOG_MAX: u32 = 27;

/// Decompress `buffer` and store the entries of the tar it holds, each
/// without the archive's top-level directory. The tar is walked as it
/// decodes, so it is never held in memory whole. The zstd stream is read to
/// its end, so a truncated frame fails the extraction.
pub(super) fn extract_tar_zst(
    download: (&[u8], &str),
    store_dir: &StoreDir,
    ignore_file_pattern: Option<&IgnoreEntryFilter>,
    limits: TarLimits,
) -> Result<(pnpm_fs::CasPaths, PackageFilesIndex), TarballError> {
    read_tar_zst(download, |tar| {
        let (paths, index, _) =
            extract_tarball_entries_streaming(&mut *tar, limits, store_dir, ignore_file_pattern)?;
        drain_after_archive(tar, limits.max_non_payload)?;
        Ok((paths, index))
    })
}

/// Run `read_tar` on the tar that `buffer`, downloaded from `url`, holds
/// compressed with zstd. A failure of the zstd stream, such as a window
/// larger than [`ZSTD_ARCHIVE_WINDOW_LOG_MAX`], fails with an error that
/// names `url`.
pub(crate) fn read_tar_zst<Output>(
    (buffer, url): (&[u8], &str),
    read_tar: impl FnOnce(&mut dyn Read) -> Result<Output, TarballError>,
) -> Result<Output, TarballError> {
    let decompress_failed =
        |source| TarballError::DecompressDownload { url: url.to_string(), source };
    let mut tar =
        FailureRecorder { inner: zstd_decoder(buffer).map_err(decompress_failed)?, failure: None };
    let output = read_tar(&mut tar);
    match tar.failure {
        Some(failure) if output.is_err() => Err(decompress_failed(failure)),
        _ => output,
    }
}

#[cfg(not(target_family = "wasm"))]
fn zstd_decoder(buffer: &[u8]) -> io::Result<impl Read + '_> {
    let mut decoder = zstd::stream::read::Decoder::with_buffer(buffer)?;
    decoder.window_log_max(ZSTD_ARCHIVE_WINDOW_LOG_MAX)?;
    Ok(decoder)
}

#[cfg(target_family = "wasm")]
fn zstd_decoder(_buffer: &[u8]) -> io::Result<io::Empty> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "zstd archives are not supported on WebAssembly",
    ))
}

/// Remembers the first read error, which the tar reader above it reports
/// without the URL.
struct FailureRecorder<Inner> {
    inner: Inner,
    failure: Option<io::Error>,
}

impl<Inner: Read> Read for FailureRecorder<Inner> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner
            .read(buf)
            .inspect_err(|error| {
                self.failure.get_or_insert_with(|| io::Error::new(error.kind(), error.to_string()));
            })
    }
}

#[cfg(test)]
mod tests;
