use super::open_file::open_no_follow;
use std::path::Path;

pub(crate) const MAX_LICENSE_FILE_SIZE: usize = 1024 * 1024;

/// The license file's contents, or `None` when the path is not a regular
/// file, exceeds `max_bytes`, or cannot be read. A symlink is not followed
/// and a FIFO does not block on open.
pub(crate) fn read_license_file_bounded(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    use std::io::Read as _;

    let file = open_no_follow(path).ok()?;
    let metadata = file
        .metadata()
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let len = usize::try_from(metadata.len())
        .ok()
        .filter(|len| *len <= max_bytes)?;
    let mut contents = Vec::with_capacity(len);
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut contents)
        .ok()?;
    (contents.len() <= max_bytes).then_some(contents)
}
