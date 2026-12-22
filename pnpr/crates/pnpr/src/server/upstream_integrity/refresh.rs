use super::{
    super::AppState,
    candidates::packument_tarball_filename,
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use serde_json::Value;
use std::collections::HashSet;

enum BlobEviction {
    Package,
    Files(HashSet<String>),
}

pub(in crate::server) struct RefreshedPackument {
    pub(in crate::server) bytes: Vec<u8>,
    pub(in crate::server) needs_backfill: bool,
}

pub(in crate::server) enum RefreshOutcome {
    Stored(RefreshedPackument),
    SupersededByPurge,
    MissingSupersedingStored,
}

struct Reconciliation {
    packument: RefreshedPackument,
    eviction: BlobEviction,
}

struct ReconciledVersions {
    removed: HashSet<String>,
    changed: bool,
}

pub(in crate::server) async fn refresh_cached_packument(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
    bytes: Vec<u8>,
    fetch_seq: u64,
) -> Result<RefreshOutcome, RegistryError> {
    let _guard =
        super::super::upstream_packuments::lock_upstream_package(state, namespace, name).await;
    if let Some(outcome) = check_superseded_refresh(state, namespace, name, fetch_seq).await? {
        return Ok(outcome);
    }
    let previous = read_previous_for_reconcile(state, namespace, name).await?;
    let package = name.clone();
    let Reconciliation { packument, eviction } =
        state.inner.packuments.workers.run(move || reconcile(previous.as_deref(), bytes, &package))
            .await??;
    let _rewrite =
        crate::server::upstream_packuments::invalidate_upstream_package(state, namespace, name);
    evict_stale_upstream_blobs(state, namespace, name, eviction).await?;
    state.inner.storage.write_upstream_document(namespace, name, &packument.bytes).await?;
    state.inner.proxy.packument_writes.commit_stored(namespace.to_owned(), name, fetch_seq);
    Ok(RefreshOutcome::Stored(packument))
}

async fn check_superseded_refresh(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
    fetch_seq: u64,
) -> Result<Option<RefreshOutcome>, RegistryError> {
    match state.inner.proxy.packument_writes.check(namespace.to_owned(), name, fetch_seq) {
        crate::server::upstream_packuments::WriteVerdict::SupersededByPurge => {
            Ok(Some(RefreshOutcome::SupersededByPurge))
        }
        crate::server::upstream_packuments::WriteVerdict::SupersededByStored => {
            let previous = state.inner.storage.read_upstream_document_any(namespace, name).await?;
            Ok(Some(match previous {
                Some(bytes) => {
                    RefreshOutcome::Stored(RefreshedPackument { bytes, needs_backfill: false })
                }
                None => RefreshOutcome::MissingSupersedingStored,
            }))
        }
        crate::server::upstream_packuments::WriteVerdict::Proceed => Ok(None),
    }
}

async fn read_previous_for_reconcile(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
) -> Result<Option<Vec<u8>>, RegistryError> {
    if state.inner.proxy.packument_writes.is_purged(namespace.to_owned(), name)
        || state.inner.storage.is_upstream_package_purged(namespace, name).await?
    {
        return Ok(None);
    }
    state.inner.storage.read_upstream_document_any(namespace, name).await
}

async fn evict_stale_upstream_blobs(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
    eviction: BlobEviction,
) -> Result<(), RegistryError> {
    // Evict before publishing the new document so a failed deletion cannot be forgotten.
    match eviction {
        BlobEviction::Package => {
            state.inner.storage.remove_upstream_package(namespace, name).await?;
        }
        BlobEviction::Files(filenames) => {
            for filename in filenames {
                state.inner.storage.remove_upstream_blob(namespace, name, &filename).await?;
            }
        }
    }
    Ok(())
}

fn reconcile(
    previous: Option<&[u8]>,
    bytes: Vec<u8>,
    name: &CanonicalPackageName,
) -> Result<Reconciliation, RegistryError> {
    let mut current: Value = serde_json::from_slice(&bytes)?;
    let needs_backfill =
        !super::candidates::missing_integrity_tarballs(&current, name, None).is_empty();
    let Some(previous) = previous else {
        return Ok(Reconciliation {
            packument: RefreshedPackument { bytes, needs_backfill },
            eviction: BlobEviction::Package,
        });
    };
    let Some(previous) = serde_json::from_slice::<Value>(previous)
        .ok()
        .filter(|doc| doc.get("versions").is_some_and(Value::is_object))
    else {
        return Ok(Reconciliation {
            packument: RefreshedPackument { bytes, needs_backfill },
            eviction: BlobEviction::Package,
        });
    };
    let ReconciledVersions { removed, changed } = reconcile_versions(&previous, &mut current, name);
    let needs_backfill = needs_backfill
        && !super::candidates::missing_integrity_tarballs(&current, name, None).is_empty();
    let bytes = if changed { serde_json::to_vec(&current)? } else { bytes };
    Ok(Reconciliation {
        packument: RefreshedPackument { bytes, needs_backfill },
        eviction: BlobEviction::Files(removed),
    })
}

fn reconcile_versions(
    previous: &Value,
    current: &mut Value,
    name: &CanonicalPackageName,
) -> ReconciledVersions {
    let mut removed = HashSet::new();
    let Some(versions) = previous.get("versions").and_then(Value::as_object) else {
        return ReconciledVersions { removed, changed: false };
    };
    let mut changed = false;
    for (version, old) in versions {
        let new = current
            .get_mut("versions")
            .and_then(|versions| versions.get_mut(version));
        if let Some(new) = new.filter(|new| same_tarball(old, new)) {
            changed |= carry_integrity(old, new);
        } else if let Some(url) = old.pointer("/dist/tarball").and_then(Value::as_str)
            && let Ok(filename) = packument_tarball_filename(url, name, version)
        {
            removed.insert(filename);
        }
    }
    ReconciledVersions { removed, changed }
}

fn same_tarball(old: &Value, new: &Value) -> bool {
    old.pointer("/dist/tarball").is_some()
        && old.pointer("/dist/tarball") == new.pointer("/dist/tarball")
        && old.pointer("/dist/shasum") == new.pointer("/dist/shasum")
        && (new.pointer("/dist/integrity").is_none_or(missing_integrity)
            || old.pointer("/dist/integrity") == new.pointer("/dist/integrity"))
}

fn missing_integrity(value: &Value) -> bool {
    value.is_null()
        || value
            .as_str()
            .is_some_and(|value| {
                value
                    .parse::<ssri::Integrity>()
                    .is_ok_and(|integrity| integrity.hashes.is_empty())
            })
}

fn carry_integrity(old: &Value, new: &mut Value) -> bool {
    if old.pointer("/dist/integrity") == new.pointer("/dist/integrity") {
        return false;
    }
    let Some(integrity) = old.pointer("/dist/integrity").and_then(Value::as_str) else {
        return false;
    };
    if integrity
        .parse::<ssri::Integrity>()
        .is_ok_and(|integrity| !integrity.hashes.is_empty())
    {
        new["dist"]["integrity"] = Value::String(integrity.to_string());
        return true;
    }
    false
}

#[cfg(test)]
mod tests;
