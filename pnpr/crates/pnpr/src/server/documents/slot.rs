use super::{
    HostedDocument,
    HostedTarget,
    PreparedDocumentStage,
    prepare_staged_document,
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
    database::BlobLookup,
};

pub(in crate::server) async fn stage_hosted_slot<Document: HostedDocument + Send>(
    state: &AppState,
    target: &HostedTarget<'_>,
    (key, blob_id, slot): (&CanonicalPackageName, BlobId, BlobSlot),
    refuse: &(impl Fn(&Document) -> Result<(), RegistryError> + Send + Sync),
    addition: Document,
) -> Result<StagedPublish, RegistryError> {
    let storage = state.inner.storage.for_hosted(target.namespace, Document::ECOSYSTEM);
    let lookup = BlobLookup { ids: vec![blob_id], artifacts: Vec::new() };
    let base = match storage.read_hosted_document_for_publish(key, &lookup).await {
        Ok(base) => base,
        Err(err) => {
            cleanup_tmp_slots(vec![slot]).await;
            return Err(err);
        }
    };
    let prepared = match prepare_staged_document(
        state,
        (target, &storage, key),
        base.stored,
        refuse,
        addition,
    )
    .await
    {
        Ok(prepared) => prepared,
        Err(err) => {
            cleanup_tmp_slots(vec![slot]).await;
            return Err(err);
        }
    };
    build_slot_stage::<Document>(target, key, base.blobs, slot, prepared)
}

fn build_slot_stage<Document: HostedDocument>(
    target: &HostedTarget<'_>,
    key: &CanonicalPackageName,
    blobs: std::collections::BTreeMap<BlobId, Option<pnpr_storage::database::BlobRow>>,
    slot: BlobSlot,
    prepared: PreparedDocumentStage,
) -> Result<StagedPublish, RegistryError> {
    Ok(StagedPublish {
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
    })
}
