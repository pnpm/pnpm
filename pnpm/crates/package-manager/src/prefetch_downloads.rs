//! The tarball downloads a resolver prefetch spawned for a run that fetches
//! into the store. A speculative prefetch spawns its downloads detached and
//! reports through the mem cache, where the materialization that follows
//! finds them. A run that materializes nothing has no such pass, so it keeps
//! the download tasks themselves, waits for them, and hears their failures.

use pnpm_tarball::TarballError;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Mutex,
        PoisonError,
    },
};
use tokio::task::JoinHandle;

/// The result of one tracked download.
pub type DownloadOutcome = Result<(), TarballError>;

type HeldDownload = Pin<Box<dyn Future<Output = DownloadOutcome> + Send>>;

#[derive(Default)]
pub struct PrefetchDownloads {
    handles: Mutex<Vec<(String, JoinHandle<DownloadOutcome>)>>,
    held: Mutex<Vec<(String, HeldDownload)>>,
}

impl PrefetchDownloads {
    /// Keep a spawned download, under its tarball URL.
    pub fn track(&self, package_url: String, handle: JoinHandle<DownloadOutcome>) {
        self.handles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((package_url, handle));
    }

    /// Keep a download of a version the resolution policies may still refuse,
    /// under its tarball URL. [`Self::wait`] starts it. A run the policies
    /// fail never waits, so it never makes the request.
    pub fn hold(
        &self,
        package_url: String,
        download: impl Future<Output = DownloadOutcome> + Send + 'static,
    ) {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((package_url, Box::pin(download)));
    }

    fn start_held(&self) {
        let held = std::mem::take(&mut *self.held.lock().unwrap_or_else(PoisonError::into_inner));
        for (package_url, download) in held {
            self.track(package_url, tokio::spawn(download));
        }
    }

    /// Start the held downloads and wait for every download kept so far; the
    /// failures, by tarball URL. Call it once the resolution policies passed.
    ///
    /// # Panics
    ///
    /// Panics if a download task panicked.
    pub async fn wait(&self) -> Vec<(String, TarballError)> {
        self.start_held();
        let mut failed = Vec::new();
        loop {
            let batch =
                std::mem::take(&mut *self.handles.lock().unwrap_or_else(PoisonError::into_inner));
            if batch.is_empty() {
                return failed;
            }
            for (package_url, handle) in batch {
                if let Err(error) = handle.await.expect("tarball download task panicked") {
                    failed.push((package_url, error));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
