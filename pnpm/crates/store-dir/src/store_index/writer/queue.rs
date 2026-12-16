use super::WriteMsg;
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

const ESTIMATED_FILE_ENTRY_BYTES: usize = 256;
const ESTIMATED_SIDE_EFFECT_ENTRY_BYTES: usize = 256;
const ESTIMATED_DELETED_PATH_BYTES: usize = 64;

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
        WriteMsg::Replace { key, value } => estimated_replace_bytes(key, value),
        WriteMsg::SideEffectsUpload { key, cache_key, current_files, .. } => key
            .len()
            .saturating_add(cache_key.len())
            .saturating_add(current_files.len().saturating_mul(ESTIMATED_FILE_ENTRY_BYTES)),
        WriteMsg::RemoteSideEffects { key, cache_key, diff } => {
            estimated_remote_diff_bytes(key, cache_key, diff)
        }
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

fn estimated_replace_bytes(key: &str, value: &super::PackageFilesIndex) -> usize {
    let files = value.files.len().saturating_mul(ESTIMATED_FILE_ENTRY_BYTES);
    let side_effects = value.side_effects
        .as_ref()
        .map_or(0, HashMap::len)
        .saturating_mul(ESTIMATED_SIDE_EFFECT_ENTRY_BYTES);
    let tar_integrity = value.tar_integrity.as_ref().map_or(0, String::len);
    key.len()
        .saturating_add(value.algo.len())
        .saturating_add(tar_integrity)
        .saturating_add(files)
        .saturating_add(side_effects)
}

fn estimated_remote_diff_bytes(key: &str, cache_key: &str, diff: &super::SideEffectsDiff) -> usize {
    let added = diff.added
        .as_ref()
        .map_or(0, HashMap::len)
        .saturating_mul(ESTIMATED_FILE_ENTRY_BYTES);
    let deleted = diff.deleted
        .as_ref()
        .map_or(0, Vec::len)
        .saturating_mul(ESTIMATED_DELETED_PATH_BYTES);
    key.len()
        .saturating_add(cache_key.len())
        .saturating_add(added)
        .saturating_add(deleted)
}
