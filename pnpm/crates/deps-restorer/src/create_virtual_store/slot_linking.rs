use super::{
    CreateVirtualStoreError,
    cache_keys::dir_clone_cacheable,
    cold::ColdCapture,
    removed_aliases_for,
    warm::{
        SlotBuilds,
        snapshot_needs_build_marker,
    },
};
use crate::InstallPackageBySnapshotError;
use pnpm_lockfile::{
    PackageKey,
    PackageMetadata,
    PkgName,
    SnapshotEntry,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    ProgressLog,
    ProgressMessage,
    Reporter,
};
use pnpm_tarball::{
    SharedReportedProgressKeys,
    pending_progress_key,
};
use std::{
    collections::HashMap,
    path::PathBuf,
};

pub(super) struct SlotLink<'a> {
    pub source: crate::SlotImportSource,
    pub(super) snapshot_key: &'a PackageKey,
    pub(super) snapshot: &'a SnapshotEntry,
    pub(super) cas_paths: &'a pnpm_fs::CasPaths,
    pub(super) warm_cache_key: Option<&'a str>,
    /// Whether the directory-clone cache may serve this slot; see
    /// [`dir_clone_cacheable`].
    pub(super) dir_clone_cacheable: bool,
    /// Child aliases dropped since the previous install, threaded into
    /// [`crate::SnapshotDependencyLinks::removed_aliases`] so their
    /// stale symlinks are unlinked during the link pass.
    pub(super) removed_aliases: &'a [PkgName],
}
/// One unique slot directory and every [`SlotLink`] that resolved to
/// it. Under the global virtual store, hash-equal peer variants share
/// a slot path, and `stage_and_swap` in
/// [`fn@crate::import_indexed_dir`] assumes an exclusive owner per
/// directory, so the link pass runs one task per group, with the
/// `removed_aliases` of every member unioned for cleanup.
pub(super) struct SlotDirGroup<'a> {
    representative: &'a SlotLink<'a>,
    /// Kept so each warm variant still emits its own progress line.
    pub(super) duplicates: Vec<&'a SlotLink<'a>>,
    /// `None` until a duplicate contributes an alias the
    /// representative lacks.
    pub(super) merged_removed_aliases: Option<Vec<PkgName>>,
}
impl SlotDirGroup<'_> {
    pub(super) fn removed_aliases(&self) -> &[PkgName] {
        self.merged_removed_aliases.as_deref().unwrap_or(self.representative.removed_aliases)
    }
}
/// Group `slots` by [`crate::VirtualStoreLayout::slot_dir`], preserving
/// first-occurrence order.
pub(super) fn group_slots_by_dir<'a>(
    slots: &'a [SlotLink<'a>],
    layout: &crate::VirtualStoreLayout,
) -> Vec<SlotDirGroup<'a>> {
    if !layout.enable_global_virtual_store() {
        // Project-local slot names embed the peer-suffixed key: every
        // group is a singleton, so skip the path construction.
        return slots
            .iter()
            .map(|slot| SlotDirGroup {
                representative: slot,
                duplicates: Vec::new(),
                merged_removed_aliases: None,
            })
            .collect();
    }
    let mut index_by_dir: HashMap<PathBuf, usize> = HashMap::with_capacity(slots.len());
    let mut groups: Vec<SlotDirGroup<'a>> = Vec::with_capacity(slots.len());
    for slot in slots {
        match index_by_dir.entry(layout.slot_dir(slot.snapshot_key)) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(groups.len());
                groups.push(SlotDirGroup {
                    representative: slot,
                    duplicates: Vec::new(),
                    merged_removed_aliases: None,
                });
            }
            std::collections::hash_map::Entry::Occupied(entry) => {
                merge_into_slot_group(&mut groups[*entry.get()], slot);
            }
        }
    }
    groups
}
/// Every slot sharing a directory has to have its removed aliases unlinked,
/// so the group carries their union.
pub(super) fn merge_into_slot_group<'a>(group: &mut SlotDirGroup<'a>, slot: &'a SlotLink<'a>) {
    group.duplicates.push(slot);
    if slot.removed_aliases.is_empty() {
        return;
    }
    let merged = group.merged_removed_aliases.get_or_insert_with(|| {
        group.representative.removed_aliases.to_vec()
    });
    for alias in slot.removed_aliases {
        if !merged.contains(alias) {
            merged.push(alias.clone());
        }
    }
}
/// Build [`SlotLink`]s for one batch of cold captures and run the
/// parallel link pass over them. `template` carries the pass-invariant
/// fields; its `slots` are ignored.
pub(super) fn link_cold_chunk<Reporter: self::Reporter>(
    chunk: &[ColdCapture<'_>],
    packages: &HashMap<PackageKey, PackageMetadata>,
    slot_builds: Option<SlotBuilds<'_>>,
    removed_aliases_by_key: &HashMap<PackageKey, Vec<PkgName>>,
    template: &LinkSlotsParallel<'_>,
) -> Result<(), CreateVirtualStoreError> {
    if chunk.is_empty() {
        return Ok(());
    }
    let cold_slots: Vec<SlotLink<'_>> = chunk
        .iter()
        .map(|capture| {
            let needs_build =
                snapshot_needs_build_marker(capture.snapshot_key, capture.requires_build);
            SlotLink {
                source: crate::SlotImportSource {
                    is_mutable: capture.installed.source_is_mutable,
                    source_exists: capture.installed.source_exists,
                    force: capture.force_import,
                    awaits_build: slot_builds.is_some_and(|builds| {
                        builds.places(capture.snapshot_key, capture.requires_build)
                    }),
                    needs_build,
                },
                snapshot_key: capture.snapshot_key,
                snapshot: capture.snapshot,
                cas_paths: &capture.installed.cas_paths,
                warm_cache_key: None,

                dir_clone_cacheable: dir_clone_cacheable(
                    packages,
                    capture.snapshot_key,
                    needs_build,
                    capture.installed.source_is_mutable,
                    capture.force_import,
                ),
                removed_aliases: removed_aliases_for(removed_aliases_by_key, capture.snapshot_key),
            }
        })
        .collect();
    link_slots_parallel::<Reporter>(LinkSlotsParallel { slots: &cold_slots, ..*template })
}
#[derive(Clone, Copy)]
pub(super) struct LinkSlotsParallel<'a> {
    pub(super) allow_build_policy: &'a crate::AllowBuildPolicy,
    pub import: crate::PackageImportOptions<'a>,
    pub link: crate::VirtualStoreLinkOptions<'a>,
    pub(super) batch: &'static str,
    pub(super) slots: &'a [SlotLink<'a>],
    pub(super) progress_reported: &'a SharedReportedProgressKeys,
    #[cfg(test)]
    pub(super) link_concurrency_probe:
        Option<&'a crate::create_virtual_dir_by_snapshot::tests::LinkConcurrencyProbe>,
}
pub(super) fn link_slots_parallel<Reporter: self::Reporter>(
    opts: LinkSlotsParallel<'_>,
) -> Result<(), CreateVirtualStoreError> {
    use rayon::prelude::*;

    let phase_start = std::time::Instant::now();
    let groups = group_slots_by_dir(opts.slots, opts.link.layout);
    let link_work =
        || groups.par_iter().try_for_each(|group| link_slot_group::<Reporter>(group, &opts));
    crate::block_in_place_if_multi_thread(|| crate::link_pool::in_link_pool(link_work))?;
    tracing::info!(
        target: "pnpm::install::phase",
        phase = "link_slots",
        batch = opts.batch,
        slots = opts.slots.len(),
        unique_dirs = groups.len(),
        elapsed_ms = u64::try_from(phase_start.elapsed().as_millis()).unwrap_or(u64::MAX),
        "phase complete",
    );

    Ok(())
}
pub(super) fn link_slot_group<Reporter: self::Reporter>(
    group: &SlotDirGroup<'_>,
    opts: &LinkSlotsParallel<'_>,
) -> Result<(), CreateVirtualStoreError> {
    let slot = group.representative;
    let package_id = slot.snapshot_key.pkg_id();
    emit_group_warm_progress::<Reporter>(group, opts.import.requester, opts.progress_reported);

    let source = import_source(slot, opts)?;

    let slot_dir = crate::CreateVirtualDirBySnapshot {
        dependencies: crate::SnapshotDependencyLinks {
            package_key: slot.snapshot_key,
            snapshot: slot.snapshot,
            skipped: opts.link.skipped,
            include_optional: opts.link.include_optional,
            removed_aliases: group.removed_aliases(),
            symlink: opts.link.symlink,
        },
        import: opts.import,
        source,
        layout: opts.link.layout,
        cas_paths: slot.cas_paths,

        package_id: &package_id,

        dir_clone_cache: if slot.dir_clone_cacheable { opts.link.dir_clone_cache } else { None },
        #[cfg(test)]
        link_concurrency_probe: opts.link_concurrency_probe,
    };
    match placed_children(slot, opts.link.layout, opts.link.placed_slots) {
        Some(placed) => slot_dir.run_on_placed::<Reporter>(placed),
        None => slot_dir.run::<Reporter>(),
    }
    .map_err(|error| {
        CreateVirtualStoreError::InstallPackageBySnapshot(
            InstallPackageBySnapshotError::CreateVirtualDir(error),
        )
    })
}
/// The children of a slot this install already finished. `None` for a slot
/// whose package has to be imported again, privately for a build, or into the
/// global virtual store.
pub(super) fn placed_children<'a>(
    slot: &SlotLink<'_>,
    layout: &crate::VirtualStoreLayout,
    placed_slots: Option<&'a crate::PlacedSlots>,
) -> Option<&'a crate::SlotChildren> {
    let source = slot.source;
    if source.force || source.is_mutable || source.needs_build || source.awaits_build {
        return None;
    }
    if layout.is_global_slot(slot.snapshot_key) {
        return None;
    }
    placed_slots?.get(slot.snapshot_key)
}

/// The slot's import source, with the files of a build that is not approved
/// shared through the configured import method.
///
/// A local directory imported into its global virtual store slot shares its
/// files as well, so the next install can tell an unchanged slot from its hard
/// links and leave it in place. No build writes them: a build of such a slot
/// runs on a staged copy
/// ([`crate::VirtualStoreLayout::staging_package_dir`]).
fn import_source(
    slot: &SlotLink<'_>,
    opts: &LinkSlotsParallel<'_>,
) -> Result<crate::SlotImportSource, CreateVirtualStoreError> {
    let mut source = slot.source;
    if source.is_mutable && !source.awaits_build && opts.link.layout.enable_global_virtual_store() {
        source.needs_build = false;
        return Ok(source);
    }
    if !source.needs_build
        || source.is_mutable
        || opts.link.layout.enable_global_virtual_store()
        || crate::snapshot_has_patch(slot.snapshot_key)
        || opts.allow_build_policy
            .check(&slot.snapshot_key.without_peer().to_string())
            .unwrap_or(false)
    {
        return Ok(source);
    }
    source.needs_build = false;
    crate::shared_slot_files::mark_for_import(
        opts.link.layout,
        slot.snapshot_key,
        opts.import.method_for(source.is_mutable, source.needs_build),
    )
    .map_err(|error| {
        CreateVirtualStoreError::InstallPackageBySnapshot(
            InstallPackageBySnapshotError::CreateVirtualDir(
                crate::CreateVirtualDirError::CreateSlotDir {
                    dir: opts.link.layout.slot_dir(slot.snapshot_key),
                    error,
                },
            ),
        )
    })?;
    Ok(source)
}
pub(super) fn emit_group_warm_progress<Reporter: self::Reporter>(
    group: &SlotDirGroup<'_>,
    requester: &str,
    progress_reported: &SharedReportedProgressKeys,
) {
    let reported = std::iter::once(group.representative).chain(group.duplicates.iter().copied());
    for slot in reported {
        if let Some(cache_key) = slot.warm_cache_key {
            emit_warm_snapshot_progress::<Reporter>(
                &slot.snapshot_key.pkg_id(),
                requester,
                warm_progress_already_reported(progress_reported, cache_key),
            );
        }
    }
}
/// Whether a warm snapshot's store status was already reported.
///
/// A key a resolution observer marked pending is claimed atomically, so
/// peer variants linked by parallel groups report it once and the
/// observer's deferred report skips it. Other keys are only checked:
/// ordinary installs report each warm snapshot.
pub(super) fn warm_progress_already_reported(
    progress_reported: &SharedReportedProgressKeys,
    cache_key: &str,
) -> bool {
    if progress_reported.contains(&pending_progress_key(cache_key)) {
        !progress_reported.insert(cache_key.to_string())
    } else {
        progress_reported.contains(cache_key)
    }
}
pub(super) fn emit_warm_snapshot_progress<Reporter: self::Reporter>(
    package_id: &str,
    requester: &str,
    progress_reported: bool,
) {
    Reporter::emit(&LogEvent::Progress(ProgressLog {
        level: LogLevel::Debug,
        message: ProgressMessage::Resolved {
            package_id: package_id.to_owned(),
            requester: requester.to_owned(),
        },
    }));
    if !progress_reported {
        Reporter::emit(&LogEvent::Progress(ProgressLog {
            level: LogLevel::Debug,
            message: ProgressMessage::FoundInStore {
                package_id: package_id.to_owned(),
                requester: requester.to_owned(),
            },
        }));
    }
}
