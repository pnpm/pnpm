mod hosted_backend;

use super::{
    BlobWrite,
    CachedDocument,
    DocumentStamp,
    DocumentWrite,
    Ecosystem,
    GetRange,
    HostedBackend,
    HostedDocumentForUpdate,
    HostedDocumentVersion,
    RangedBlob,
    StoredArchive,
    atomic_write::create_tmp_file,
    layout::{
        ARCHIVES_DIR,
        BLOBS_DIR,
        DOCUMENT_FILE,
        PACKAGES_DIR,
        blob_segment,
        package_segments,
    },
    streaming,
    unique_tmp_path,
    write_atomic,
    write_atomic_new,
};
use async_trait::async_trait;
use axum::body::Body;
use futures_util::{
    StreamExt,
    stream,
    stream::BoxStream,
};
use pnpr_error::{
    RegistryError,
    Result,
};
use pnpr_package_name::CanonicalPackageName;
use std::{
    io::{
        ErrorKind,
        SeekFrom,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
    time::{
        Duration,
        SystemTime,
    },
};
use tokio::{
    fs,
    io::{
        AsyncReadExt,
        AsyncSeekExt,
    },
};

/// One on-disk store rooted at a single directory, laid out as
/// [`crate::layout`] describes.
#[derive(Debug, Clone)]
pub(super) struct Store {
    pub(super) root: PathBuf,
    pub(super) ecosystem: Ecosystem,
    /// Serializes the read-compare-write of a record against every other
    /// write to it, removals included. One process owns this store, so an
    /// in-process lock is the whole of the compare-and-set the object-store
    /// backend gets from an `ETag`.
    pub(super) record_write_lock: Arc<tokio::sync::Mutex<()>>,
}

impl Store {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            ecosystem: Ecosystem::Npm,
            record_write_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// A disposable store rooted at a sub-path of this one. Used to give a
    /// private `/~<name>/` route its own cache namespace so its documents
    /// and blobs never collide with the public mirror or another upstream.
    pub(super) fn namespaced(&self, prefix: &str) -> Store {
        let mut root = self.root.clone();
        root.extend(
            prefix
                .split('/')
                .filter(|segment| !segment.is_empty()),
        );
        Store {
            root,
            ecosystem: self.ecosystem,
            record_write_lock: Arc::clone(&self.record_write_lock),
        }
    }

    pub(super) fn with_ecosystem(&self, ecosystem: Ecosystem) -> Store {
        Store {
            root: self.root.clone(),
            ecosystem,
            record_write_lock: Arc::clone(&self.record_write_lock),
        }
    }

    pub(super) async fn read_document_entry(
        &self,
        name: &CanonicalPackageName,
        ttl: Duration,
    ) -> Result<Option<CachedDocument>> {
        let path = self.document_path(name);
        let metadata = match fs::metadata(&path).await {
            Ok(m) => m,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let mtime = metadata.modified().map_err(RegistryError::Io)?;
        let age = SystemTime::now().duration_since(mtime).unwrap_or(Duration::ZERO);
        if age <= ttl {
            // Fresh: read the body and serve it.
            Ok(Some(CachedDocument::Fresh(fs::read(&path).await?)))
        } else {
            // Stale: treated as a miss so the caller refetches from the upstream
            // (there is no conditional revalidation), so the body isn't read here.
            Ok(Some(CachedDocument::Stale))
        }
    }

    pub(super) async fn document_stamp(
        &self,
        name: &CanonicalPackageName,
    ) -> Result<Option<DocumentStamp>> {
        match fs::metadata(self.document_path(name)).await {
            Ok(metadata) => Ok(Some(DocumentStamp {
                modified: metadata.modified().map_err(RegistryError::Io)?,
                size: metadata.len(),
            })),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    pub(super) async fn read_document_any_age(
        &self,
        name: &CanonicalPackageName,
    ) -> Result<Option<Vec<u8>>> {
        let path = self.document_path(name);
        match fs::read(&path).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    pub(super) async fn write_document(
        &self,
        name: &CanonicalPackageName,
        bytes: &[u8],
    ) -> Result<()> {
        let path = self.document_path(name);
        write_atomic(&path, bytes).await
    }

    pub(super) async fn open_blob(
        &self,
        name: &CanonicalPackageName,
        filename: &str,
    ) -> Result<Option<(fs::File, u64)>> {
        let path = self.blob_path(name, filename);
        let file = match fs::File::open(&path).await {
            Ok(f) => f,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let package_dir = self.package_dir(name);
                match fs::metadata(&package_dir).await {
                    Ok(meta) if meta.is_dir() => return Ok(None),
                    Ok(_) => {
                        return Err(std::io::Error::new(
                            ErrorKind::NotADirectory,
                            format!(
                                "package storage path is not a directory: {}",
                                package_dir.display(),
                            ),
                        )
                        .into());
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
                    Err(err) => return Err(err.into()),
                }
            }
            Err(err) => return Err(err.into()),
        };
        let len = file.metadata().await?.len();
        Ok(Some((file, len)))
    }

    pub(super) async fn open_blob_tmp(
        &self,
        name: &CanonicalPackageName,
        filename: &str,
    ) -> Result<BlobWrite> {
        let final_path = self.blob_path(name, filename);
        self.open_blob_tmp_at(final_path).await
    }

    pub(super) async fn open_blob_tmp_at(&self, final_path: PathBuf) -> Result<BlobWrite> {
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent).await?;
        }
        let (file, tmp_path) = create_tmp_file(&final_path).await?;
        Ok(BlobWrite { file: Some(file), tmp_path: Some(tmp_path), final_path })
    }

    /// Remove the entire package directory. Returns `Ok(false)` if it
    /// didn't exist (treat as a no-op success, matching what verdaccio
    /// does on a duplicate DELETE).
    pub(super) async fn remove_package(&self, name: &CanonicalPackageName) -> Result<bool> {
        let dir = self.package_dir(name);
        match fs::remove_dir_all(&dir).await {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    /// Remove a single blob file. Returns `Ok(false)` when the file
    /// is already gone; the pnpm unpublish flow always issues a DELETE
    /// after the document-update PUT, and a benign 404 here would
    /// surface as a real error to the caller.
    pub(super) async fn remove_blob(
        &self,
        name: &CanonicalPackageName,
        filename: &str,
    ) -> Result<bool> {
        match fs::remove_file(self.blob_path(name, filename)).await {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    pub(super) fn package_dir(&self, name: &CanonicalPackageName) -> PathBuf {
        let mut dir = self.root.join(PACKAGES_DIR);
        dir.extend(package_segments(name.ecosystem(), name.as_str()));
        dir
    }

    /// Where the hosted archive stored under `key` is.
    pub(super) fn archive_path(&self, key: &str) -> PathBuf {
        let mut path = self.root.clone();
        path.extend(crate::layout::archive_object_path(key).split('/'));
        path
    }

    pub(super) fn document_path(&self, name: &CanonicalPackageName) -> PathBuf {
        self.package_dir(name).join(DOCUMENT_FILE)
    }

    pub(super) fn blob_path(&self, name: &CanonicalPackageName, filename: &str) -> PathBuf {
        self.package_dir(name)
            .join(BLOBS_DIR)
            .join(blob_segment(name.as_str(), filename))
    }

    /// A record's path. The namespace's and key's `/` separators become path
    /// components, so neither rides into a path as one string on a platform
    /// that would read it differently.
    pub(super) fn record_path(&self, namespace: &str, key: &str) -> PathBuf {
        let mut path = self.root.clone();
        path.extend(namespace.split('/'));
        path.extend(key.split('/'));
        path
    }

    pub(super) async fn read_record(&self, namespace: &str, key: &str) -> Result<Option<Vec<u8>>> {
        match fs::read(self.record_path(namespace, key)).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    pub(super) async fn has_any_record(&self, namespace: &str) -> Result<bool> {
        let mut root = self.root.clone();
        root.extend(namespace.split('/'));
        let mut pending = vec![root];
        while let Some(dir) = pending.pop() {
            let Some(mut entries) = read_dir_if_present(&dir).await? else {
                continue;
            };
            while let Some(entry) = entries.next_entry().await? {
                if entry.file_type().await?.is_dir() {
                    pending.push(entry.path());
                } else {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(super) async fn create_record(
        &self,
        namespace: &str,
        key: &str,
        bytes: &[u8],
    ) -> Result<bool> {
        match write_atomic_new(&self.record_path(namespace, key), bytes).await {
            Ok(()) => Ok(true),
            Err(RegistryError::Io(err)) if err.kind() == ErrorKind::AlreadyExists => Ok(false),
            Err(err) => Err(err),
        }
    }

    pub(super) async fn replace_record_if_current(
        &self,
        namespace: &str,
        key: &str,
        expected: &[u8],
        bytes: &[u8],
    ) -> Result<DocumentWrite> {
        let _guard = self.record_write_lock.lock().await;
        if self.read_record(namespace, key).await?.as_deref() != Some(expected) {
            return Ok(DocumentWrite::Conflict);
        }
        write_atomic(&self.record_path(namespace, key), bytes).await?;
        Ok(DocumentWrite::Written)
    }

    /// Under the record-write lock, so a removal cannot land between a
    /// conditional replace's comparison and its write and see the record it
    /// deleted written back.
    pub(super) async fn remove_record(&self, namespace: &str, key: &str) -> Result<bool> {
        let _guard = self.record_write_lock.lock().await;
        match fs::remove_file(self.record_path(namespace, key)).await {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    pub(super) async fn list_record_keys(&self, namespace: &str) -> Result<Vec<String>> {
        let mut root = self.root.clone();
        root.extend(namespace.split('/'));
        let mut keys = Vec::new();
        let mut pending = vec![(root, String::new())];
        while let Some((dir, prefix)) = pending.pop() {
            let Some(mut entries) = read_dir_if_present(&dir).await? else {
                continue;
            };
            while let Some(entry) = entries.next_entry().await? {
                let key = record_key(&prefix, &entry.file_name());
                if entry.file_type().await?.is_dir() {
                    pending.push((entry.path(), key));
                } else {
                    keys.push(key);
                }
            }
        }
        Ok(keys)
    }
}

/// A record key from the walk's directory prefix and one entry name.
pub(super) fn record_key(prefix: &str, name: &std::ffi::OsStr) -> String {
    let name = name.to_string_lossy();
    if prefix.is_empty() { name.into_owned() } else { format!("{prefix}/{name}") }
}

/// The directory's entries, or `None` when the directory does not exist.
pub(crate) async fn read_dir_if_present(dir: &Path) -> Result<Option<fs::ReadDir>> {
    match fs::read_dir(dir).await {
        Ok(entries) => Ok(Some(entries)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}
