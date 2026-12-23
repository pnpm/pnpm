use super::{
    CafsFileInfo,
    PackageFilesIndex,
    SideEffectsDiff,
    StoreIndex,
    StoreIndexError,
    StoreIndexFormat,
};
use crate::StoreDir;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering,
        },
    },
};

mod estimate;
mod pending;
mod queue;

use pending::apply_write_msg;
use queue::{
    MAX_BATCH_SIZE,
    QueueLimits,
    QueueSender,
};

/// Handle producers use to hand rows off to the batched writer task. Clone
/// cheaply via [`Arc`] to share across tokio tasks.
///
/// The design follows a bounded queue-and-flush pattern: producers don't
/// touch `SQLite`, they push `(key, value)` onto a bounded channel and await
/// capacity when the writer lags. A single
/// [`spawn_blocking`][tokio::task::spawn_blocking] task drains up to a batch
/// of messages at a time and flushes it with one `BEGIN IMMEDIATE` ...
/// `COMMIT`, amortizing the WAL commit fsync across the batch while bounding
/// queued memory and leaving tokio's blocking pool alone.
pub struct StoreIndexWriter {
    sender: Option<QueueSender>,
    disabled: bool,
    /// One-shot log guard for the "channel closed" case when queuing messages.
    /// A dead writer (task panicked, [`StoreIndex::open`] failed) means
    /// every subsequent send fails; without this guard that spams identical
    /// warnings into the install log. Once the first failure has been logged,
    /// further failures go silent; subsequent installs will still observe the
    /// missing index rows and re-download, which is the only actionable signal.
    pub(super) warn_on_send_failure: AtomicBool,
}

/// Messages the writer task processes in arrival order. Coalesced
/// per-`key` inside each batch so multiple mutations to the same
/// store-index row apply against the same in-memory [`PackageFilesIndex`]
/// before the batch's `INSERT OR REPLACE` flush.
enum WriteMsg {
    /// Wholesale replace the row at `key`. Used by the prefetch /
    /// download path that already has the full [`PackageFilesIndex`]
    /// in hand.
    Replace {
        key: String,
        value: PackageFilesIndex,
        alias: Option<String>,
    },
    /// Read-modify-write the row at `key`: load the existing row
    /// (from the same writer task's pending state or, on a miss,
    /// from `SQLite`), compute the diff between `current_files` and
    /// the row's `files`, insert `(cache_key → diff)` into
    /// `side_effects`, and re-queue the row. Used by
    /// [`crate::upload()`] to seed the side-effects cache after a
    /// successful postinstall.
    ///
    /// Routing R/M/W through the writer task is the simplest way
    /// to make multi-snapshot uploads against the same row
    /// commutative; every read happens after every previously-
    /// queued write for the same key (committed in this batch or
    /// in a prior one). Doing it on the caller thread with a
    /// readonly handle would let a second upload re-read the
    /// pre-mutation state and overwrite the first.
    SideEffectsUpload {
        key: String,
        cache_key: String,
        current_files: HashMap<String, CafsFileInfo>,
        response: Option<std::sync::mpsc::SyncSender<Option<SideEffectsDiff>>>,
    },
    /// Send the paths in the `files` of the row at `key`, as the
    /// messages queued before this one leave it, or `None` when there is
    /// no such row.
    ReadFilePaths {
        key: String,
        response: std::sync::mpsc::SyncSender<Option<Vec<String>>>,
    },
    RemoteSideEffects {
        key: String,
        cache_key: String,
        diff: SideEffectsDiff,
    },
    InvalidateSideEffects {
        key: String,
        cache_key: String,
        response: std::sync::mpsc::SyncSender<Result<(), StoreIndexError>>,
    },
    QuarantineRemoteSideEffects {
        key: String,
        channel: String,
        envelope_digest: String,
    },
    /// Make the row at `target` reachable under `alias` as well.
    Alias {
        alias: String,
        target: String,
    },
}

#[derive(Clone, Copy)]
enum WriteErrorPolicy {
    Continue,
    Return,
}

impl StoreIndexWriter {
    /// Whether this writer persists changes to the store.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        !self.disabled
    }

    /// Spawn the batched writer task. Returns the handle producers push
    /// rows to, and a [`JoinHandle`][tokio::task::JoinHandle] the caller
    /// must `await` after dropping the last `Arc` to the handle so the
    /// final batch flushes before the install returns.
    ///
    /// The writer task owns the [`StoreIndex`] connection for its entire
    /// lifetime; on DB open failure the task returns the error and the
    /// channel closes on the first producer send. The index keeps the
    /// format the store already has.
    pub fn spawn(
        store_dir: &StoreDir,
    ) -> (Arc<StoreIndexWriter>, tokio::task::JoinHandle<Result<(), StoreIndexError>>) {
        StoreIndexWriter::spawn_in_format(store_dir, StoreIndexFormat::Sqlite)
    }

    /// [`StoreIndexWriter::spawn`], after giving the store the index
    /// `index_format` asks for (see [`StoreIndex::apply_format`]).
    pub fn spawn_in_format(
        store_dir: &StoreDir,
        index_format: StoreIndexFormat,
    ) -> (Arc<StoreIndexWriter>, tokio::task::JoinHandle<Result<(), StoreIndexError>>) {
        Self::spawn_with_policy(store_dir, index_format, WriteErrorPolicy::Continue)
    }

    /// Spawn a writer that returns indexing failures to its caller.
    pub fn spawn_checked(
        store_dir: &StoreDir,
        index_format: StoreIndexFormat,
    ) -> (Arc<StoreIndexWriter>, tokio::task::JoinHandle<Result<(), StoreIndexError>>) {
        Self::spawn_with_policy(store_dir, index_format, WriteErrorPolicy::Return)
    }

    fn spawn_with_policy(
        store_dir: &StoreDir,
        index_format: StoreIndexFormat,
        write_error_policy: WriteErrorPolicy,
    ) -> (Arc<StoreIndexWriter>, tokio::task::JoinHandle<Result<(), StoreIndexError>>) {
        Self::spawn_with_limits(store_dir, index_format, write_error_policy, QueueLimits::DEFAULT)
    }

    fn spawn_with_limits(
        store_dir: &StoreDir,
        index_format: StoreIndexFormat,
        write_error_policy: WriteErrorPolicy,
        limits: QueueLimits,
    ) -> (Arc<StoreIndexWriter>, tokio::task::JoinHandle<Result<(), StoreIndexError>>) {
        let store_root = store_dir.root().to_path_buf();
        let (sender, receiver) = queue::channel(limits);
        let handle = tokio::task::spawn_blocking(move || -> Result<(), StoreIndexError> {
            StoreIndex::apply_format(&store_root, index_format)?;
            let mut index = StoreIndex::open(&store_root)?;
            let mut batch: Vec<WriteMsg> = Vec::with_capacity(MAX_BATCH_SIZE);
            while receiver.recv_batch_blocking(&mut batch, MAX_BATCH_SIZE) {
                flush_batch(&mut index, &mut batch, write_error_policy)
                    .or_else(|error| handle_batch_write_error(error, write_error_policy))?;
            }
            Ok(())
        });
        (Arc::new(Self::from_sender(sender)), handle)
    }

    fn from_sender(sender: QueueSender) -> Self {
        StoreIndexWriter {
            sender: Some(sender),
            disabled: false,
            warn_on_send_failure: AtomicBool::new(true),
        }
    }

    /// [`StoreIndexWriter::spawn_in_format`], or
    /// [`StoreIndexWriter::spawn_disabled`] under `frozenStore` where the
    /// store is read-only and there is nothing to write back.
    #[must_use]
    pub fn spawn_for(
        store_dir: &StoreDir,
        frozen_store: bool,
        index_format: StoreIndexFormat,
    ) -> (Arc<StoreIndexWriter>, tokio::task::JoinHandle<Result<(), StoreIndexError>>) {
        if frozen_store {
            StoreIndexWriter::spawn_disabled()
        } else {
            StoreIndexWriter::spawn_in_format(store_dir, index_format)
        }
    }

    /// Wait for the final batch flush after the last handle has been
    /// dropped.
    ///
    /// Errors are warned rather than propagated: by this point the work
    /// the rows describe is already on disk, so a missed index write
    /// only costs a re-fetch on the next install. `outcome` is appended
    /// to the log line to name the path that drained.
    pub async fn drain(
        writer_task: tokio::task::JoinHandle<Result<(), StoreIndexError>>,
        outcome: &str,
    ) {
        match writer_task.await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(
                target: "pnpm::store_index",
                ?error,
                "store-index writer task returned an error{}", outcome,
            ),
            Err(error) => tracing::warn!(
                target: "pnpm::store_index",
                ?error,
                "store-index writer task panicked{}", outcome,
            ),
        }
    }

    /// Spawn a writer that never opens `index.db` and drops every queued
    /// message without allocating queue slots.
    ///
    /// Used when `frozenStore` is enabled: the store is opened read-only,
    /// so there is nothing to write back. Producers keep queuing rows
    /// through the normal handle (the call sites stay identical), but the
    /// task touches no `SQLite` connection, so no `index.db` / WAL / SHM
    /// sidecar is opened or created under the read-only store root.
    ///
    /// Returns the same `(handle, JoinHandle)` shape as [`Self::spawn`] so
    /// call sites can branch on `frozen_store` without diverging.
    #[must_use]
    pub fn spawn_disabled()
    -> (Arc<StoreIndexWriter>, tokio::task::JoinHandle<Result<(), StoreIndexError>>) {
        let handle = tokio::spawn(std::future::ready(Ok(())));
        (
            Arc::new(StoreIndexWriter {
                sender: None,
                disabled: true,
                warn_on_send_failure: AtomicBool::new(true),
            }),
            handle,
        )
    }
}

fn handle_batch_write_error(
    error: StoreIndexError,
    policy: WriteErrorPolicy,
) -> Result<(), StoreIndexError> {
    match policy {
        WriteErrorPolicy::Return => Err(error),
        // One failed flush (e.g. a disk-full hiccup) shouldn't drop the rest
        // of the install's entries; the next install cache-misses those rows
        // and re-populates them.
        WriteErrorPolicy::Continue => {
            tracing::warn!(target: "pnpm::store_index", ?error, "batched store-index write failed; dropping this batch and continuing");
            Ok(())
        }
    }
}

/// Coalesce the batch by key and write it in one transaction.
fn flush_batch(
    index: &mut StoreIndex,
    batch: &mut Vec<WriteMsg>,
    write_error_policy: WriteErrorPolicy,
) -> Result<(), StoreIndexError> {
    let mut pending: HashMap<String, PackageFilesIndex> = HashMap::with_capacity(batch.len());
    let mut aliases: Vec<(String, String)> = Vec::new();
    for msg in batch.drain(..) {
        match msg {
            WriteMsg::Alias { alias, target } => aliases.push((alias, target)),
            WriteMsg::Replace { key, value, alias } => {
                if let Some(alias) = alias {
                    aliases.push((alias, key.clone()));
                }
                pending.insert(key, value);
            }
            msg => apply_write_msg(index, &mut pending, msg),
        }
    }
    match write_error_policy {
        WriteErrorPolicy::Continue => index.set_many(pending.drain())?,
        WriteErrorPolicy::Return => index.set_many_checked(pending.drain())?,
    }
    // Skipped when the rows failed: an alias of a row this batch failed to
    // write could replace one that names a row that exists.
    index.set_aliases(&aliases)?;
    Ok(())
}

impl StoreIndexWriter {
    /// Queue one `(key, value)` to be flushed in the next transaction, awaiting
    /// capacity if the bounded queue is full.
    ///
    /// Silently drops the entry if the writer task has exited (closed
    /// channel). Matches pnpm's graceful-degradation on failed writes:
    /// the install in flight still completes, the next install misses on
    /// this cache-key and re-downloads.
    pub fn queue(&self, key: String, value: PackageFilesIndex) -> impl Future<Output = ()> + '_ {
        self.send_async(Box::new(WriteMsg::Replace { key, value, alias: None }))
    }

    /// Blocking counterpart to [`Self::queue`] for synchronous worker threads.
    pub fn queue_blocking(&self, key: String, value: PackageFilesIndex) {
        self.send_blocking(WriteMsg::Replace { key, value, alias: None });
    }

    /// Queue an alias: once flushed, a lookup of `alias` reads the row at
    /// `target`. See [`StoreIndex::set_aliases`].
    pub fn queue_alias(&self, alias: String, target: String) -> impl Future<Output = ()> + '_ {
        self.send_async(Box::new(WriteMsg::Alias { alias, target }))
    }

    /// Queue an optional alias and its target row together as a single queued
    /// item so cancelling a pending send cannot orphan the alias without the
    /// row.
    pub fn queue_with_alias(
        &self,
        key: String,
        value: PackageFilesIndex,
        alias: Option<String>,
    ) -> impl Future<Output = ()> + '_ {
        self.send_async(Box::new(WriteMsg::Replace { key, value, alias }))
    }

    /// Queue a side-effects R/M/W: the writer task loads the row,
    /// computes [`crate::calculate_diff`] against the existing
    /// `files`, inserts `(cache_key → diff)` into the row's
    /// `side_effects` map, and re-flushes. Routing this through
    /// the writer's batch loop is what keeps multiple uploads for
    /// the same row commutative; see the doc-comment on the
    /// `WriteMsg::SideEffectsUpload` variant for the rationale.
    ///
    /// If no base row exists at `key`, the upload is silently
    /// skipped; there is nothing to layer the side-effects diff onto.
    pub fn queue_side_effects_upload(
        &self,
        key: String,
        cache_key: String,
        current_files: HashMap<String, CafsFileInfo>,
    ) {
        self.send_blocking(WriteMsg::SideEffectsUpload {
            key,
            cache_key,
            current_files,
            response: None,
        });
    }

    pub fn queue_side_effects_upload_with_result(
        &self,
        key: String,
        cache_key: String,
        current_files: HashMap<String, CafsFileInfo>,
    ) -> Option<SideEffectsDiff> {
        if self.disabled {
            return None;
        }
        let (response, result) = std::sync::mpsc::sync_channel(1);
        self.send_blocking(WriteMsg::SideEffectsUpload {
            key,
            cache_key,
            current_files,
            response: Some(response),
        });
        result.recv().ok().flatten()
    }

    /// The paths in the `files` of the row at `key`, including a row that is
    /// queued but not yet committed. `None` when there is no such row or the
    /// writer is not running.
    pub(crate) fn read_file_paths(&self, key: String) -> Option<Vec<String>> {
        if self.disabled {
            return None;
        }
        let (response, result) = std::sync::mpsc::sync_channel(1);
        self.send_blocking(WriteMsg::ReadFilePaths { key, response });
        result.recv().ok().flatten()
    }

    pub fn queue_remote_side_effects(
        &self,
        key: String,
        cache_key: String,
        diff: SideEffectsDiff,
    ) -> impl Future<Output = ()> + '_ {
        self.send_async(Box::new(WriteMsg::RemoteSideEffects { key, cache_key, diff }))
    }

    /// Wait for this side-effects invalidation to persist on the writer thread.
    pub(crate) fn queue_side_effects_invalidation(
        &self,
        key: String,
        cache_key: String,
    ) -> Result<(), StoreIndexError> {
        let Some(sender) = &self.sender else {
            return Err(StoreIndexError::WriterUnavailable);
        };
        let (response, result) = std::sync::mpsc::sync_channel(1);
        sender
            .send_blocking(WriteMsg::InvalidateSideEffects { key, cache_key, response })
            .map_err(|_| StoreIndexError::WriterUnavailable)?;
        result.recv().map_err(|_| StoreIndexError::WriterUnavailable)?
    }

    pub fn queue_remote_side_effects_quarantine(
        &self,
        key: String,
        channel: String,
        envelope_digest: String,
    ) -> impl Future<Output = ()> + '_ {
        self.send_async(Box::new(WriteMsg::QuarantineRemoteSideEffects {
            key,
            channel,
            envelope_digest,
        }))
    }

    async fn send_async(&self, msg: Box<WriteMsg>) {
        let Some(sender) = &self.sender else {
            return;
        };
        if sender.send_async(msg).await.is_err() {
            self.warn_closed();
        }
    }

    fn send_blocking(&self, msg: WriteMsg) {
        let Some(sender) = &self.sender else {
            return;
        };
        if sender.send_blocking(msg).is_err() {
            self.warn_closed();
        }
    }

    fn warn_closed(&self) {
        if self.warn_on_send_failure.swap(false, Ordering::Relaxed) {
            tracing::warn!(
                target: "pnpm::store_index",
                "store-index writer channel closed; dropping queued row (further failures silenced)",
            );
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod invalidation_tests;
