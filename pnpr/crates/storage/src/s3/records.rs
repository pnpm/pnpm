use super::S3Store;
use crate::{
    DocumentWrite,
    RecordReader,
};
use futures_util::{
    StreamExt,
    TryStreamExt as _,
};
use object_store::{
    ObjectStoreExt,
    PutMode,
    PutOptions,
    PutPayload,
    UpdateVersion,
    path::Path as ObjectPath,
};
use pnpr_error::Result;
use tokio_util::io::{
    StreamReader,
    SyncIoBridge,
};

impl S3Store {
    // Records (see `storage::Storage` for the namespaces and the layout
    // contract shared with the fs backend).

    pub async fn read_record(&self, namespace: &str, key: &str) -> Result<Option<Vec<u8>>> {
        match self.store.get(&self.record_key(namespace, key)).await {
            Ok(result) => {
                let bytes = result.bytes().await?;
                Ok(Some(bytes.to_vec()))
            }
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    pub async fn open_record(&self, namespace: &str, key: &str) -> Result<Option<RecordReader>> {
        let result = match self.store.get(&self.record_key(namespace, key)).await {
            Ok(result) => result,
            Err(object_store::Error::NotFound { .. }) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let chunks = result.into_stream().map_err(std::io::Error::other);
        Ok(Some(Box::new(SyncIoBridge::new(StreamReader::new(chunks)))))
    }

    pub async fn create_record(&self, namespace: &str, key: &str, bytes: &[u8]) -> Result<bool> {
        match self.store.put_opts(
            &self.record_key(namespace, key),
            PutPayload::from(bytes.to_vec()),
            PutOptions { mode: PutMode::Create, ..PutOptions::default() },
        )
        .await
        {
            Ok(_) => Ok(true),
            Err(
                object_store::Error::AlreadyExists { .. }
                | object_store::Error::Precondition { .. },
            ) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    /// Rewrite a record under `If-Match` on the version the caller read, so
    /// only one replica can claim a record whose copy is current. The bytes
    /// are compared as well: a rewrite the caller computed from something
    /// other than what the bucket holds is a conflict even where the version
    /// still matches.
    pub async fn replace_record_if_current(
        &self,
        namespace: &str,
        key: &str,
        expected: &[u8],
        bytes: &[u8],
    ) -> Result<DocumentWrite> {
        let key = self.record_key(namespace, key);
        let result = match self.store.get(&key).await {
            Ok(result) => result,
            // Gone: an approval that finished, or a rejection. A store that
            // failed for any other reason is an error, not a conflict.
            Err(object_store::Error::NotFound { .. }) => return Ok(DocumentWrite::Conflict),
            Err(err) => return Err(err.into()),
        };
        let version = UpdateVersion {
            e_tag: result.meta.e_tag.clone(),
            version: result.meta.version.clone(),
        };
        if result.bytes().await?.as_ref() != expected {
            return Ok(DocumentWrite::Conflict);
        }
        match self.store.put_opts(
            &key,
            PutPayload::from(bytes.to_vec()),
            PutOptions { mode: PutMode::Update(version), ..PutOptions::default() },
        )
        .await
        {
            Ok(_) => Ok(DocumentWrite::Written),
            Err(
                object_store::Error::AlreadyExists { .. }
                | object_store::Error::NotFound { .. }
                | object_store::Error::Precondition { .. },
            ) => Ok(DocumentWrite::Conflict),
            Err(err) => Err(err.into()),
        }
    }

    pub async fn remove_record(&self, namespace: &str, key: &str) -> Result<bool> {
        match self.store.delete(&self.record_key(namespace, key)).await {
            Ok(()) => Ok(true),
            Err(object_store::Error::NotFound { .. }) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    pub async fn has_any_record(&self, namespace: &str) -> Result<bool> {
        let scope = format!("{}{namespace}/", self.prefix);
        let prefix = ObjectPath::from(scope.as_str());
        let mut listing = self.store.list(Some(&prefix));
        while let Some(meta) = listing.next().await {
            let meta = meta?;
            if !meta.location.as_ref().ends_with('/')
                && meta.location.as_ref().starts_with(prefix.as_ref())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub async fn list_record_keys(&self, namespace: &str) -> Result<Vec<String>> {
        let scope = format!("{}{namespace}/", self.prefix);
        let mut listing = self.store.list(Some(&ObjectPath::from(scope.as_str())));
        let mut keys = Vec::new();
        while let Some(meta) = listing.next().await {
            let meta = meta?;
            if meta.location.as_ref().ends_with('/') {
                continue;
            }
            // `ObjectPath` normalizes what it is built from, so compare
            // against the same normalization rather than the raw prefix.
            let Some(key) = meta.location
                .as_ref()
                .strip_prefix(ObjectPath::from(scope.as_str()).as_ref())
            else {
                continue;
            };
            keys.push(key.trim_start_matches('/').to_string());
        }
        Ok(keys)
    }

    fn record_key(&self, namespace: &str, key: &str) -> ObjectPath {
        ObjectPath::from(format!("{}{namespace}/{key}", self.prefix))
    }
}
