//! Decide which snapshots this install must materialize, pairing each
//! with the store-index cache key [`super::CasPrefetch::start`]
//! derived for it.

mod children;
mod runtime_children;
use super::{
    CreateVirtualStoreError,
    SnapshotCacheKey,
    SnapshotWithCacheKey,
    cache_keys::{
        integrity_equal,
        snapshot_deps_equal,
    },
};
use crate::{
    SkippedSnapshots,
    VirtualStoreLayout,
};
use children::{
    EntryKind,
    optional_children_match,
    probe_slot_entry,
    regular_children_match,
};
use pnpm_lockfile::{
    DirectoryResolution,
    LockfileEntries,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    SnapshotEntry,
};
use pnpm_reporter::{
    BrokenModulesLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// `'a` is the lifetime of the lockfile maps the resulting
/// [`SnapshotPlan`] borrows from; `'b` covers the inputs the plan pass
/// only reads while running.
pub(super) struct SnapshotPlanInputs<'a, 'b> {
    pub policy: SnapshotReusePolicy<'b>,
    pub snapshots: &'a HashMap<PackageKey, SnapshotEntry>,
    pub packages: &'a HashMap<PackageKey, PackageMetadata>,
    /// What the previous install materialized. Empty on a first
    /// install; when present, a snapshot whose wiring and integrity are
    /// unchanged *and* whose slot is still on disk is left alone.
    pub current_entries: LockfileEntries<'b>,
    pub layout: &'b VirtualStoreLayout,
    /// One derivation `Result` per lockfile snapshot, taken by the
    /// entry that keeps it. See [`super::CasPrefetch::start`], which
    /// guarantees the every-snapshot coverage.
    pub cache_keys: &'b mut HashMap<PackageKey, Result<SnapshotCacheKey, CreateVirtualStoreError>>,
}

/// The snapshots to install and the ones deliberately left alone.
pub(super) struct SnapshotPlan<'a> {
    /// Snapshots this install materializes.
    pub survivors: Vec<SnapshotWithCacheKey<'a>>,
    /// Snapshots the current-lockfile check or the global-virtual-store
    /// existence probe skipped. They contribute no link work, but their
    /// store-index rows still feed the build phase's `is_built` gate,
    /// so a warm reinstall does not re-run approved build scripts.
    pub skipped_entries: Vec<SnapshotWithCacheKey<'a>>,
    pub slot_replacements: super::slot_replacements::SlotReplacements,
    pub has_git_hosted_survivor: bool,
}

impl SnapshotPlan<'_> {
    pub(super) fn materialized_keys(&self) -> Vec<PackageKey> {
        self.survivors
            .iter()
            .map(|(snapshot_key, _, _)| (*snapshot_key).clone())
            .collect()
    }
}

/// Partition the lockfile's snapshots into what this install must do
/// and what it may leave alone.
///
/// Validation is deliberately asymmetric: survivors keep the strict
/// cache-key derivation `Result`, because the install will actually
/// fetch and link them, so a malformed resolution must fail before the
/// warm batch starts rather than several seconds into it. Skipped
/// snapshots get a lenient pass; they are not being installed, and
/// swallowing a per-snapshot error there costs only a prefetch row.
pub(super) fn plan_snapshots<'a, Reporter: self::Reporter>(
    inputs: SnapshotPlanInputs<'a, '_>,
) -> Result<SnapshotPlan<'a>, CreateVirtualStoreError> {
    let mut probe = WarmSlotProbe::of(&inputs);
    let SnapshotPlanInputs { snapshots, cache_keys, .. } = inputs;
    let (survivors, has_git_hosted_survivor) =
        survivors::<Reporter>(snapshots, &mut probe, cache_keys)?;
    let skipped_entries = skipped_entries(snapshots, &survivors, probe.policy.skipped, cache_keys);
    Ok(SnapshotPlan {
        survivors,
        skipped_entries,
        slot_replacements: probe.slot_replacements,
        has_git_hosted_survivor,
    })
}

/// The snapshots this install materializes, and whether any of them is
/// git-hosted.
fn survivors<'a, Reporter: self::Reporter>(
    snapshots: &'a HashMap<PackageKey, SnapshotEntry>,
    probe: &mut WarmSlotProbe<'a, '_>,
    cache_keys: &mut HashMap<PackageKey, Result<SnapshotCacheKey, CreateVirtualStoreError>>,
) -> Result<(Vec<SnapshotWithCacheKey<'a>>, bool), CreateVirtualStoreError> {
    let skipped = probe.policy.skipped;
    let mut has_git_hosted_survivor = false;
    let entries = snapshots
        .iter()
        // Reason 1: installability skip. Drop entirely.
        .filter(|(snapshot_key, _)| !skipped.contains(snapshot_key))
        // Reason 2: warm-slot skip. Drop survivors that already match
        // the previous install, or whose content-addressed global-
        // virtual-store slot already exists. This is a fallible fold
        // because a warm-slot lstat error must abort the install rather
        // than quietly converting the slot into a rebuild on every run.
        .try_fold(Vec::new(), |mut entries, (snapshot_key, snapshot)| {
            if !warm_slot_is_current::<Reporter>(probe, snapshot_key, snapshot, cache_keys)? {
                let cache_key = cache_keys
                    .remove(snapshot_key)
                    .expect("CasPrefetch::start derived a cache key for every lockfile snapshot")?;
                has_git_hosted_survivor |= cache_key.is_git_hosted;
                entries.push((snapshot_key, snapshot, cache_key.value));
            }
            Ok::<_, CreateVirtualStoreError>(entries)
        })?;
    Ok((entries, has_git_hosted_survivor))
}

/// The snapshots the warm-slot probe left alone, with the lenient
/// cache-key pass. Installability-skipped snapshots are excluded: they
/// were never installed, so there is no store-index row to keep warm
/// for the build-cache lookup.
fn skipped_entries<'a>(
    snapshots: &'a HashMap<PackageKey, SnapshotEntry>,
    survivors: &[SnapshotWithCacheKey<'_>],
    skipped: &SkippedSnapshots,
    cache_keys: &mut HashMap<PackageKey, Result<SnapshotCacheKey, CreateVirtualStoreError>>,
) -> Vec<SnapshotWithCacheKey<'a>> {
    // A parallel `Vec` rather than a filter later: the partition's
    // manifest and side-effects loop has to see the full snapshot set,
    // not just survivors.
    let survivor_keys: HashSet<&PackageKey> = survivors
        .iter()
        .map(|(key, _, _)| *key)
        .collect();
    snapshots
        .iter()
        .filter(|(snapshot_key, _)| !survivor_keys.contains(snapshot_key))
        .filter(|(snapshot_key, _)| !skipped.contains(snapshot_key))
        .map(|(snapshot_key, snapshot)| {
            let cache_key = cache_keys
                .remove(snapshot_key)
                .and_then(Result::ok)
                .and_then(|cache_key| cache_key.value);
            (snapshot_key, snapshot, cache_key)
        })
        .collect()
}

/// The lockfile-independent inputs of the warm-slot probe: everything
/// [`plan_snapshots`] reads to decide whether a snapshot's virtual-store
/// slot may be left alone.
struct WarmSlotProbe<'a, 'b> {
    slot_replacements: super::slot_replacements::SlotReplacements,
    pub policy: SnapshotReusePolicy<'b>,
    packages: &'a HashMap<PackageKey, PackageMetadata>,
    current_entries: LockfileEntries<'b>,
    layout: &'b VirtualStoreLayout,
}

impl<'a, 'b> WarmSlotProbe<'a, 'b> {
    fn of(inputs: &SnapshotPlanInputs<'a, 'b>) -> Self {
        WarmSlotProbe {
            slot_replacements: super::slot_replacements::SlotReplacements::default(),
            policy: inputs.policy,
            packages: inputs.packages,
            current_entries: inputs.current_entries,
            layout: inputs.layout,
        }
    }
}

/// Whether the snapshot's virtual-store slot already holds what this
/// install would materialize, so the install may skip it.
fn warm_slot_is_current<Reporter: self::Reporter>(
    probe: &mut WarmSlotProbe<'_, '_>,
    snapshot_key: &PackageKey,
    snapshot: &SnapshotEntry,
    cache_keys: &HashMap<PackageKey, Result<SnapshotCacheKey, CreateVirtualStoreError>>,
) -> Result<bool, CreateVirtualStoreError> {
    let resolution = probe.packages
        .get(&snapshot_key.without_peer())
        .map(|package| &package.resolution);
    if probe.policy.is_hoisted {
        // The hoisted walker keeps the installed copy, so there is
        // nothing to fetch.
        return Ok(probe.policy.rebuild_lacks_directory_source(resolution));
    }
    if !probe.layout.is_global_slot(snapshot_key)
        && schedule_local_replacement(probe, snapshot_key, resolution, cache_keys)?
    {
        return Ok(false);
    }
    if repairs_unpatched_slot(probe, snapshot_key)? {
        return Ok(false);
    }
    if let Some(LockfileResolution::Directory(directory)) = resolution
        && probe.policy.reimports_directory(snapshot_key, directory)
    {
        return Ok(false);
    }
    let current_entry_unchanged = current_entry_unchanged(probe, snapshot_key, snapshot);
    // A global-virtual-store slot path is content-addressed: the graph
    // hash covers the snapshot's wiring, integrity, and engine, so an
    // existing slot is current even when no current lockfile survives,
    // a wiped `node_modules` takes `<install_state_dir>/lock.yaml` with
    // it, and without this probe such a restore re-links every slot the
    // store already holds (pnpm/pnpm#14510). Mirrors the GVS fast path
    // in pnpm's `lockfileToDepGraph`.
    let gvs_slot_is_authoritative =
        probe.layout.is_global_slot(snapshot_key) && !probe.policy.force;
    if !current_entry_unchanged && !gvs_slot_is_authoritative
        || !runtime_children::runtime_children_linked(
            snapshot_key,
            snapshot,
            probe.layout,
            &probe.policy,
        )?
    {
        return Ok(false);
    }
    slot_contents_complete::<Reporter>(probe, snapshot_key, snapshot, current_entry_unchanged)
}

/// Whether an interrupted install left the project-local slot without its
/// patch and this run may import it again.
fn repairs_unpatched_slot(
    probe: &WarmSlotProbe<'_, '_>,
    snapshot_key: &PackageKey,
) -> Result<bool, CreateVirtualStoreError> {
    let layout = probe.layout;
    if layout.is_global_slot(snapshot_key)
        || !crate::snapshot_has_patch(snapshot_key)
        || !probe.policy.may_replace_unpatched_slot(snapshot_key)
    {
        return Ok(false);
    }
    crate::slot_marker::SlotMarker::Unpatched
        .is_set(layout, snapshot_key)
        .map_err(|error| CreateVirtualStoreError::InspectVirtualStoreSlot {
            path: layout.slot_dir(snapshot_key),
            error,
        })
}

fn schedule_local_replacement(
    probe: &mut WarmSlotProbe<'_, '_>,
    snapshot_key: &PackageKey,
    resolution: Option<&LockfileResolution>,
    cache_keys: &HashMap<PackageKey, Result<SnapshotCacheKey, CreateVirtualStoreError>>,
) -> Result<bool, CreateVirtualStoreError> {
    match resolution {
        Some(resolution)
            if probe.policy.rebuild.is_some_and(|rebuild| {
                rebuild.selects_git_package(snapshot_key, resolution)
            }) =>
        {
            Ok(probe.slot_replacements.schedule_git_if_needed(
                probe.layout,
                snapshot_key,
                probe.policy.allow_build_policy,
            ))
        }
        Some(LockfileResolution::Variations(_)) => probe.slot_replacements
            .schedule_runtime_if_stale(probe.layout, snapshot_key, cache_keys.get(snapshot_key)),
        _ => Ok(false),
    }
}

/// Whether the current lockfile records this snapshot with the same
/// wiring and integrity the install is about to write.
fn current_entry_unchanged(
    probe: &WarmSlotProbe<'_, '_>,
    snapshot_key: &PackageKey,
    snapshot: &SnapshotEntry,
) -> bool {
    !probe.policy.force
        && probe.current_entries.snapshots
            .and_then(|current_snapshots| current_snapshots.get(snapshot_key))
            .is_some_and(|current_snapshot| {
                snapshot_deps_equal(current_snapshot, snapshot)
                    && integrity_equal(
                        probe.current_entries.packages.and_then(|packages| {
                            packages.get(&snapshot_key.without_peer())
                        }),
                        probe.packages.get(&snapshot_key.without_peer()),
                    )
            })
}

/// Whether the slot's package directory carries the importer's completion
/// marker.
///
/// Only `package.json` proves a finished import here. The importer places
/// the marker last, but which file the marker is depends on the package's
/// own file map: `package.json` when it ships one, otherwise the first
/// alternate manifest. This probe runs before the link phase and has no
/// file map, so accepting any manifest would let a package that ships both
/// `package.json` and an alternate manifest pass on the alternate alone
/// after an interrupted import, and every later install would reuse the
/// torn slot. Without `package.json` the probe reports "not proven" and
/// the link phase decides: `import_into_shared_dir` checks the real marker
/// through `all_files_match`, leaves a finished alternate-format slot in
/// place, and repairs one that was interrupted.
fn slot_manifest_present(dir: &std::path::Path) -> Result<bool, CreateVirtualStoreError> {
    probe_slot_entry(&dir.join("package.json"), EntryKind::File)
}

/// Whether the slot on disk holds a finished import of the snapshot,
/// child links included.
///
/// The slot probe goes through [`VirtualStoreLayout::slot_dir`] because
/// under GVS the slot lives at `<global_virtual_store_dir>/...`, and
/// probing `<virtual_store_dir>/<flat-name>` would find nothing and
/// report every warm slot as broken. See pnpm/pacquet#442 for why the
/// current-lockfile skip keeps its store-index rows.
fn slot_contents_complete<Reporter: self::Reporter>(
    probe: &WarmSlotProbe<'_, '_>,
    snapshot_key: &PackageKey,
    snapshot: &SnapshotEntry,
    current_entry_unchanged: bool,
) -> Result<bool, CreateVirtualStoreError> {
    let dir = probe.layout
        .slot_dir(snapshot_key)
        .join("node_modules")
        .join(snapshot_key.name.to_string());
    if !probe_slot_entry(&dir, EntryKind::Dir)? {
        // Only a slot the current lockfile vouches for is "broken" when
        // missing; a mere GVS-existence miss is a fresh materialization.
        if current_entry_unchanged {
            Reporter::emit(&LogEvent::BrokenModules(BrokenModulesLog {
                level: LogLevel::Debug,
                missing: dir.to_string_lossy().into_owned(),
            }));
        }
        return Ok(false);
    }
    // A current-lockfile record is only written by a completed install,
    // so it vouches for a slot only this project writes. A global
    // virtual-store slot is shared: another project's install may have
    // re-created it after the record was written and been interrupted
    // halfway (pnpm/pnpm#16642).
    let record_vouches_for_slot =
        current_entry_unchanged && !probe.layout.is_global_slot(snapshot_key);
    // The importer populates shared GVS slots in place, so an existing
    // directory may be an import another install is still filling or
    // died halfway through (see `import_into_shared_dir`). Without a
    // record vouching for the slot, require the importer's own
    // completion invariant: pnpm's `pkgExistsAtTargetDir` probes the
    // package manifest, which the import places last.
    if !record_vouches_for_slot && !slot_manifest_present(&dir)? {
        return Ok(false);
    }
    if !optional_children_match(
        snapshot_key,
        snapshot,
        probe.layout,
        probe.policy.skipped,
        probe.policy.link_dependencies,
        probe.policy.include_optional,
    )? {
        return Ok(false);
    }
    // The completion marker only covers the file import: the slot's
    // child symlinks are written concurrently with it (`rayon::join` in
    // `CreateVirtualDirBySnapshot::run`), so a crash can leave a
    // marker-complete slot with links missing. Without a record vouching
    // for the slot, probe every child the symlink layout would have
    // created.
    if record_vouches_for_slot {
        return Ok(true);
    }
    regular_children_match(
        snapshot_key,
        snapshot,
        probe.layout,
        probe.policy.skipped,
        probe.policy.link_dependencies,
    )
}

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the install switches that decide whether a snapshot slot is reused"
)]
pub(crate) struct SnapshotReusePolicy<'b> {
    /// Snapshots the installability pass ruled out on this host.
    pub skipped: &'b SkippedSnapshots,
    pub allow_build_policy: &'b crate::AllowBuildPolicy,
    pub link_dependencies: bool,
    /// Disable both the current-lockfile reuse check and the global-store
    /// existence probe to re-materialize every slot.
    pub force: bool,
    pub is_hoisted: bool,
    pub include_optional: bool,
    /// Forced-rebuild selection. Unselected directory dependencies keep their
    /// existing slot rather than being re-imported without running their build.
    pub rebuild: Option<&'b crate::RebuildOptions>,
    /// See [`crate::InstallContext::workspace_root`].
    pub workspace_root: &'b Path,
}

impl SnapshotReusePolicy<'_> {
    /// Whether the directory dependency at `snapshot_key` is re-imported
    /// from its source: always on an install, and as
    /// [`crate::RebuildOptions::reimports_directory`] decides on a rebuild.
    fn reimports_directory(
        &self,
        snapshot_key: &PackageKey,
        directory: &DirectoryResolution,
    ) -> bool {
        self.rebuild.is_none_or(|rebuild| {
            rebuild.reimports_directory(snapshot_key, &self.directory_source(directory))
        })
    }

    /// Whether a slot still waiting for its patch is imported again. A
    /// rebuild does that only for a package whose scripts it also runs, and
    /// never over files the user edited. The slot stays marked otherwise.
    fn may_replace_unpatched_slot(&self, snapshot_key: &PackageKey) -> bool {
        self.rebuild.is_none_or(|rebuild| {
            !rebuild.rebuilds_edited_files() && rebuild.selects_snapshot(snapshot_key)
        })
    }

    /// Whether this is a rebuild of a directory dependency whose source
    /// directory is gone.
    fn rebuild_lacks_directory_source(&self, resolution: Option<&LockfileResolution>) -> bool {
        self.rebuild.is_some()
            && matches!(
                resolution,
                Some(LockfileResolution::Directory(directory))
                    if crate::build_modules::directory_source_is_gone(&self.directory_source(directory)),
            )
    }

    fn directory_source(&self, directory: &DirectoryResolution) -> PathBuf {
        directory.source_dir(self.workspace_root)
    }
}
