//! The directory under an importer's `node_modules` that holds its tool
//! links.

use super::{
    SymlinkDirectDependenciesError,
    TOOLS_DIR,
    resolve::ResolvedEntry,
};
use pnpm_lockfile::{
    PkgName,
    ProjectSnapshot,
};
use pnpm_package_manifest::DependencyGroup;
use std::{
    fs,
    io,
    path::Path,
};

/// Make `<modules_dir>/.pnpm-tools` a real directory when any of `entries`
/// is linked in it, replacing a link there, so the tool links stay under
/// `modules_dir`.
pub(super) fn prepare_tools_dir(
    modules_dir: &Path,
    entries: &[ResolvedEntry<'_>],
) -> Result<(), SymlinkDirectDependenciesError> {
    if !entries
        .iter()
        .any(|entry| entry.link_name != link_name_alias(&entry.link_name))
    {
        return Ok(());
    }
    let dir = modules_dir.join(TOOLS_DIR);
    replace_non_dir(&dir)
        .and_then(|()| fs::create_dir_all(&dir))
        .map_err(|source| SymlinkDirectDependenciesError::PrepareToolsDir { path: dir, source })
}

fn replace_non_dir(dir: &Path) -> io::Result<()> {
    if pnpm_fs::is_symlink_or_junction(dir)? {
        return pnpm_fs::remove_symlink_dir(dir);
    }
    match fs::symlink_metadata(dir) {
        Ok(metadata) if !metadata.is_dir() => fs::remove_file(dir),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// The alias behind `link_name`, a name [`direct_dep_link_name`] gives. The
/// hoisted linker places a tool at its alias, as it places every other
/// dependency.
#[must_use]
pub fn link_name_alias(link_name: &str) -> &str {
    link_name
        .strip_prefix(TOOLS_DIR)
        .and_then(|alias| alias.strip_prefix('/'))
        .unwrap_or(link_name)
}

/// Where the direct dependency `name`, the entry `spec` of `snapshot`'s
/// `group`, is linked, relative to the importer's `node_modules`: the
/// alias, or the alias under [`TOOLS_DIR`] for a tool.
#[must_use]
pub fn direct_dep_link_name(
    snapshot: &ProjectSnapshot,
    group: DependencyGroup,
    name: &PkgName,
    spec: &pnpm_lockfile::ResolvedDependencySpec,
) -> String {
    if snapshot.is_tool(group, name, spec) {
        format!("{TOOLS_DIR}/{name}")
    } else {
        name.to_string()
    }
}
