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
    path::{
        Path,
        PathBuf,
    },
};

/// Make `<modules_dir>/.pnpm-tools`, and the scope directories of the
/// scoped tools of `entries`, real directories, replacing a link at either,
/// so the tool links stay under `modules_dir`.
pub(super) fn prepare_tools_dir(
    modules_dir: &Path,
    entries: &[ResolvedEntry<'_>],
) -> Result<(), SymlinkDirectDependenciesError> {
    let tools: Vec<&str> = entries
        .iter()
        .map(|entry| link_name_alias(&entry.link_name))
        .zip(entries)
        .filter(|(alias, entry)| *alias != entry.link_name)
        .map(|(alias, _)| alias)
        .collect();
    if tools.is_empty() {
        return Ok(());
    }
    let tools_dir = modules_dir.join(TOOLS_DIR);
    let mut scope_dirs: Vec<PathBuf> = tools
        .iter()
        .filter_map(|alias| alias.split_once('/'))
        .map(|(scope, _)| tools_dir.join(scope))
        .collect();
    scope_dirs.sort();
    scope_dirs.dedup();
    for dir in std::iter::once(tools_dir).chain(scope_dirs) {
        replace_non_dir(&dir)
            .and_then(|()| fs::create_dir_all(&dir))
            .map_err(|source| SymlinkDirectDependenciesError::PrepareToolsDir {
                path: dir,
                source,
            })?;
    }
    Ok(())
}

fn replace_non_dir(dir: &Path) -> io::Result<()> {
    // Windows reports a missing directory as an error of the link probe.
    let metadata = match fs::symlink_metadata(dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if pnpm_fs::is_symlink_or_junction(dir)? {
        return pnpm_fs::remove_symlink_dir(dir);
    }
    if metadata.is_dir() { Ok(()) } else { fs::remove_file(dir) }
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
