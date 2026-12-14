//! A project-local slot links each runtime child into the global virtual
//! store, or into the project under `frozenStore` or a patch, and each
//! child a tool depends on into the global virtual store. Neither the
//! slot's lockfile record nor its path names that target, so a reused slot
//! can still link such a child where an earlier install placed it.

use super::super::CreateVirtualStoreError;
use crate::{
    VirtualStoreLayout,
    safe_join_modules_dir::safe_join_modules_dir,
};
use pnpm_deps_path::is_runtime_dep_path;
use pnpm_lockfile::{
    PackageKey,
    SnapshotEntry,
};
use std::{
    io,
    path::Path,
};

/// Whether every link in the snapshot's slot to a runtime, or to a child
/// whose slot is in the global virtual store, names the child's slot in
/// `layout`.
pub(super) fn runtime_children_linked(
    snapshot_key: &PackageKey,
    snapshot: &SnapshotEntry,
    layout: &VirtualStoreLayout,
    policy: &super::SnapshotReusePolicy<'_>,
) -> Result<bool, CreateVirtualStoreError> {
    if layout.is_global_slot(snapshot_key) || !policy.link_dependencies {
        return Ok(true);
    }
    let modules_dir = layout.slot_dir(snapshot_key).join("node_modules");
    let optional = snapshot.optional_dependencies.iter().filter(|_| policy.include_optional);
    for (alias, dep_ref) in snapshot.dependencies
        .iter()
        .chain(optional)
        .flatten()
    {
        let Some(child) = dep_ref.resolve(alias) else { continue };
        if policy.skipped.contains(&child) || !may_move(&child, layout) {
            continue;
        }
        let (Ok(link), Ok(target)) = (
            safe_join_modules_dir(&modules_dir, &alias.to_string()),
            safe_join_modules_dir(
                &layout.slot_dir(&child).join("node_modules"),
                &child.name.to_string(),
            ),
        ) else {
            return Ok(false);
        };
        if !links_to(&link, &target)
            .map_err(|error| CreateVirtualStoreError::InspectVirtualStoreSlot {
                path: link.clone(),
                error,
            })?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether a project-local slot's link to `child` can name another slot
/// than an earlier install linked.
fn may_move(child: &PackageKey, layout: &VirtualStoreLayout) -> bool {
    is_runtime_dep_path(&child.to_string()) || layout.is_global_slot(child)
}

/// Whether the link at `link` resolves to `target`. The target need not
/// exist yet: this install may be about to place it.
fn links_to(link: &Path, target: &Path) -> io::Result<bool> {
    let linked = match pnpm_fs::read_symlink_dir(link) {
        Ok(linked) => linked,
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                || pnpm_fs::is_non_link_read_error(&error) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    let linked = match link.parent() {
        Some(parent) => parent.join(&linked),
        None => linked,
    };
    if let (Ok(linked), Ok(target)) = (dunce::canonicalize(&linked), dunce::canonicalize(target)) {
        return Ok(linked == target);
    }
    Ok(pnpm_fs::lexical_normalize(dunce::simplified(&linked)) == pnpm_fs::lexical_normalize(target))
}

#[cfg(test)]
mod tests;
