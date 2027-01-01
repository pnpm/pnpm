use super::{
    super::{
        CafsFileInfo,
        PackageFilesIndex,
        SideEffectsDiff,
        StoreIndex,
        StoreIndexError,
    },
    WriteMsg,
};
use std::collections::HashMap;

const MAX_QUARANTINED_REMOTE_SIDE_EFFECTS: usize = 64;

/// What the messages of one batch add to the index, until the batch is
/// flushed.
#[derive(Debug, Default)]
pub(super) struct PendingBatch {
    pub(super) rows: HashMap<String, PackageFilesIndex>,
    /// `alias → target`, see [`StoreIndex::set_aliases`].
    pub(super) aliases: HashMap<String, String>,
}

impl PendingBatch {
    /// The key of the row that a lookup of `key` reads once this batch is
    /// flushed. As in [`StoreIndex::get`], a row of its own wins over an
    /// alias. A mutation has to be written under this key: a row written
    /// under an alias would hide the row the alias names.
    fn row_key(&self, index: &StoreIndex, key: &str) -> Result<String, StoreIndexError> {
        if self.rows.contains_key(key) || index.contains_row(key)? {
            return Ok(key.to_string());
        }
        let target = match self.aliases.get(key) {
            Some(target) => Some(target.clone()),
            None => index.alias_target(key)?,
        };
        Ok(target.unwrap_or_else(|| key.to_string()))
    }
}

/// `Replace` is a straight overwrite. Three short-circuit
/// branches log and skip without removing the row from
/// `pending`, so a same-batch `Replace` for the same key still
/// flushes; see the docs on
/// [`WriteMsg::SideEffectsUpload`].
pub(super) fn apply_write_msg(index: &StoreIndex, pending: &mut PendingBatch, msg: WriteMsg) {
    match msg {
        WriteMsg::Replace { key, value, alias } => {
            if let Some(alias) = alias {
                pending.aliases.insert(alias, key.clone());
            }
            pending.rows.insert(key, value);
        }
        WriteMsg::SideEffectsUpload {
            key,
            cache_key,
            current_files,
            response,
        } => {
            let diff = load_pending_row(index, pending, &key)
                .and_then(|row| record_local_side_effects(row, &key, cache_key, &current_files));
            if let Some(response) = response {
                let _ = response.send(diff.cloned());
            }
        }
        WriteMsg::ReadFilePaths { key, response } => {
            let _ = response.send(read_file_paths(index, pending, &key));
        }
        WriteMsg::RemoteSideEffects { key, cache_key, diff } => {
            if let Some(row) = load_pending_row(index, pending, &key) {
                row.side_effects.get_or_insert_with(HashMap::new).insert(cache_key, diff);
            }
        }
        WriteMsg::InvalidateSideEffects { key, cache_key, response } => {
            let _ = response.send(invalidate_side_effects(index, pending, &key, &cache_key));
        }
        WriteMsg::QuarantineRemoteSideEffects { key, channel, envelope_digest } => {
            if let Some(row) = load_pending_row(index, pending, &key) {
                quarantine_digest(row, channel, envelope_digest);
            }
        }
        WriteMsg::Alias { alias, target } => {
            pending.aliases.insert(alias, target);
        }
    }
}

fn read_file_paths(index: &StoreIndex, pending: &PendingBatch, key: &str) -> Option<Vec<String>> {
    let row_key = resolve_row_key(index, pending, key)?;
    match pending.rows.get(&row_key) {
        Some(row) => Some(row.files.keys().cloned().collect()),
        None => load_index_row(index, &row_key).map(|row| row.files.into_keys().collect()),
    }
}

/// Diff the built package against the row's own files and record the result
/// under `cache_key`. A row written with another hash algorithm cannot be
/// diffed against.
fn record_local_side_effects<'row>(
    row: &'row mut PackageFilesIndex,
    key: &str,
    cache_key: String,
    current_files: &HashMap<String, CafsFileInfo>,
) -> Option<&'row SideEffectsDiff> {
    use std::collections::hash_map::Entry;
    if row.algo != crate::upload::HASH_ALGORITHM {
        tracing::warn!(
            target: "pnpm::store_index",
            key = %key,
            row_algo = %row.algo,
            "algo mismatch on base row; skip side-effects upload",
        );
        return None;
    }
    let diff = crate::upload::calculate_diff(&row.files, current_files);
    let side_effects = row.side_effects.get_or_insert_with(HashMap::new);
    Some(match side_effects.entry(cache_key) {
        Entry::Occupied(mut entry) => {
            entry.insert(diff);
            entry.into_mut()
        }
        Entry::Vacant(entry) => entry.insert(diff),
    })
}

/// Remember a rejected remote envelope so it is not re-fetched, keeping only
/// the most recent [`MAX_QUARANTINED_REMOTE_SIDE_EFFECTS`] per channel.
fn quarantine_digest(row: &mut PackageFilesIndex, channel: String, envelope_digest: String) {
    let digests = row.remote_side_effects_quarantine
        .get_or_insert_with(HashMap::new)
        .entry(channel)
        .or_default();
    if !digests.contains(&envelope_digest) {
        digests.push(envelope_digest);
    }
    if digests.len() > MAX_QUARANTINED_REMOTE_SIDE_EFFECTS {
        digests.drain(..digests.len() - MAX_QUARANTINED_REMOTE_SIDE_EFFECTS);
    }
}

/// Remove `cache_key` from the side-effects map of the row `key` reads and
/// persist the updated row.
pub(super) fn invalidate_side_effects(
    index: &StoreIndex,
    pending: &mut PendingBatch,
    key: &str,
    cache_key: &str,
) -> Result<(), StoreIndexError> {
    let row_key = pending.row_key(index, key)?;
    if let Some(row) = pending.rows.get_mut(&row_key) {
        remove_side_effects(row, cache_key);
        index.set(&row_key, row)?;
        pending.rows.remove(&row_key);
    } else if let Some(mut row) = index.get(&row_key)?
        && remove_side_effects(&mut row, cache_key)
    {
        index.set(&row_key, &row)?;
    }
    Ok(())
}

fn remove_side_effects(row: &mut PackageFilesIndex, cache_key: &str) -> bool {
    let Some(side_effects) = &mut row.side_effects else {
        return false;
    };
    if side_effects.remove(cache_key).is_none() {
        return false;
    }
    if side_effects.is_empty() {
        row.side_effects = None;
    }
    true
}

/// Return a mutable reference to the [`PackageFilesIndex`] row that
/// `key` reads, loading from `SQLite` when this is the row's first
/// sighting in the batch. Returns `None` (and logs at `debug!` /
/// `warn!` as appropriate) when no base row exists or the `SQLite`
/// read fails; both cases mean the caller should skip the
/// side-effects mutation without disturbing `pending`.
fn load_pending_row<'a>(
    index: &StoreIndex,
    pending: &'a mut PendingBatch,
    key: &str,
) -> Option<&'a mut PackageFilesIndex> {
    use std::collections::hash_map::Entry;
    let row_key = resolve_row_key(index, pending, key)?;
    match pending.rows.entry(row_key) {
        Entry::Occupied(o) => Some(o.into_mut()),
        Entry::Vacant(v) => load_index_row(index, v.key()).map(|row| v.insert(row)),
    }
}

/// [`PendingBatch::row_key`], with a failed read logged and reported as no
/// row.
fn resolve_row_key(index: &StoreIndex, pending: &PendingBatch, key: &str) -> Option<String> {
    pending
        .row_key(index, key)
        .inspect_err(|error| {
            tracing::warn!(target: "pnpm::store_index", ?error, key = %key, "failed to resolve the row key for side-effects upload");
        })
        .ok()
}

fn load_index_row(index: &StoreIndex, key: &str) -> Option<PackageFilesIndex> {
    match index.get(key) {
        Ok(Some(row)) => Some(row),
        Ok(None) => {
            tracing::debug!(target: "pnpm::store_index", key = %key, "no base row for side-effects upload; skip");
            None
        }
        Err(error) => {
            tracing::warn!(target: "pnpm::store_index", ?error, key = %key, "failed to read base row for side-effects upload");
            None
        }
    }
}
