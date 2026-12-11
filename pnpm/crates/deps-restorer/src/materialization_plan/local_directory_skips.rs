use crate::SkippedSnapshots;
use pnpm_lockfile::{
    LockfileEntries,
    LockfileResolution,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
};

/// Skip every snapshot with a `directory` resolution, see
/// [`SkippedSnapshots::add_local_directory`].
pub(super) fn add<Reporter: pnpm_reporter::Reporter>(
    skipped: &mut SkippedSnapshots,
    entries: LockfileEntries<'_>,
    lockfile_dir: &str,
) {
    let LockfileEntries {
        snapshots: Some(snapshots),
        packages: Some(packages),
    } = entries
    else {
        return;
    };
    let mut keys = snapshots
        .keys()
        .filter(|key| {
            !skipped.contains(key)
                && packages
                    .get(&key.without_peer())
                    .is_some_and(|metadata| {
                        matches!(metadata.resolution, LockfileResolution::Directory(_))
                    })
        })
        .collect::<Vec<_>>();
    keys.sort_by_cached_key(ToString::to_string);
    for key in keys {
        Reporter::emit(&LogEvent::Pnpm(PnpmLog {
            level: LogLevel::Info,
            message: format!("Skipping local dependency {} (file: protocol)", key.without_peer()),
            prefix: lockfile_dir.to_owned(),
        }));
        skipped.add_local_directory(key.clone());
    }
}
