//! Coordination for tests that exercise real Windows filesystem retries.

use std::{
    collections::{
        HashMap,
        hash_map::Entry,
    },
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        LazyLock,
        Mutex,
        PoisonError,
    },
};

type Observer = Arc<Mutex<Box<dyn FnMut(&io::Result<()>) + Send>>>;

static OBSERVERS: LazyLock<Mutex<HashMap<PathBuf, Observer>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Observe completed filesystem attempts against exactly `path` while
/// `operation` runs: a removal of `path`, a rename onto it, or a directory
/// link created at it.
///
/// The observer runs synchronously after the real filesystem call, including
/// attempts on worker threads. It may replace what occupies `path`, which is
/// how a competing writer is simulated, but it must not call an observed
/// operation on `path` itself or wait for another observer to run.
/// Registration is removed when the operation returns or unwinds.
#[expect(
    clippy::missing_panics_doc,
    reason = "only tests call this, and a second observer for a path is a bug in the test"
)]
pub fn with_retry_observer<Output>(
    path: PathBuf,
    observer: impl FnMut(&io::Result<()>) + Send + 'static,
    operation: impl FnOnce() -> Output,
) -> Output {
    {
        let mut observers = OBSERVERS.lock().unwrap_or_else(PoisonError::into_inner);
        match observers.entry(path.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(Arc::new(Mutex::new(Box::new(observer))));
            }
            Entry::Occupied(_) => panic!("a retry observer is already registered for {path:?}"),
        }
    }
    let _registration = Registration(path);
    operation()
}

struct Registration(PathBuf);

impl Drop for Registration {
    fn drop(&mut self) {
        let observer = OBSERVERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
        drop(observer);
    }
}

#[cfg(test)]
mod tests;

pub(crate) fn notify_attempt(path: &Path, result: &io::Result<()>) {
    let observer = OBSERVERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(path)
        .map(Arc::clone);
    if let Some(observer) = observer {
        observer.lock().unwrap_or_else(PoisonError::into_inner)(result);
    }
}
