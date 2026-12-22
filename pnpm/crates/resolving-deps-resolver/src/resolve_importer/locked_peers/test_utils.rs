use super::{
    all_peer_versions,
    hashed_suffix,
    retained_peer_versions,
};
use pnpm_lockfile::PkgName;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};

pub(in crate::resolve_importer) fn importer_locked_peer_versions(
    wanted_lockfile: Option<&pnpm_lockfile::Lockfile>,
    importer_id: &str,
    is_retained: impl Fn(&PkgName) -> bool,
) -> HashMap<String, HashSet<String>> {
    let Some(lockfile) = wanted_lockfile else {
        return HashMap::default();
    };
    let Some(importer) = lockfile.importers.get(importer_id) else {
        return all_locked_peer_versions(lockfile);
    };
    retained_peer_versions(
        lockfile,
        importer,
        |name, version| if is_retained(name) { version.resolved_key(name) } else { None },
        &hashed_suffix::ProviderContexts::default(),
    )
}

/// Every peer version the lockfile pins anywhere, for an importer it does not
/// list.
pub(in crate::resolve_importer) fn all_locked_peer_versions(
    lockfile: &pnpm_lockfile::Lockfile,
) -> HashMap<String, HashSet<String>> {
    all_peer_versions(lockfile, &hashed_suffix::ProviderContexts::default())
}

impl Default for hashed_suffix::ProviderContexts {
    fn default() -> Self {
        Self::legacy()
    }
}
