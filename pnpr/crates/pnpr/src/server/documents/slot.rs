use super::{
    HostedDocument,
    HostedTarget,
    PreparedDocumentStage,
    load_and_authorize_document,
    merge_releases,
};
use crate::server::{
    AppState,
    publishing::{
        StagedBase,
        StagedPublish,
        Verification,
        cleanup_tmp_slots,
    },
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::{
    BlobId,
    BlobSlot,
    HostedDocumentForUpdate,
    Storage,
    database::BlobLookup,
};

pub(in crate::server) enum SlotAction {
    Stage,
    AlreadyPresent,
}

pub(in crate::server) async fn stage_hosted_slot<Document: HostedDocument + Send>(
    state: &AppState,
    target: &HostedTarget<'_>,
    (key, blob_id, slot): (&CanonicalPackageName, BlobId, BlobSlot),
    decide: &(impl Fn(&Document) -> Result<SlotAction, RegistryError> + Send + Sync),
    addition: Document,
) -> Result<Option<StagedPublish>, RegistryError> {
    let storage = state.inner.storage.for_hosted(target.namespace, Document::ECOSYSTEM);
    let lookup = BlobLookup { ids: vec![blob_id], artifacts: Vec::new() };
    let base = match storage.read_hosted_document_for_publish(key, &lookup).await {
        Ok(base) => base,
        Err(err) => {
            cleanup_tmp_slots(vec![slot]).await;
            return Err(err);
        }
    };
    let prepared =
        match prepare_slot_stage(state, (target, &storage, key), base.stored, decide, addition)
            .await
        {
            Ok(Some(prepared)) => prepared,
            Ok(None) => {
                cleanup_tmp_slots(vec![slot]).await;
                return Ok(None);
            }
            Err(err) => {
                cleanup_tmp_slots(vec![slot]).await;
                return Err(err);
            }
        };
    Ok(Some(build_slot_stage::<Document>(target, key, base.blobs, slot, prepared)))
}

async fn prepare_slot_stage<Document: HostedDocument + Send>(
    state: &AppState,
    scope: (&HostedTarget<'_>, &Storage, &CanonicalPackageName),
    stored: Option<HostedDocumentForUpdate>,
    decide: &(impl Fn(&Document) -> Result<SlotAction, RegistryError> + Send + Sync),
    addition: Document,
) -> Result<Option<PreparedDocumentStage>, RegistryError> {
    let mut loaded = load_and_authorize_document(state, scope, stored).await?;
    match decide(&loaded.document)? {
        SlotAction::AlreadyPresent => Ok(None),
        SlotAction::Stage => {
            let releases = merge_releases(&mut loaded.document, addition);
            Ok(Some(PreparedDocumentStage {
                document: loaded.document.to_bytes(),
                version: loaded.version,
                releases,
            }))
        }
    }
}

fn build_slot_stage<Document: HostedDocument>(
    target: &HostedTarget<'_>,
    key: &CanonicalPackageName,
    blobs: std::collections::BTreeMap<BlobId, Option<pnpr_storage::database::BlobRow>>,
    slot: BlobSlot,
    prepared: PreparedDocumentStage,
) -> StagedPublish {
    StagedPublish {
        name: key.clone(),
        ecosystem: Document::ECOSYSTEM,
        document: prepared.document,
        base: StagedBase {
            version: prepared.version,
            packument: None,
            blobs,
            references: Vec::new(),
            ..StagedBase::default()
        },
        slots: vec![slot],
        namespace: Some(target.namespace.to_string()),
        publisher: target.publisher.clone(),
        verification: Verification { releases: prepared.releases, ..Verification::default() },
    }
}
