//! Tells the links an install made into a virtual store from the other
//! entries of a modules directory.

use pnpm_config::Config;
use std::path::{
    Path,
    PathBuf,
};

/// The directories an install can have placed slots in, whether or not the
/// global virtual store was on at the time.
pub(crate) fn slot_dirs(config: &Config) -> [&Path; 2] {
    [&config.install_state_dir, &config.global_virtual_store_dir]
}

/// Where the link at `link_name` points, when that is inside one of
/// [`slot_dirs`], so an install made it. The link's own target: a slot's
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

/// Whether `path` is in one of [`slot_dirs`], as written or once both are
/// resolved. They can spell one directory differently, through macOS's `/var`
/// link or a Windows short name. The slot itself can be gone, so `path`
/// resolves by its nearest directory that exists.
fn is_in_slot_dirs(path: &Path, slot_dirs: &[&Path]) -> bool {
    if slot_dirs
        .iter()
        .any(|dir| path.starts_with(pnpm_fs::lexical_normalize(dir)))
    {
        return true;
    }
    let Some(existing) = path
        .ancestors()
        .skip(1)
        .map(dunce::canonicalize)
        .find_map(Result::ok)
    else {
        return false;
    };
    slot_dirs
        .iter()
        .map(dunce::canonicalize)
        .filter_map(Result::ok)
        .any(|dir| existing.starts_with(dir))
}

#[cfg(test)]
mod tests;
