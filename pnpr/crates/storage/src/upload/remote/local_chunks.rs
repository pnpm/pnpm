//! The copies a replica keeps of the chunks it committed, so completing an
//! upload on that replica reads them from disk rather than downloading them
//! back. A chunk id names one commit's bytes, so a copy never changes once
//! written.

use super::RemoteUploadStore;
use pnpr_error::Result;
use std::{
    io::ErrorKind,
    path::PathBuf,
};
use tokio::fs;

impl RemoteUploadStore {
    pub(super) fn local_chunk(&self, id: &str, chunk: &str) -> PathBuf {
        self.scratch.join(format!("{id}-{chunk}"))
    }

    /// Append this replica's copy of `chunk` to `file`, reporting whether it
    /// had one.
    pub(super) async fn copy_local_chunk(
        &self,
        id: &str,
        chunk: &str,
        file: &mut fs::File,
    ) -> Result<bool> {
        match fs::File::open(self.local_chunk(id, chunk)).await {
            Ok(mut local) => {
                tokio::io::copy(&mut local, file).await?;
                Ok(true)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) async fn remove_local_chunks(&self, id: &str, chunks: &[String]) {
        for chunk in chunks {
            let path = self.local_chunk(id, chunk);
            if let Err(error) = fs::remove_file(&path).await
                && error.kind() != ErrorKind::NotFound
            {
                tracing::warn!(%error, path = %path.display(), "failed to remove a local upload chunk");
            }
        }
    }
}
