//! Tells the links an install made into a virtual store from the other
//! entries of a modules directory.

use std::path::{
    Path,
    PathBuf,
};

/// Where the link at `link_name` points, when that is inside one of
/// `slot_dirs`, so an install made it. The link's own target: a slot's
/// package directory can itself link elsewhere, such as into a clone cache.
pub(crate) fn installed_link_target(
    modules_dir: &Path,
    link_name: &str,
    slot_dirs: &[&Path],
) -> Option<PathBuf> {
    let link = crate::safe_join_modules_dir(modules_dir, link_name).ok()?;
    let target = pnpm_fs::read_symlink_dir(&link).ok()?;
    let target = pnpm_fs::lexical_normalize(
        &link
            .parent()
            .unwrap_or(modules_dir)
            .join(target),
    );
    is_in_slot_dirs(&target, slot_dirs).then_some(target)
}

/// Whether `path` is in one of `slot_dirs`, as written or, when a link such
/// as macOS's `/var` stands between them, after resolving the slot directory
/// and the directory that holds `path`. The latter can be gone.
fn is_in_slot_dirs(path: &Path, slot_dirs: &[&Path]) -> bool {
    if slot_dirs
        .iter()
        .any(|dir| path.starts_with(pnpm_fs::lexical_normalize(dir)))
    {
        return true;
    }
    let parent = path
        .parent()
        .map(dunce::canonicalize)
        .and_then(Result::ok);
    slot_dirs
        .iter()
        .map(dunce::canonicalize)
        .filter_map(Result::ok)
        .any(|dir| {
            path.starts_with(&dir)
                || parent
                    .as_ref()
                    .is_some_and(|parent| parent.starts_with(&dir))
        })
}
