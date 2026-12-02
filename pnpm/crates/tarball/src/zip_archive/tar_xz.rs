//! Extracting a downloaded `.tar.xz` archive.

use super::{
    IgnoreEntryFilter,
    Read,
    TarLimits,
    TarballError,
};
use crate::extract::extract_tarball_entries_with_bins;
use pnpm_store_dir::{
    PackageFilesIndex,
    StoreDir,
};

/// Ceiling on the memory one xz block may ask the decoder for. `xz -9`
/// needs 65 MiB, so a block that asks for more is not a release archive.
const MAX_XZ_DECODER_KIB: u32 = 256 * 1024;

/// Decompress `buffer` and store the entries of the tar it holds, each
/// without the archive's top-level directory.
pub(super) fn extract_tar_xz(
    (buffer, package_url): (&[u8], &str),
    store_dir: &StoreDir,
    ignore_file_pattern: Option<&IgnoreEntryFilter>,
    limits: TarLimits,
) -> Result<(pnpm_fs::CasPaths, PackageFilesIndex), TarballError> {
    let tar = unxz(buffer, package_url, limits)?;
    let (paths, index, _) =
        extract_tarball_entries_with_bins(&tar, limits, store_dir, ignore_file_pattern)?;
    Ok((paths, index))
}

fn unxz(buffer: &[u8], package_url: &str, limits: TarLimits) -> Result<Vec<u8>, TarballError> {
    let max_decoded = limits.max_decoded();
    let mut tar = Vec::new();
    lzma_rust2::XzReader::new_mem_limit(buffer, true, MAX_XZ_DECODER_KIB)
        .take(max_decoded.saturating_add(1))
        .read_to_end(&mut tar)
        .map_err(|source| TarballError::DecodeXz { url: package_url.to_string(), source })?;
    if tar.len() as u64 > max_decoded {
        return Err(TarballError::ArchiveLimit(crate::ArchiveLimit::Payload(max_decoded)));
    }
    Ok(tar)
}

#[cfg(test)]
mod tests;
