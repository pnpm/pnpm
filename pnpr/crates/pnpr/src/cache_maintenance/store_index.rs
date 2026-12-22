use super::{
    CacheGcEffect,
    CachedFile,
    inventory::{
        CachedFileRemoval,
        check_unmodified_cached_files_sync,
        remove_cached_files_sync,
    },
};
use pnpm_fs::OpenDir;
use pnpm_store_dir::{
    PackageFilesIndex,
    STORE_VERSION,
    StoreIndex,
    StoreIndexError,
    decode_package_files_index,
};
use std::{
    collections::HashSet,
    ffi::OsStr,
    io::{
        self,
        ErrorKind,
    },
    path::Path,
    sync::Arc,
};

const STORE_DIR_COMPONENTS: [&str; 2] = ["resolver-store", STORE_VERSION];
const STORE_INDEX_FAMILY: [&str; 4] =
    ["index.db", "index.db-wal", "index.db-shm", "index.db-journal"];
const FILES_INDEX_DIRS: [&str; 2] = ["index", "index-aliases"];

pub(super) struct CasBatchOutcome {
    pub(super) files_evicted: usize,
    pub(super) bytes_reclaimed: u64,
    pub(super) dry_index_bytes: u64,
    pub(super) dry_pruned_keys: Vec<String>,
    pub(super) skipped: Vec<CachedFile>,
}

fn empty_cas_outcome(skipped: Vec<CachedFile>) -> CasBatchOutcome {
    CasBatchOutcome {
        files_evicted: 0,
        bytes_reclaimed: 0,
        dry_index_bytes: 0,
        dry_pruned_keys: Vec::new(),
        skipped,
    }
}

pub(super) fn store_index_family_bytes(cache_root: &OpenDir) -> io::Result<u64> {
    let Some(first) = cache_root.open_child_dir(OsStr::new(STORE_DIR_COMPONENTS[0]))? else {
        return Ok(0);
    };
    let Some(store_dir) = first.open_child_dir(OsStr::new(STORE_DIR_COMPONENTS[1]))? else {
        return Ok(0);
    };
    store_index_bytes_in(&store_dir)
}

pub(super) async fn process_cas_entries(
    cache_root: &Arc<OpenDir>,
    cache_dir: &Path,
    pending: Vec<(CachedFile, String)>,
    effect: CacheGcEffect,
    already_pruned_keys: &HashSet<String>,
) -> crate::Result<CasBatchOutcome> {
    let root = Arc::clone(cache_root);
    let root_path = cache_dir.to_path_buf();
    let seen_keys = match effect {
        CacheGcEffect::DryRun => already_pruned_keys.clone(),
        CacheGcEffect::Apply => HashSet::new(),
    };
    tokio::task::spawn_blocking(move || match effect {
        CacheGcEffect::Apply => evict_cas_entries_sync(&root, &root_path, pending),
        CacheGcEffect::DryRun => preview_cas_entries_sync(&root, &root_path, pending, &seen_keys),
    })
    .await
    .map_err(|err| err.to_string())
    .map_err(io::Error::other)
    .map_err(std::convert::Into::into)
}

fn evict_cas_entries_sync(
    cache_root: &OpenDir,
    cache_dir: &Path,
    pending: Vec<(CachedFile, String)>,
) -> CasBatchOutcome {
    let (ready, mut skipped) = partition_unmodified_cas(cache_root, cache_dir, pending);
    if ready.is_empty() {
        return empty_cas_outcome(skipped);
    }
    let digests: HashSet<String> = ready
        .iter()
        .map(|(_, digest)| digest.clone())
        .collect();
    let index_reclaimed = match prune_store_index_sync(cache_root, &digests) {
        Ok(reclaimed) => reclaimed,
        Err(err) => {
            tracing::warn!(error = %err, "pruning resolver store index failed; retaining CAS files");
            skipped.extend(ready.into_iter().map(|(file, _)| file));
            return empty_cas_outcome(skipped);
        }
    };
    unlink_pruned_cas_files(cache_root, cache_dir, ready, index_reclaimed, skipped)
}

fn preview_cas_entries_sync(
    cache_root: &OpenDir,
    cache_dir: &Path,
    pending: Vec<(CachedFile, String)>,
    seen_keys: &HashSet<String>,
) -> CasBatchOutcome {
    let (ready, mut skipped) = partition_unmodified_cas(cache_root, cache_dir, pending);
    if ready.is_empty() {
        return empty_cas_outcome(skipped);
    }
    let digests: HashSet<String> = ready
        .iter()
        .map(|(_, digest)| digest.clone())
        .collect();
    let (dry_index_bytes, dry_pruned_keys) = match preview_files_index_prune_sync(
        cache_root, &digests, seen_keys,
    ) {
        Ok(preview) => preview,
        Err(err) => {
            tracing::warn!(error = %err, "previewing resolver store index failed; retaining CAS files");
            skipped.extend(ready.into_iter().map(|(file, _)| file));
            return empty_cas_outcome(skipped);
        }
    };
    let cas_bytes: u64 = ready
        .iter()
        .map(|(file, _)| file.size)
        .sum();
    CasBatchOutcome {
        files_evicted: ready.len(),
        bytes_reclaimed: cas_bytes.saturating_add(dry_index_bytes),
        dry_index_bytes,
        dry_pruned_keys,
        skipped,
    }
}

fn partition_unmodified_cas(
    cache_root: &OpenDir,
    cache_dir: &Path,
    pending: Vec<(CachedFile, String)>,
) -> (Vec<(CachedFile, String)>, Vec<CachedFile>) {
    let checks = cas_removal_targets(&pending);
    let unmodified = check_unmodified_cached_files_sync(cache_root, cache_dir, &checks);
    let mut ready = Vec::new();
    let mut skipped = Vec::new();
    for (item, ok) in pending.into_iter().zip(unmodified) {
        if ok {
            ready.push(item);
        } else {
            skipped.push(item.0);
        }
    }
    (ready, skipped)
}

fn unlink_pruned_cas_files(
    cache_root: &OpenDir,
    cache_dir: &Path,
    ready: Vec<(CachedFile, String)>,
    index_reclaimed: u64,
    mut skipped: Vec<CachedFile>,
) -> CasBatchOutcome {
    let targets = cas_removal_targets(&ready);
    let outcomes = remove_cached_files_sync(cache_root, cache_dir, &targets);
    let mut files_evicted = 0usize;
    let mut bytes_reclaimed = index_reclaimed;
    for ((file, _), removed) in ready.into_iter().zip(outcomes) {
        if removed {
            files_evicted += 1;
            bytes_reclaimed += file.size;
        } else {
            skipped.push(file);
        }
    }
    CasBatchOutcome {
        files_evicted,
        bytes_reclaimed,
        dry_index_bytes: 0,
        dry_pruned_keys: Vec::new(),
        skipped,
    }
}

fn cas_removal_targets(items: &[(CachedFile, String)]) -> Vec<CachedFileRemoval> {
    items
        .iter()
        .map(|(file, _)| CachedFileRemoval {
            path: file.path.clone(),
            max_effective_time: Some(file.effective_time),
        })
        .collect()
}

fn prune_store_index_sync(
    cache_root: &OpenDir,
    removed_digests: &HashSet<String>,
) -> io::Result<u64> {
    let Some(store_root) = open_store_dir(cache_root)? else {
        return Ok(0);
    };
    let before = store_index_bytes_in(&store_root)?;
    let Some(mut index) = StoreIndex::open_existing_at(&store_root).map_err(io::Error::other)?
    else {
        return Ok(0);
    };
    let keys = collect_referencing_keys(&index, removed_digests, &HashSet::new())?;
    index.delete_many(&keys).map_err(io::Error::other)?;
    drop(index);
    Ok(before.saturating_sub(store_index_bytes_in(&store_root)?))
}

fn preview_files_index_prune_sync(
    cache_root: &OpenDir,
    removed_digests: &HashSet<String>,
    seen_keys: &HashSet<String>,
) -> io::Result<(u64, Vec<String>)> {
    let Some(store_root) = open_store_dir(cache_root)? else {
        return Ok((0, Vec::new()));
    };
    let Some(index) = StoreIndex::open_existing_files_at(&store_root).map_err(io::Error::other)?
    else {
        return Ok((0, Vec::new()));
    };
    let keys = collect_referencing_keys(&index, removed_digests, seen_keys)?;
    let bytes = index.files_bytes_for_keys(&keys).map_err(io::Error::other)?;
    Ok((bytes, keys))
}

fn collect_referencing_keys(
    index: &StoreIndex,
    removed_digests: &HashSet<String>,
    seen_keys: &HashSet<String>,
) -> io::Result<Vec<String>> {
    let mut keys = Vec::new();
    index
        .for_each_raw(|key, data| {
            if !seen_keys.contains(&key)
                && let Ok(pkg) = decode_package_files_index(&data)
                && package_references_removed_digest(&pkg, removed_digests)
            {
                keys.push(key);
            }
            Ok::<(), StoreIndexError>(())
        })
        .map_err(io::Error::other)?;
    Ok(keys)
}

fn open_store_dir(cache_root: &OpenDir) -> io::Result<Option<OpenDir>> {
    let first_name = STORE_DIR_COMPONENTS[0];
    if cache_root.has_symlink_child(OsStr::new(first_name))? {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("refusing symlinked cache directory component `{first_name}`"),
        ));
    }
    let Some(first) = cache_root.open_child_dir(OsStr::new(first_name))? else {
        return Ok(None);
    };
    let second_name = STORE_DIR_COMPONENTS[1];
    if first.has_symlink_child(OsStr::new(second_name))? {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("refusing symlinked cache directory component `{second_name}`"),
        ));
    }
    first.open_child_dir(OsStr::new(second_name))
}

fn store_index_bytes_in(store_dir: &OpenDir) -> io::Result<u64> {
    let mut total = 0u64;
    for name in STORE_INDEX_FAMILY {
        if let Some(stat) = store_dir.child_file_stat(OsStr::new(name))? {
            total = total.saturating_add(stat.len);
        }
    }
    for subdir_name in FILES_INDEX_DIRS {
        total = total.saturating_add(files_index_subdir_bytes(store_dir, subdir_name)?);
    }
    Ok(total)
}

fn files_index_subdir_bytes(store_dir: &OpenDir, subdir_name: &str) -> io::Result<u64> {
    if store_dir.has_symlink_child(OsStr::new(subdir_name))? {
        return Ok(0);
    }
    let Some(subdir) = store_dir.open_child_dir(OsStr::new(subdir_name))? else {
        return Ok(0);
    };
    let mut total = 0u64;
    for shard_name in subdir.entry_names()? {
        total = total.saturating_add(files_index_shard_bytes(&subdir, &shard_name)?);
    }
    Ok(total)
}

fn files_index_shard_bytes(subdir: &OpenDir, shard_name: &OsStr) -> io::Result<u64> {
    if subdir.has_symlink_child(shard_name)? {
        return Ok(0);
    }
    let Some(shard_dir) = subdir.open_child_dir(shard_name)? else {
        return Ok(0);
    };
    let mut total = 0u64;
    for entry_name in shard_dir.entry_names()? {
        if entry_name.as_encoded_bytes().starts_with(b".tmp") {
            continue;
        }
        if let Some(stat) = shard_dir.child_file_stat(&entry_name)? {
            total = total.saturating_add(stat.len);
        }
    }
    Ok(total)
}

fn package_references_removed_digest(
    pkg: &PackageFilesIndex,
    removed_digests: &HashSet<String>,
) -> bool {
    pkg.files
        .values()
        .any(|file| removed_digests.contains(&file.digest))
        || pkg.side_effects
            .iter()
            .flatten()
            .flat_map(|(_, diff)| diff.added.iter().flatten())
            .any(|(_, file)| removed_digests.contains(&file.digest))
}
