//! The hosted document each surface keeps per package, and the publish that
//! records a blob in one.
//!
//! A hosted registry keeps one document per package (an npm packument, a
//! crate's index entries, a Python project's file list) in its metadata,
//! beside the blobs it serves. Publishing a blob and recording it in the
//! document has to be one operation: a blob no document mentions is
//! invisible, and a document entry with no blob behind it is a broken
//! download. [`store_hosted_artifact`] makes it one, through the same commit
//! the npm publish flow uses.

pub(super) use parsed::ParsedDocuments;
pub(super) use slot::{
    SlotAction,
    stage_hosted_slot,
};

mod parsed;
mod slot;

use super::{
    Action,
    AppState,
    Ownership,
    RegistrySource,
    authorize_with_ownership,
    hosted_read_namespace,
    publishing::{
        StagedBase,
        StagedPublish,
        Verification,
        cleanup_tmp_slots,
        commit_publishes,
    },
};
use pnpr_cargo::{
    CRATE_DOCUMENT_FORMAT_VERSION,
    CrateDocument,
};
use pnpr_error::RegistryError;
use pnpr_maven::{
    MAVEN_FORMAT_VERSION,
    MavenDocument,
};
use pnpr_oci::{
    IMAGE_DOCUMENT_FORMAT_VERSION,
    ImageDocument,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_pypi::{
    PROJECT_DOCUMENT_FORMAT_VERSION,
    ProjectDocument,
};
use pnpr_registry::Ecosystem;
use pnpr_storage::{
    BlobId,
    BlobSlot,
    HostedDocumentVersion,
    Storage,
    database::{
        ArtifactBlob,
        BlobLookup,
        HostedLookup,
    },
};
use std::sync::Arc;

/// The per-project document a hosted registry keeps in its document slot: a
/// crate's index entries, a Python project's file list. Read through
/// [`read_hosted_document`] and written through [`store_hosted_artifact`].
pub(super) trait HostedDocument: Sized + Send + Sync + 'static {
    /// The ecosystem whose surface publishes this document.
    const ECOSYSTEM: Ecosystem;
    /// The maximum format version this server build supports.
    const FORMAT_VERSION: u32;
    /// Bytes of heap a parsed document takes per byte of its JSON, rounded
    /// up. Each implementation names the ratio it measured with a counting
    /// allocator on a document of about 1.5 MB.
    const PARSED_BYTES_PER_SOURCE_BYTE: usize;

    fn format_version(&self) -> u32;
    fn empty(name: &str) -> Self;
    fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error>;
    fn to_bytes(&self) -> Vec<u8>;

    /// Take on every entry of `addition` this document does not already have,
    /// and report whether that added anything. Entries already here win:
    /// what was published in the meantime stays, and only what is genuinely
    /// missing is added.
    fn merge(&mut self, addition: Self) -> bool;

    /// What this document records publishes of, each named as the
    /// `package.publish` audit record names it.
    fn releases(&self) -> Vec<String>;

    /// The account IDs that may publish to this package.
    fn owners(&self) -> &[String];
    fn owners_mut(&mut self) -> &mut Vec<String>;
}

/// Where a hosted publish lands, and who publishes it.
pub(super) struct HostedTarget<'target> {
    pub(super) namespace: &'target str,
    /// The hosted registry whose `publish` rule admits [`Self::publisher`].
    pub(super) registry: &'target str,
    pub(super) publisher: &'target Identity,
}

impl HostedDocument for CrateDocument {
    const ECOSYSTEM: Ecosystem = Ecosystem::Cargo;
    const FORMAT_VERSION: u32 = CRATE_DOCUMENT_FORMAT_VERSION;
    /// Measured 3.00, for 1,000 versions with 12 dependencies each.
    const PARSED_BYTES_PER_SOURCE_BYTE: usize = 4;

    fn format_version(&self) -> u32 {
        self.format_version
    }

    fn empty(name: &str) -> Self {
        CrateDocument::new(name.to_owned())
    }

    fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        CrateDocument::parse(bytes)
    }

    fn to_bytes(&self) -> Vec<u8> {
        CrateDocument::to_bytes(self)
    }

    fn releases(&self) -> Vec<String> {
        self.versions
            .iter()
            .map(|entry| entry.vers.clone())
            .collect()
    }

    fn owners(&self) -> &[String] {
        &self.owners
    }

    fn owners_mut(&mut self) -> &mut Vec<String> {
        &mut self.owners
    }

    fn merge(&mut self, addition: Self) -> bool {
        let before = self.versions.len();
        for entry in addition.versions {
            if self.version(&entry.vers).is_some() {
                continue;
            }
            // The document carries the name as first published, not the
            // lowercase key it is stored under.
            if self.versions.is_empty() {
                self.name.clone_from(&entry.name);
            }
            self.versions.push(entry);
            // The crates API reports one description per crate, so the
            // newest publish that landed owns it.
            self.description.clone_from(&addition.description);
        }
        self.versions.len() != before
    }
}

impl HostedDocument for ProjectDocument {
    const ECOSYSTEM: Ecosystem = Ecosystem::Pypi;
    const FORMAT_VERSION: u32 = PROJECT_DOCUMENT_FORMAT_VERSION;
    /// Measured 3.55, for 4,000 files.
    const PARSED_BYTES_PER_SOURCE_BYTE: usize = 4;

    fn format_version(&self) -> u32 {
        self.format_version
    }

    fn empty(name: &str) -> Self {
        ProjectDocument::new(name.to_owned())
    }

    fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        ProjectDocument::parse(bytes)
    }

    fn to_bytes(&self) -> Vec<u8> {
        ProjectDocument::to_bytes(self)
    }

    fn releases(&self) -> Vec<String> {
        self.files
            .iter()
            .map(|file| file.filename.clone())
            .collect()
    }

    fn owners(&self) -> &[String] {
        &self.owners
    }

    fn owners_mut(&mut self) -> &mut Vec<String> {
        &mut self.owners
    }

    fn merge(&mut self, addition: Self) -> bool {
        let before = self.files.len();
        for file in addition.files {
            if self.file(&file.filename).is_some() {
                continue;
            }
            self.files.push(file);
        }
        self.files.len() != before
    }
}

impl HostedDocument for ImageDocument {
    const ECOSYSTEM: Ecosystem = Ecosystem::Oci;
    const FORMAT_VERSION: u32 = IMAGE_DOCUMENT_FORMAT_VERSION;
    /// Measured 1.69, for 5,000 manifests and 5,000 tags.
    const PARSED_BYTES_PER_SOURCE_BYTE: usize = 2;

    fn format_version(&self) -> u32 {
        self.format_version
    }

    fn empty(name: &str) -> Self {
        ImageDocument::new(name.to_owned())
    }

    fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        ImageDocument::parse(bytes)
    }

    fn to_bytes(&self) -> Vec<u8> {
        ImageDocument::to_bytes(self)
    }

    fn releases(&self) -> Vec<String> {
        self.manifests()
            .iter()
            .map(|entry| entry.digest.to_string())
            .collect()
    }

    fn owners(&self) -> &[String] {
        &self.owners
    }

    fn owners_mut(&mut self) -> &mut Vec<String> {
        &mut self.owners
    }

    fn merge(&mut self, addition: Self) -> bool {
        ImageDocument::merge(self, addition)
    }
}

impl HostedDocument for MavenDocument {
    const ECOSYSTEM: Ecosystem = Ecosystem::Maven;
    const FORMAT_VERSION: u32 = MAVEN_FORMAT_VERSION;
    /// Measured 2.07, for 1,000 versions with 4 files each.
    const PARSED_BYTES_PER_SOURCE_BYTE: usize = 3;

    fn format_version(&self) -> u32 {
        self.format_version
    }

    fn empty(name: &str) -> Self {
        MavenDocument::empty(name)
    }

    fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        MavenDocument::parse(bytes)
    }

    fn to_bytes(&self) -> Vec<u8> {
        MavenDocument::to_bytes(self)
    }

    fn releases(&self) -> Vec<String> {
        self.release_versions()
    }

    fn owners(&self) -> &[String] {
        &self.owners
    }

    fn owners_mut(&mut self) -> &mut Vec<String> {
        &mut self.owners
    }

    fn merge(&mut self, addition: Self) -> bool {
        self.merge(addition)
    }
}

/// The hosted document of `key` through `source`'s read gate: `None` when the
/// project is absent (or masked from `identity`). A document already parsed
/// at the generation read is shared, not parsed again.
pub(super) async fn read_hosted_document<Document: HostedDocument>(
    state: &AppState,
    identity: &Identity,
    source: &str,
    key: &CanonicalPackageName,
) -> Result<Option<Arc<Document>>, RegistryError> {
    let namespace = hosted_read_namespace(state, identity, source, key.as_str())?;
    state.inner.storage
        .for_hosted(&namespace, Document::ECOSYSTEM)
        .read_hosted_package_view(key)
        .await?
        .map(|view| state.inner.parsed_documents.parse(key, &view))
        .transpose()
}

/// Look up an entry in `key`'s hosted document through `source`'s read gate,
/// reading the primary when a lagging replica lacks the project or the entry.
pub(super) async fn lookup_in_hosted_document<Document, Found>(
    state: &AppState,
    identity: &Identity,
    source: &str,
    key: &CanonicalPackageName,
    mut select: impl FnMut(&Document) -> Option<Found> + Send + 'static,
) -> Result<HostedLookup<Found>, RegistryError>
where
    Document: HostedDocument,
    Found: Send + 'static,
{
    let namespace = hosted_read_namespace(state, identity, source, key.as_str())?;
    let parsed_documents = Arc::clone(&state.inner.parsed_documents);
    let name = key.clone();
    state.inner.storage
        .for_hosted(&namespace, Document::ECOSYSTEM)
        .lookup_in_hosted_document(key, move |view| {
            let document = parsed_documents.parse::<Document>(&name, view)?;
            Ok(select(&document))
        })
        .await
}

/// Publish one blob: store `bytes` as `filename` under `key` in the hosted
/// `namespace` and record `addition` (the document holding just that
/// blob's entry) in the project's document, as one commit.
///
/// Writers of the same key on this instance are serialized by the package
/// lock; `refuse` rejects a document the publish must not land on (an entry
/// already present) before anything is written. Across instances the blob's
/// immutable slot and the document's generation decide: a publish that loses
/// either reports the conflict and commits nothing.
pub(super) async fn store_hosted_artifact<Document: HostedDocument + Send>(
    state: &AppState,
    target: &HostedTarget<'_>,
    key: &CanonicalPackageName,
    filename: &str,
    bytes: &[u8],
    refuse: impl Fn(&Document) -> Result<(), RegistryError> + Send + Sync,
    addition: Document,
) -> Result<(), RegistryError> {
    let _guard = state.inner.locks.packages.lock(key.as_str()).await;
    let staged =
        stage_hosted_artifact(state, target, key, filename, bytes, &refuse, addition).await?;
    commit_publishes(state, vec![staged]).await
}

/// Everything [`store_hosted_artifact`] does up to the commit: verify the blob
/// may be published, stage its bytes, and compute the document that records
/// it. The caller holds the package lock from before this call until after the
/// commit, which is what makes the read-compute-write sequence safe on this
/// instance.
pub(super) async fn stage_hosted_artifact<Document: HostedDocument + Send>(
    state: &AppState,
    target: &HostedTarget<'_>,
    key: &CanonicalPackageName,
    filename: &str,
    bytes: &[u8],
    refuse: &(impl Fn(&Document) -> Result<(), RegistryError> + Send + Sync),
    addition: Document,
) -> Result<StagedPublish, RegistryError> {
    stage_hosted_artifacts(state, target, key, &[(filename, bytes)], refuse, addition).await
}

/// Stage a distribution and its sidecars in the same publication.
pub(super) async fn stage_hosted_artifacts<Document: HostedDocument + Send>(
    state: &AppState,
    target: &HostedTarget<'_>,
    key: &CanonicalPackageName,
    files: &[(&str, &[u8])],
    refuse: &(impl Fn(&Document) -> Result<(), RegistryError> + Send + Sync),
    addition: Document,
) -> Result<StagedPublish, RegistryError> {
    let ((filename, bytes), sidecars) = files.split_first().expect("publication has an artifact");
    let storage = state.inner.storage.for_hosted(target.namespace, Document::ECOSYSTEM);
    let lookup = BlobLookup {
        ids: files
            .iter()
            .map(|(_, bytes)| BlobId::of_bytes(Document::ECOSYSTEM, bytes))
            .collect(),
        artifacts: Vec::new(),
    };
    let base = storage.read_hosted_document_for_publish(key, &lookup).await?;
    let artifact = HostedArtifact { filename, bytes, references: Vec::new() };
    let mut staged =
        stage_hosted_artifact_on(state, target, key, artifact, base, refuse, addition).await?;
    for (filename, bytes) in sidecars {
        match write_hosted_blob(&storage, key, filename, bytes).await {
            Ok(slot) => staged.slots.push(slot),
            Err(err) => {
                cleanup_tmp_slots(staged.slots).await;
                return Err(err);
            }
        }
    }
    Ok(staged)
}

/// The archive a hosted publish stages, and the files of the package already
/// stored that it references.
pub(super) struct HostedArtifact<'bytes> {
    pub(super) filename: &'bytes str,
    pub(super) bytes: &'bytes [u8],
    pub(super) references: Vec<ArtifactBlob>,
}

/// [`stage_hosted_artifact`] on `base`, the document read for the publish
/// before anything it references was checked.
pub(super) async fn stage_hosted_artifact_on<Document: HostedDocument + Send>(
    state: &AppState,
    target: &HostedTarget<'_>,
    key: &CanonicalPackageName,
    artifact: HostedArtifact<'_>,
    base: pnpr_storage::database::PublishBase,
    refuse: &(impl Fn(&Document) -> Result<(), RegistryError> + Send + Sync),
    addition: Document,
) -> Result<StagedPublish, RegistryError> {
    let storage = state.inner.storage.for_hosted(target.namespace, Document::ECOSYSTEM);
    let prepared =
        prepare_staged_document(state, (target, &storage, key), base.stored, refuse, addition)
            .await?;
    let slot = write_hosted_blob(&storage, key, artifact.filename, artifact.bytes).await?;
    Ok(StagedPublish {
        name: key.clone(),
        ecosystem: Document::ECOSYSTEM,
        document: prepared.document,
        base: StagedBase {
            version: prepared.version,
            packument: None,
            blobs: base.blobs,
            references: artifact.references,
            ..StagedBase::default()
        },
        slots: vec![slot],
        namespace: Some(target.namespace.to_string()),
        publisher: target.publisher.clone(),
        verification: Verification { releases: prepared.releases, ..Verification::default() },
    })
}

struct PreparedDocumentStage {
    document: Vec<u8>,
    version: Option<HostedDocumentVersion>,
    releases: Vec<String>,
}

struct LoadedDocumentStage<Document> {
    document: Document,
    version: Option<HostedDocumentVersion>,
}

async fn load_and_authorize_document<Document: HostedDocument + Send>(
    state: &AppState,
    (target, storage, key): (&HostedTarget<'_>, &Storage, &CanonicalPackageName),
    stored: Option<pnpr_storage::HostedDocumentForUpdate>,
) -> Result<LoadedDocumentStage<Document>, RegistryError> {
    let mut document = match &stored {
        Some(stored) => Document::parse(&stored.bytes).map_err(RegistryError::Json)?,
        None => Document::empty(key.as_str()),
    };
    if document.format_version() > Document::FORMAT_VERSION {
        return Err(RegistryError::DocumentFormatTooNew {
            document: key.as_str().to_string(),
            format_version: document.format_version(),
            supported_version: Document::FORMAT_VERSION,
        });
    }
    let (version, record) = match stored {
        Some(stored) => (Some(stored.version), OwnerRecord::Recorded),
        None => match restore_owners(storage, key, &mut document).await? {
            Some(tombstone) => (Some(tombstone), OwnerRecord::Recorded),
            None => (None, OwnerRecord::Unclaimed),
        },
    };
    claim_ownership(state, target, key, &mut document, record)?;
    Ok(LoadedDocumentStage { document, version })
}

async fn prepare_staged_document<Document: HostedDocument + Send>(
    state: &AppState,
    scope: (&HostedTarget<'_>, &Storage, &CanonicalPackageName),
    stored: Option<pnpr_storage::HostedDocumentForUpdate>,
    refuse: &(impl Fn(&Document) -> Result<(), RegistryError> + Send + Sync),
    addition: Document,
) -> Result<PreparedDocumentStage, RegistryError> {
    let mut loaded = load_and_authorize_document(state, scope, stored).await?;
    refuse(&loaded.document)?;
    let releases = merge_releases(&mut loaded.document, addition);
    Ok(PreparedDocumentStage {
        document: loaded.document.to_bytes(),
        version: loaded.version,
        releases,
    })
}

/// Merge `addition` into `document` and return the releases it added.
fn merge_releases<Document: HostedDocument>(
    document: &mut Document,
    addition: Document,
) -> Vec<String> {
    let before: std::collections::BTreeSet<String> = document
        .releases()
        .into_iter()
        .collect();
    document.merge(addition);
    document
        .releases()
        .into_iter()
        .filter(|release| !before.contains(release))
        .collect()
}

/// Whether a package being published records its owners yet.
#[derive(Clone, Copy)]
enum OwnerRecord {
    /// Its stored document, or the tombstone of its removal, lists them.
    Recorded,
    /// A new name, which the publish claims.
    Unclaimed,
}

/// Give a package being published again after its removal the owners its
/// tombstone kept, and return the [`HostedDocumentVersion::Tombstone`] the
/// commit must still see. One with no owners still records them, so `$owners`
/// admits only admins.
async fn restore_owners<Document: HostedDocument>(
    storage: &Storage,
    key: &CanonicalPackageName,
    document: &mut Document,
) -> Result<Option<HostedDocumentVersion>, RegistryError> {
    let Some(tombstone) = storage.read_tombstone(key).await? else {
        return Ok(None);
    };
    document.owners_mut().clone_from(&tombstone.maintainers);
    Ok(Some(HostedDocumentVersion::Tombstone(tombstone.maintainers)))
}

/// Admit the publisher against the owners `document` records, as read under
/// the package lock. A package with no owner record yet takes the publisher
/// as its owner.
fn claim_ownership<Document: HostedDocument>(
    state: &AppState,
    target: &HostedTarget<'_>,
    key: &CanonicalPackageName,
    document: &mut Document,
    record: OwnerRecord,
) -> Result<(), RegistryError> {
    let ownership = match record {
        OwnerRecord::Recorded => Ownership::Owners(document.owners()),
        OwnerRecord::Unclaimed => Ownership::Unclaimed,
    };
    let source = RegistrySource::Hosted(target.registry.to_string());
    let package = (key.as_str(), &ownership);
    authorize_with_ownership(state, target.publisher, &source, package, Action::Publish)?;
    if matches!(record, OwnerRecord::Unclaimed)
        && let Some(owner) = target.publisher.user_id()
    {
        document.owners_mut().push(owner.to_string());
    }
    Ok(())
}

async fn write_hosted_blob(
    storage: &Storage,
    key: &CanonicalPackageName,
    filename: &str,
    bytes: &[u8],
) -> Result<BlobSlot, RegistryError> {
    storage.reserve_hosted_blob(key, filename).await?.write_bytes(bytes).await
}

#[cfg(test)]
mod tests;
