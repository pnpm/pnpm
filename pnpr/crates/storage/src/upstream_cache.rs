pub use purged::PURGED_UPSTREAM_DIR;
pub(crate) use purged::PurgedUpstreamPackages;

mod purged;

use super::{
    BlobWrite,
    CachedDocument,
    DocumentStamp,
    Storage,
    write_atomic,
};
use pnpr_error::{
    RegistryError,
    Result,
};
use pnpr_package_name::CanonicalPackageName;
use std::{
    io::ErrorKind,
    time::{
        Duration,
        SystemTime,
    },
};
use tokio::fs;

const FETCH_TIME_FILE: &str = "fetched-at.json";
const DIST_TAG_HISTORY_FILE: &str = "dist-tag-history.json";

impl Storage {
    pub async fn read_upstream_document(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        ttl: Duration,
    ) -> Result<Option<Vec<u8>>> {
        if self.fresh_upstream_document_stamp(namespace, name, ttl).await?.is_none() {
            return Ok(None);
        }
        let bytes = self.cached.namespaced(namespace).read_document_any_age(name).await?;
        if bytes.is_some() && self.is_upstream_package_purged(namespace, name).await? {
            return Ok(None);
        }
        Ok(bytes)
    }

    /// The content stamp while the upstream fetch, rather than a local rewrite, is fresh.
    pub async fn fresh_upstream_document_stamp(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        ttl: Duration,
    ) -> Result<Option<DocumentStamp>> {
        let Some(stamp) = self.upstream_document_stamp(namespace, name).await? else {
            return Ok(None);
        };
        let fetched = self.upstream_document_fetched_at(namespace, name, stamp).await?;
        Ok((SystemTime::now().duration_since(fetched).unwrap_or(Duration::ZERO) <= ttl).then_some(
            stamp,
        ))
    }

    /// When the document with `stamp` was fetched from the upstream. A local
    /// rewrite changes the stamp but not this time.
    pub async fn upstream_document_fetched_at(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        stamp: DocumentStamp,
    ) -> Result<SystemTime> {
        let store = self.cached.namespaced(namespace);
        match fs::read(store.package_dir(name).join(FETCH_TIME_FILE)).await {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(stamp.modified),
            Err(err) => Err(err.into()),
        }
    }

    pub async fn upstream_document_stamp(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
    ) -> Result<Option<DocumentStamp>> {
        if self.is_upstream_package_purged(namespace, name).await? {
            return Ok(None);
        }
        self.cached.namespaced(namespace).document_stamp(name).await
    }

    pub async fn read_upstream_document_any(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
    ) -> Result<Option<Vec<u8>>> {
        if self.is_upstream_package_purged(namespace, name).await? {
            return Ok(None);
        }
        match self.cached.namespaced(namespace).read_document_entry(name, Duration::MAX).await? {
            Some(CachedDocument::Fresh(bytes)) => Ok(Some(bytes)),
            Some(CachedDocument::Stale) | None => Ok(None),
        }
    }

    pub async fn write_upstream_document(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        bytes: &[u8],
    ) -> Result<()> {
        let store = self.cached.namespaced(namespace);
        store.write_document(name, bytes).await?;
        match fs::remove_file(store.package_dir(name).join(FETCH_TIME_FILE)).await {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        self.clear_upstream_package_purged(namespace, name).await
    }

    /// Rewrite local metadata without extending the upstream freshness window.
    /// The caller serializes this with upstream refreshes and removals.
    pub async fn update_upstream_document(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        bytes: &[u8],
    ) -> Result<()> {
        if self.is_upstream_package_purged(namespace, name).await? {
            return Err(std::io::Error::new(
                ErrorKind::NotFound,
                format!("cached metadata for {} does not exist", name.as_str()),
            )
            .into());
        }
        let store = self.cached.namespaced(namespace);
        let stamp = store
            .document_stamp(name)
            .await?
            .ok_or_else(|| {
                std::io::Error::new(
                    ErrorKind::NotFound,
                    format!("cached metadata for {} does not exist", name.as_str()),
                )
            })?;
        let path = store.package_dir(name).join(FETCH_TIME_FILE);
        match super::write_atomic_new(&path, &serde_json::to_vec(&stamp.modified)?).await {
            Ok(()) => {}
            Err(RegistryError::Io(err)) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
        store.write_document(name, bytes).await
    }

    /// The dist-tag history pnpr recorded for a cached upstream package, as
    /// [`Self::write_dist_tag_history`] stored it.
    pub async fn read_dist_tag_history(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
    ) -> Result<Option<Vec<u8>>> {
        let path = self.cached
            .namespaced(namespace)
            .package_dir(name)
            .join(DIST_TAG_HISTORY_FILE);
        match fs::read(path).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Store the dist-tag history of a cached upstream package beside its
    /// document. The history is removed with the package, and is written
    /// only while its document is cached, so it never recreates a removed
    /// package. The caller serializes this with refreshes and removals.
    pub async fn write_dist_tag_history(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        bytes: &[u8],
    ) -> Result<()> {
        if self.upstream_document_stamp(namespace, name).await?.is_none() {
            return Ok(());
        }
        let path = self.cached
            .namespaced(namespace)
            .package_dir(name)
            .join(DIST_TAG_HISTORY_FILE);
        write_atomic(&path, bytes).await
    }

    pub async fn remove_upstream_package(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
    ) -> Result<bool> {
        let removed = self.cached.namespaced(namespace).remove_package(name).await?;
        self.clear_upstream_package_purged(namespace, name).await?;
        Ok(removed)
    }

    pub async fn is_upstream_package_purged(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
    ) -> Result<bool> {
        self.purged_upstream.is_purged(&self.cached, namespace, name).await
    }

    pub async fn mark_upstream_package_purged(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
    ) -> Result<()> {
        self.purged_upstream.mark_purged(&self.cached, namespace, name).await
    }

    pub async fn clear_upstream_package_purged(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
    ) -> Result<()> {
        self.purged_upstream.clear_purged(&self.cached, namespace, name).await
    }

    pub async fn remove_upstream_blob(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        filename: &str,
    ) -> Result<bool> {
        self.cached.namespaced(namespace).remove_blob(name, filename).await
    }

    pub async fn open_upstream_blob_tmp(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        filename: &str,
    ) -> Result<BlobWrite> {
        self.cached.namespaced(namespace).open_blob_tmp(name, filename).await
    }

    pub async fn open_upstream_blob(
        &self,
        namespace: &str,
        name: &CanonicalPackageName,
        filename: &str,
    ) -> Result<Option<(fs::File, u64)>> {
        if self.is_upstream_package_purged(namespace, name).await? {
            return Ok(None);
        }
        self.cached.namespaced(namespace).open_blob(name, filename).await
    }
}

#[cfg(test)]
mod tests;
