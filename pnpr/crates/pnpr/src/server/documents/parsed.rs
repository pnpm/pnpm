//! Hosted documents kept parsed at the generation they were read at.

use super::HostedDocument;
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_registry::Ecosystem;
use pnpr_storage::{
    BoundedCache,
    database::PackageView,
};
use std::{
    any::Any,
    sync::{
        Arc,
        Mutex,
        PoisonError,
    },
};

/// Estimated bytes of parsed documents kept in memory.
const PARSED_BUDGET: usize = 64 * 1024 * 1024;
/// A parsed document's estimated size per byte of its JSON. An image document
/// with 5,000 manifests and 5,000 tags measured 1.7.
const PARSED_BYTES_PER_SOURCE_BYTE: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DocumentKey {
    ecosystem: Ecosystem,
    namespace: String,
    name: String,
}

type ParsedEntry = (u64, Arc<dyn Any + Send + Sync>);

/// Parsed hosted documents, each keyed by its package and valid only at the
/// generation it was parsed from. A read that sees a newer generation parses
/// again, so an entry never outlives the document it came from.
#[derive(Default)]
pub(in super::super) struct ParsedDocuments {
    cache: Mutex<BoundedCache<DocumentKey, ParsedEntry>>,
}

impl ParsedDocuments {
    /// The parsed form of `view`, the document of `name`.
    pub(in super::super) fn parse<Document: HostedDocument>(
        &self,
        name: &CanonicalPackageName,
        view: &PackageView,
    ) -> Result<Arc<Document>, RegistryError> {
        let key = DocumentKey {
            ecosystem: Document::ECOSYSTEM,
            namespace: view.generation.namespace.clone(),
            name: name.as_str().to_owned(),
        };
        if let Some(document) = self.cached(&key, view.generation.value) {
            return Ok(document);
        }
        let document = Arc::new(Document::parse(&view.bytes).map_err(RegistryError::Json)?);
        let displaced = self.store(key, view, Arc::clone(&document) as _);
        // Freeing a large document takes time, so it happens outside the lock
        // that reads of every other package wait on.
        drop(displaced);
        Ok(document)
    }

    fn store(
        &self,
        key: DocumentKey,
        view: &PackageView,
        document: Arc<dyn Any + Send + Sync>,
    ) -> Vec<ParsedEntry> {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        // A concurrent read of a later generation may have stored it already.
        if cache
            .get(&key)
            .is_some_and(|(cached, _)| *cached >= view.generation.value)
        {
            return Vec::new();
        }
        let weight = view.bytes.len().saturating_mul(PARSED_BYTES_PER_SOURCE_BYTE);
        cache.insert(key, (view.generation.value, document), weight, PARSED_BUDGET)
    }

    fn cached<Document: HostedDocument>(
        &self,
        key: &DocumentKey,
        generation: u64,
    ) -> Option<Arc<Document>> {
        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let (cached, document) = cache.get(key)?;
        if *cached != generation {
            return None;
        }
        Arc::clone(document).downcast().ok()
    }
}

#[cfg(test)]
#[path = "parsed_tests.rs"]
mod tests;
