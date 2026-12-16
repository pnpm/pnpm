use super::WriteMsg;
use crate::store_index::{
    CafsFileInfo,
    PackageFilesIndex,
    RemoteSideEffectsOrigin,
    SideEffectsDiff,
};
use std::{
    collections::{
        HashMap,
        VecDeque,
    },
    sync::{
        Arc,
        Condvar,
        Mutex,
        MutexGuard,
        PoisonError,
    },
};
use tokio::sync::Notify;

/// Batch cap for [`super::StoreIndexWriter`]. Big enough that a 1352-snapshot
/// install flushes in a handful of transactions (so the fsync cost is
/// amortized), small enough that a single failing row doesn't cost
/// thousands of predecessors' worth of redo work on rollback.
pub(super) const MAX_BATCH_SIZE: usize = 256;

/// Twice [`MAX_BATCH_SIZE`] so producers can stage the next full batch while
/// the writer flushes the current one without growing an unbounded backlog.
pub(super) const MAX_QUEUE_LEN: usize = MAX_BATCH_SIZE * 2;

/// Cap queued payload memory during large cold installs and prefetch bursts.
pub(super) const MAX_QUEUED_BYTES: usize = 16 * 1024 * 1024;

const FILE_ENTRY_OVERHEAD: usize = size_of::<String>() + size_of::<CafsFileInfo>() + 32;
const JSON_NODE_OVERHEAD: usize = size_of::<serde_json::Value>();
const JSON_MAP_ENTRY_OVERHEAD: usize = size_of::<String>() + size_of::<serde_json::Value>() + 16;

#[derive(Debug, Clone, Copy)]
pub(super) struct QueueLimits {
    pub max_len: usize,
    pub max_bytes: usize,
}

impl QueueLimits {
    pub(super) const DEFAULT: Self = Self { max_len: MAX_QUEUE_LEN, max_bytes: MAX_QUEUED_BYTES };
}

#[cfg_attr(not(test), expect(dead_code, reason = "inspected by writer unit tests"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct QueueStats {
    pub len: usize,
    pub queued_bytes: usize,
    pub peak_len: usize,
    pub peak_bytes: usize,
}

struct QueuedMsg {
    msg: Box<WriteMsg>,
    bytes: usize,
}

struct QueueState {
    queue: VecDeque<QueuedMsg>,
    queued_bytes: usize,
    closed_by_receiver: bool,
    closed_by_senders: bool,
    peak_len: usize,
    peak_bytes: usize,
}

impl QueueState {
    fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            queued_bytes: 0,
            closed_by_receiver: false,
            closed_by_senders: false,
            peak_len: 0,
            peak_bytes: 0,
        }
    }

    fn can_accept(&self, bytes: usize, limits: QueueLimits) -> bool {
        // Always admit one message into an empty queue so a single oversized
        // `PackageFilesIndex` cannot deadlock against `limits.max_bytes`.
        self.queue.is_empty()
            || (self.queue.len() < limits.max_len
                && self.queued_bytes.saturating_add(bytes) <= limits.max_bytes)
    }

    fn push(&mut self, msg: Box<WriteMsg>, bytes: usize) {
        self.queued_bytes = self.queued_bytes.saturating_add(bytes);
        self.queue.push_back(QueuedMsg { msg, bytes });
        self.peak_len = self.peak_len.max(self.queue.len());
        self.peak_bytes = self.peak_bytes.max(self.queued_bytes);
    }

    fn pop_batch(&mut self, batch: &mut Vec<WriteMsg>, max_batch: usize) {
        let target_len = batch
            .len()
            .saturating_add(max_batch.max(1));
        while batch.len() < target_len {
            let Some(item) = self.queue.pop_front() else {
                break;
            };
            self.queued_bytes = self.queued_bytes.saturating_sub(item.bytes);
            batch.push(*item.msg);
        }
    }
}

#[derive(Debug)]
pub(super) struct ClosedError;

enum PushOutcome {
    Pushed,
    Full(Box<WriteMsg>),
    Closed,
}

struct BoundedQueue {
    limits: QueueLimits,
    state: Mutex<QueueState>,
    data_available_cv: Condvar,
    space_available_cv: Condvar,
    space_available_notify: Notify,
}

impl BoundedQueue {
    fn lock_state(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn try_push(&self, msg: Box<WriteMsg>, bytes: usize) -> PushOutcome {
        let mut state = self.lock_state();
        if state.closed_by_receiver {
            return PushOutcome::Closed;
        }
        if !state.can_accept(bytes, self.limits) {
            return PushOutcome::Full(msg);
        }
        state.push(msg, bytes);
        drop(state);
        self.data_available_cv.notify_one();
        PushOutcome::Pushed
    }

    fn wait_space<'a>(&self, state: MutexGuard<'a, QueueState>) -> MutexGuard<'a, QueueState> {
        self.space_available_cv.wait(state).unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_data<'a>(&self, state: MutexGuard<'a, QueueState>) -> MutexGuard<'a, QueueState> {
        self.data_available_cv.wait(state).unwrap_or_else(PoisonError::into_inner)
    }
}

pub(super) struct QueueSender {
    queue: Arc<BoundedQueue>,
}

impl QueueSender {
    pub(super) async fn send_async(&self, mut msg: Box<WriteMsg>) -> Result<(), ClosedError> {
        let bytes = estimated_msg_bytes(&msg);
        loop {
            // Enable the `Notify` waiter before locking `state` so a
            // consumer drain between unlock and `.await` cannot miss a wakeup.
            let notified = self.queue.space_available_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match self.queue.try_push(msg, bytes) {
                PushOutcome::Pushed => return Ok(()),
                PushOutcome::Closed => return Err(ClosedError),
                PushOutcome::Full(pending) => msg = pending,
            }
            notified.await;
        }
    }

    pub(super) fn send_blocking(&self, msg: WriteMsg) -> Result<(), ClosedError> {
        let bytes = estimated_msg_bytes(&msg);
        let boxed = Box::new(msg);
        let mut state = self.queue.lock_state();
        loop {
            if state.closed_by_receiver {
                return Err(ClosedError);
            }
            if state.can_accept(bytes, self.queue.limits) {
                state.push(boxed, bytes);
                drop(state);
                self.queue.data_available_cv.notify_one();
                return Ok(());
            }
            state = self.queue.wait_space(state);
        }
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "inspected by writer unit tests"))]
    pub(super) fn stats(&self) -> QueueStats {
        let state = self.queue.lock_state();
        QueueStats {
            len: state.queue.len(),
            queued_bytes: state.queued_bytes,
            peak_len: state.peak_len,
            peak_bytes: state.peak_bytes,
        }
    }
}

impl Drop for QueueSender {
    fn drop(&mut self) {
        let mut state = self.queue.lock_state();
        state.closed_by_senders = true;
        drop(state);
        self.queue.data_available_cv.notify_all();
    }
}

pub(super) struct QueueReceiver {
    queue: Arc<BoundedQueue>,
}

impl QueueReceiver {
    pub(super) fn recv_batch_blocking(&self, batch: &mut Vec<WriteMsg>, max_batch: usize) -> bool {
        let mut state = self.queue.lock_state();
        while state.queue.is_empty() {
            if state.closed_by_senders {
                return false;
            }
            state = self.queue.wait_data(state);
        }
        state.pop_batch(batch, max_batch);
        drop(state);
        self.queue.space_available_cv.notify_all();
        self.queue.space_available_notify.notify_waiters();
        true
    }
}

impl Drop for QueueReceiver {
    fn drop(&mut self) {
        let mut state = self.queue.lock_state();
        state.closed_by_receiver = true;
        state.queue.clear();
        state.queued_bytes = 0;
        drop(state);
        self.queue.space_available_cv.notify_all();
        self.queue.space_available_notify.notify_waiters();
    }
}

pub(super) fn channel(limits: QueueLimits) -> (QueueSender, QueueReceiver) {
    let queue = Arc::new(BoundedQueue {
        limits,
        state: Mutex::new(QueueState::new()),
        data_available_cv: Condvar::new(),
        space_available_cv: Condvar::new(),
        space_available_notify: Notify::new(),
    });
    (QueueSender { queue: Arc::clone(&queue) }, QueueReceiver { queue })
}

pub(super) fn estimated_msg_bytes(msg: &WriteMsg) -> usize {
    let heap = match msg {
        WriteMsg::Replace { key, value, alias } => {
            estimated_replace_bytes(key, value, alias.as_deref())
        }
        WriteMsg::SideEffectsUpload { key, cache_key, current_files, .. } => key
            .len()
            .saturating_add(cache_key.len())
            .saturating_add(estimated_files_bytes(current_files)),
        WriteMsg::RemoteSideEffects { key, cache_key, diff } => key
            .len()
            .saturating_add(cache_key.len())
            .saturating_add(estimated_diff_bytes(diff)),
        WriteMsg::ReadFilePaths { key, .. } => key.len(),
        WriteMsg::InvalidateSideEffects { key, cache_key, .. } => {
            key.len().saturating_add(cache_key.len())
        }
        WriteMsg::QuarantineRemoteSideEffects { key, channel, envelope_digest } => key
            .len()
            .saturating_add(channel.len())
            .saturating_add(envelope_digest.len()),
        WriteMsg::Alias { alias, target } => alias.len().saturating_add(target.len()),
    };
    size_of::<WriteMsg>().saturating_add(heap)
}

fn estimated_replace_bytes(key: &str, value: &PackageFilesIndex, alias: Option<&str>) -> usize {
    let manifest = value.manifest
        .as_ref()
        .map(estimated_json_bytes)
        .unwrap_or(0);
    let side_effects = value.side_effects
        .as_ref()
        .map(estimated_side_effects_bytes)
        .unwrap_or(0);
    let quarantine = value.remote_side_effects_quarantine
        .as_ref()
        .map(estimated_quarantine_bytes)
        .unwrap_or(0);
    let tar_integrity = value.tar_integrity
        .as_ref()
        .map(String::len)
        .unwrap_or(0);
    let alias_len = alias.map(str::len).unwrap_or(0);
    key.len()
        .saturating_add(alias_len)
        .saturating_add(value.algo.len())
        .saturating_add(tar_integrity)
        .saturating_add(manifest)
        .saturating_add(estimated_files_bytes(&value.files))
        .saturating_add(side_effects)
        .saturating_add(quarantine)
}

fn estimated_files_bytes(files: &HashMap<String, CafsFileInfo>) -> usize {
    files
        .iter()
        .fold(0usize, |total, (path, info)| {
            total
                .saturating_add(FILE_ENTRY_OVERHEAD)
                .saturating_add(path.len())
                .saturating_add(info.digest.len())
        })
}

fn estimated_side_effects_bytes(side_effects: &HashMap<String, SideEffectsDiff>) -> usize {
    side_effects
        .iter()
        .fold(0usize, |total, (cache_key, diff)| {
            total
                .saturating_add(size_of::<(String, SideEffectsDiff)>())
                .saturating_add(cache_key.len())
                .saturating_add(estimated_diff_bytes(diff))
        })
}

fn estimated_diff_bytes(diff: &SideEffectsDiff) -> usize {
    let added = diff.added
        .as_ref()
        .map(estimated_files_bytes)
        .unwrap_or(0);
    let deleted = diff.deleted
        .as_deref()
        .map(estimated_string_slice_bytes)
        .unwrap_or(0);
    let remote_origin = diff.remote_origin
        .as_ref()
        .map(|origin| {
            size_of::<RemoteSideEffectsOrigin>()
                .saturating_add(origin.channel.len())
                .saturating_add(origin.signer_key_id.len())
                .saturating_add(origin.verification.len())
        })
        .unwrap_or(0);
    added.saturating_add(deleted).saturating_add(remote_origin)
}

fn estimated_quarantine_bytes(quarantine: &HashMap<String, Vec<String>>) -> usize {
    quarantine
        .iter()
        .fold(0usize, |total, (channel, digests)| {
            total
                .saturating_add(size_of::<(String, Vec<String>)>())
                .saturating_add(channel.len())
                .saturating_add(estimated_string_slice_bytes(digests))
        })
}

fn estimated_string_slice_bytes(items: &[String]) -> usize {
    items
        .iter()
        .fold(0usize, |total, item| {
            total
                .saturating_add(size_of::<String>())
                .saturating_add(item.len())
        })
}

fn estimated_json_bytes(root: &serde_json::Value) -> usize {
    let mut total = JSON_NODE_OVERHEAD;
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node {
            serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            }
            serde_json::Value::String(text) => {
                total = total.saturating_add(text.len());
            }
            serde_json::Value::Array(items) => {
                total = total.saturating_add(items.len().saturating_mul(JSON_NODE_OVERHEAD));
                stack.extend(items);
            }
            serde_json::Value::Object(map) => {
                total = total.saturating_add(map.len().saturating_mul(JSON_MAP_ENTRY_OVERHEAD));
                total = map
                    .keys()
                    .fold(total, |acc, key| acc.saturating_add(key.len()));
                stack.extend(map.values());
            }
        }
    }
    total
}
