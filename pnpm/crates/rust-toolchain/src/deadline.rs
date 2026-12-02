use crate::RustToolchainError;
use std::{
    future::Future,
    time::Duration,
};

#[derive(Clone, Copy)]
pub(crate) struct DownloadDeadline {
    at: tokio::time::Instant,
    timeout: Duration,
}

impl DownloadDeadline {
    pub(crate) fn after(timeout: Duration) -> Self {
        Self { at: tokio::time::Instant::now() + timeout, timeout }
    }
}

pub(crate) async fn with_download_deadline<Output>(
    url: &str,
    deadline: DownloadDeadline,
    request: impl Future<Output = Result<Output, RustToolchainError>>,
) -> Result<Output, RustToolchainError> {
    match tokio::time::timeout_at(deadline.at, request).await {
        Ok(result) => result,
        Err(_) => Err(RustToolchainError::DownloadTimedOut {
            url: url.to_string(),
            timeout: deadline.timeout,
        }),
    }
}
