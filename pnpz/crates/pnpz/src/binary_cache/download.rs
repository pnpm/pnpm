use super::CacheError;
use crate::{
    body::BodyReader,
    store::remove_tree,
};
use lzma_rust2::XzReader;
use pnpz_nix_store::{
    Compression,
    NarInfo,
    nar::{
        HashingReader,
        UnpackError,
        unpack,
    },
};
use std::{
    io::{
        self,
        BufReader,
        Read,
    },
    path::Path,
};

/// Decompresses and unpacks the archive that `body` downloads, then checks it
/// against the hash and size `narinfo` signs.
pub(super) fn unpack_verified(
    body: BodyReader,
    narinfo: &NarInfo,
    destination: &Path,
) -> Result<(), CacheError> {
    let outcome = unpack_and_check(body, narinfo, destination);
    if outcome.is_err() {
        // The tree is unverified. Losing the cleanup error is fine: the
        // caller reports why the download failed, and a leftover staging
        // directory is never read.
        let _ = remove_tree(destination);
    }
    outcome
}

fn unpack_and_check(
    compressed: BodyReader,
    narinfo: &NarInfo,
    destination: &Path,
) -> Result<(), CacheError> {
    let store_path = narinfo.store_path.to_string();
    let unpack_error = |source| CacheError::Unpack { store_path: store_path.clone(), source };
    let archive = decompress(narinfo.compression, compressed)
        .map_err(UnpackError::Read)
        .map_err(&unpack_error)?;
    // One byte past the signed size is enough to fail the size check below,
    // and it bounds what a hostile archive can make this machine decompress.
    let archive = archive.take(narinfo.nar_size + 1);
    let mut archive = HashingReader::new(BufReader::new(archive));
    unpack(&mut archive, destination).map_err(&unpack_error)?;
    let (hash, size) = archive
        .finish()
        .map_err(UnpackError::Read)
        .map_err(&unpack_error)?;
    if (hash, size) != (narinfo.nar_hash, narinfo.nar_size) {
        return Err(CacheError::HashMismatch {
            store_path,
            expected: format!("{} ({} bytes)", narinfo.nar_hash.to_sri(), narinfo.nar_size),
            found: format!("{} ({size} bytes)", hash.to_sri()),
        });
    }
    Ok(())
}

fn decompress(compression: Compression, compressed: BodyReader) -> io::Result<Box<dyn Read>> {
    Ok(match compression {
        Compression::None => Box::new(compressed),
        Compression::Xz => Box::new(XzReader::new(compressed, true)),
        Compression::Zstd => Box::new(zstd::stream::read::Decoder::new(compressed)?),
    })
}
