//! Where a project's `node_modules` links its tools.

use std::path::{
    Path,
    PathBuf,
};

/// The directory under a project's `node_modules` that holds the links of
/// its tools, which the project runs but never imports. No package is named
/// with a leading dot, so the project's code cannot import a tool.
pub const TOOLS_DIR: &str = ".pnpm-tools";

/// The directory of the direct dependency installed as `alias` under
/// `modules_dir`: its link under [`TOOLS_DIR`] for a tool, or else
/// `modules_dir/<alias>`.
#[must_use]
pub fn installed_dependency_dir(modules_dir: &Path, alias: &str) -> PathBuf {
    let tool = modules_dir.join(TOOLS_DIR).join(alias);
    if tool.exists() { tool } else { modules_dir.join(alias) }
}
