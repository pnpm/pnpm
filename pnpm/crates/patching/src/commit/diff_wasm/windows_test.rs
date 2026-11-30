use std::{
    fs,
    io,
    path::Path,
};

pub(super) fn is_executable(_path: &Path, _metadata: &fs::Metadata) -> io::Result<bool> {
    Ok(false)
}
