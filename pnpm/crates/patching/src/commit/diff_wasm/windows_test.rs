use std::{
    fs,
    io,
    path::Path,
};

#[expect(
    clippy::unnecessary_wraps,
    reason = "the wasm twin reads the permissions through a call that can fail"
)]
pub(super) fn is_executable(_path: &Path, _metadata: &fs::Metadata) -> io::Result<bool> {
    Ok(false)
}
