//! Extracting a downloaded `.tar.xz` archive.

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

/// Ceiling on the memory one xz block may ask the decoder for. `xz -9`
/// needs 65 MiB, so a block that asks for more is not a release archive.
const MAX_XZ_DECODER_KIB: u32 = 256 * 1024;

/// Decompress `buffer` and store the entries of the tar it holds, each
/// without the archive's top-level directory. The tar is walked as it
/// decodes, so it is never held in memory whole. The xz stream is read to
/// its end, so a damaged trailer fails the extraction.
pub(super) fn extract_tar_xz(
    buffer: &[u8],
    store_dir: &StoreDir,
    ignore_file_pattern: Option<&IgnoreEntryFilter>,
    limits: TarLimits,
) -> Result<(pnpm_fs::CasPaths, PackageFilesIndex), TarballError> {
    let mut tar = xz_decoder(buffer);
    let (paths, index, _) =
        extract_tarball_entries_streaming(&mut tar, limits, store_dir, ignore_file_pattern)?;
    drain_after_archive(&mut tar, limits.max_non_payload)?;
    Ok((paths, index))
}

/// The decoder of the xz stream `buffer`, under [`MAX_XZ_DECODER_KIB`].
pub(crate) fn xz_decoder(buffer: &[u8]) -> lzma_rust2::XzReader<&[u8]> {
    lzma_rust2::XzReader::new_mem_limit(buffer, true, MAX_XZ_DECODER_KIB)
}

#[cfg(test)]
mod tests;
