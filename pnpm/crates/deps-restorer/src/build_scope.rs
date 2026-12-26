//! Which snapshots the build phase may build, patch, or restore a cached
//! build into.

use crate::{
    UnbuiltBuilds,
    linking::LinkPhaseInputs,
};
use pnpm_lockfile::PackageKey;
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
};

/// The patched package copies this run left as the previous install wrote them.
///
/// A kept copy already carries its patch, and only this record says so. The
/// files cannot, because a hunk can match a file that it was already applied
/// to.
#[derive(Default, Clone, Copy)]
pub enum KeptCopies<'a> {
    /// This run imported every copy.
    #[default]
    None,
    /// The copies of every snapshot this run did not import.
    AllExcept(&'a [PackageKey]),
    /// The patched copies in these directories. The hoisted linker can keep
    /// one copy of a snapshot and import another.
    PatchedDirs(&'a HashSet<PathBuf>),
}

impl KeptCopies<'_> {
    pub(crate) fn contains(self, snapshot_key: &PackageKey, pkg_dir: &Path) -> bool {
        match self {
            KeptCopies::None => false,
            KeptCopies::AllExcept(imported) => !imported.contains(snapshot_key),
            KeptCopies::PatchedDirs(dirs) => dirs.contains(pkg_dir),
        }
    }
}

/// What the build phase may change on disk.
#[derive(Default, Clone, Copy)]
pub struct BuildScope<'a> {
    /// The snapshots this run may build, patch, or restore a cached build
    /// into. A candidate outside it is left as it is on disk and is not
    /// reported as ignored or deferred. `None` considers every candidate.
    pub snapshots: Option<&'a HashSet<PackageKey>>,
    /// The copies the build phase must not patch.
    pub kept_copies: KeptCopies<'a>,
}

impl BuildScope<'_> {
    pub(crate) fn contains(self, snapshot_key: &PackageKey) -> bool {
        self.snapshots.is_none_or(|snapshots| snapshots.contains(snapshot_key))
    }
}

/// Whether `unbuilt` records the snapshot at `dep_path`, under any of the
/// keys [`UnbuiltBuilds`] holds.
pub(crate) fn records_unbuilt(unbuilt: &UnbuiltBuilds, dep_path: &str) -> bool {
    !unbuilt.is_empty()
        && (unbuilt.contains(dep_path)
            || unbuilt.contains(pnpm_deps_path::get_pkg_id_with_patch_hash(dep_path))
            || unbuilt.contains(pnpm_deps_path::remove_suffix(dep_path)))
}

/// The snapshots an isolated install with project-local slots may build:
/// the ones it materialized, and the ones the previous install recorded as
/// not built. A slot the install left in place keeps the build output and
/// patches the previous install gave it, as a present package does under
/// the hoisted linker.
///
/// `None`, which builds every candidate, when every package must reach the
/// build phase ([`crate::PriorHoistedState::present_builds`]), when
/// the caller did not report what it materialized, and for the other
/// linkers: the hoisted linker scopes its build through its package roots,
/// and a global virtual store slot is built unless it holds its package.
pub(crate) fn isolated_build_scope(inputs: &LinkPhaseInputs<'_>) -> Option<HashSet<PackageKey>> {
    if inputs.ctx.is_hoisted()
        || inputs.ctx.linker.layout.enable_global_virtual_store()
        || inputs.prior.present_builds.reach_the_build_phase()
    {
        return None;
    }
    let materialized = inputs.graph.materialized_snapshots?;
    let unbuilt = inputs.prior.unbuilt_builds;
    let recorded_unbuilt = inputs.graph.lockfile.snapshots
        .iter()
        .flatten()
        .filter(|_| !unbuilt.is_empty())
        .map(|(snapshot_key, _)| snapshot_key)
        .filter(|snapshot_key| records_unbuilt(unbuilt, &snapshot_key.to_string()));
    Some(
        materialized
            .iter()
            .chain(recorded_unbuilt)
            .cloned()
            .collect(),
    )
}
