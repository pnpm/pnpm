//! The distributions of the environments of Python tools, which an
//! install puts in those environments and nowhere under `node_modules`.

use super::SkippedSnapshots;
use pnpm_lockfile::{
    PackageKey,
    Prefix,
    ProjectSnapshot,
    SnapshotEntry,
};
use std::collections::HashMap;

/// Skip every `pypi:` snapshot that is no tool: a tool's snapshot lists
/// them, and the fetch of the tool installs them.
///
/// The skips are recorded with the installability ones, so that a later
/// install finds them in `.modules.yaml` and does not look for their
/// directories.
pub(crate) fn skip(
    skipped: &mut SkippedSnapshots,
    importers: &HashMap<String, ProjectSnapshot>,
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
) {
    let mut distributions = snapshots
        .keys()
        .filter(|key| key.suffix.prefix() == Prefix::Pypi)
        .peekable();
    if distributions.peek().is_none() {
        return;
    }
    let tools = pnpm_pypi_tool::tool_keys(importers);
    for key in distributions.filter(|key| !tools.contains(*key)) {
        skipped.insert_installability(key.clone());
    }
}
