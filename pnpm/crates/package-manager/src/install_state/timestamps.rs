//! Modification times, and the baseline a recorded validation is compared against.

use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use pnpm_modules_yaml::Clock;
use pnpm_package_manifest::PackageManifest;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
    time::SystemTime,
};

pub(crate) const NANOS_PER_SEC: i64 = 1_000_000_000;

#[derive(Clone, Copy)]
pub(crate) struct FileMtime {
    pub(crate) ns: i64,
    /// The filesystem stored no sub-second component, so the real
    /// modification time lies anywhere in `[ns, ns + 1s)`. True on
    /// second-granularity filesystems (ext4 with 128-byte inodes, HFS+,
    /// some CI runner disks); false wherever mtimes keep sub-second
    /// precision (ext4 256-byte inodes, APFS, NTFS, xfs, and so on).
    pub(crate) whole_second: bool,
}

/// [`FileMtime`] of `path`, `None` when it can't be stat'd.
pub(crate) fn file_mtime(path: &Path) -> Option<FileMtime> {
    let metadata = fs::metadata(path).ok()?;
    file_mtime_from_metadata(&metadata)
}

pub(crate) fn file_mtime_from_metadata(metadata: &fs::Metadata) -> Option<FileMtime> {
    let modified = metadata.modified().ok()?;
    let elapsed = modified.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    Some(FileMtime {
        ns: i64::try_from(elapsed.as_nanos()).unwrap_or(i64::MAX),
        whole_second: elapsed.subsec_nanos() == 0,
    })
}

fn mtime_ns(path: &Path) -> Option<i64> {
    file_mtime(path).map(|mtime| mtime.ns)
}

/// Coarse timestamps may represent any instant within the recorded second.
pub(crate) fn modified_at_or_after(subject: FileMtime, reference_ns: i64) -> bool {
    if subject.whole_second {
        subject.ns.saturating_add(NANOS_PER_SEC) > reference_ns
    } else {
        subject.ns > reference_ns
    }
}

/// The freshness baseline recorded in the workspace state: the latest
/// mtime among the lockfile this install wrote (the wanted
/// `pnpm-lock.yaml`, or the current `<install_state_dir>/lock.yaml` when
/// the wanted one is absent) and the project manifests it validated.
///
/// A filesystem mtime, not the wall clock, so the baseline shares a clock
/// with every file the repeat-install check later compares against it: a
/// wall-vs-mtime clock skew (observed ~2 ms on some CI microVMs, where the
/// wall clock ran ahead of the filesystem's mtime clock) would otherwise
/// let a `now()` baseline sit above the mtime of a manifest/pnpmfile
/// edited moments after the install, hiding the edit and wrongly keeping
/// the fast path. Taking the max over the manifests too means a content
/// check that passed on an already-edited manifest still blesses it, so
/// the next run can take the pure-mtime fast path. `None` when nothing can
/// be stat'd.
pub(crate) fn validation_baseline_ns(
    workspace_root: &Path,
    config: &Config,
    project_manifests: &[(PathBuf, &PackageManifest)],
) -> Option<i64> {
    let lockfile = mtime_ns(&workspace_root.join(config.wanted_lockfile_name()))
        .or_else(|| mtime_ns(&config.install_state_dir.join(Lockfile::CURRENT_FILE_NAME)));
    project_manifests
        .iter()
        .filter_map(|(_, manifest)| mtime_ns(manifest.path()))
        .chain(lockfile)
        .max()
}

/// Probe the same filesystem clock that stamps the files being validated.
/// A wall clock running ahead could hide edits made after validation.
pub(crate) fn filesystem_now_ns_in_modules(parent: &Path) -> Option<i64> {
    filesystem_now_in_modules(parent).map(|mtime| mtime.ns)
}

fn filesystem_now_in_modules(parent: &Path) -> Option<FileMtime> {
    fs::create_dir_all(parent).ok()?;
    let probe = tempfile::tempfile_in(parent).ok()?;
    file_mtime_from_metadata(&probe.metadata().ok()?)
}

/// Cap the validation time at `SOURCE_DATE_EPOCH` without postdating an install.
pub(crate) fn last_validated_timestamp<Sys: Clock>(
    workspace_root: &Path,
    config: &Config,
    project_manifests: &[(PathBuf, &PackageManifest)],
    filesystem_now_ns: Option<i64>,
) -> i64 {
    let baseline = validation_baseline_ns(workspace_root, config, project_manifests)
        .unwrap_or_else(|| pnpm_workspace_state::nanos_since_epoch(Sys::now()));
    let validated = filesystem_now_ns.map_or(baseline, |now| baseline.max(now));
    config.source_date_epoch.map_or(validated, |epoch| {
        validated.min(pnpm_workspace_state::nanos_since_epoch(epoch))
    })
}
