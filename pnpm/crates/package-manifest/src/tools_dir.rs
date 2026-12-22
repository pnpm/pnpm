//! Where a project's `node_modules` links its tools.

use std::{
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// The directory under a project's `node_modules` that holds the links of
/// its tools, which the project runs but never imports. No package is named
/// with a leading dot, so the project's code cannot import a tool.
pub const TOOLS_DIR: &str = ".pnpm-tools";

/// The directory of the direct dependency installed as `alias` under
/// `modules_dir`: its link under [`TOOLS_DIR`] for a tool, or else
/// `modules_dir/<alias>`. Only an absent tool entry falls back, so an entry
/// that cannot be read is still the one a caller reads, and fails there.
#[must_use]
pub fn installed_dependency_dir(modules_dir: &Path, alias: &str) -> PathBuf {
    let tool = modules_dir.join(TOOLS_DIR).join(alias);
    match fs::symlink_metadata(&tool) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => modules_dir.join(alias),
        _ => tool,
    }
}
