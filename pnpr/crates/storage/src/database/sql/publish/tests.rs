use super::{
    Reads,
    Submission,
};
use crate::database::{
    BatchDocument,
    BlobFence,
    PublishNotes,
    ReleaseRecords,
    sql::batch::Retired,
};
use pnpr_error::RegistryError;
use pnpr_package_name::Ecosystem;
use std::sync::Arc;

fn batch_document(ecosystem: Ecosystem, name: &str) -> BatchDocument {
    BatchDocument {
        ecosystem,
        name: name.to_string(),
        bytes: Vec::new(),
        expected: None,
        principal: None,
        records: ReleaseRecords::new(),
    }
}

fn submission<'input>(
    namespace: &'input str,
    documents: &'input [BatchDocument],
    notes: &'input PublishNotes,
    fence: &'input BlobFence,
) -> Submission<'input> {
    Submission {
        namespace,
        documents,
        artifacts: &[],
        notes,
        request: None,
        fence,
        retired: Retired::Refused,
    }
}

#[test]
fn reads_rejects_duplicate_package_in_same_ecosystem() {
    let documents = [
        batch_document(Ecosystem::Npm, "alpha"),
        batch_document(Ecosystem::Npm, "beta"),
        batch_document(Ecosystem::Npm, "alpha"),
    ];
    let notes = PublishNotes::default();
    let fence = BlobFence::default();
    let Err(error) = Reads::new(&submission("acme", &documents, &notes, &fence)) else {
        panic!("expected duplicate package rejection")
    };
    assert!(
        matches!(error, RegistryError::BadRequest { ref reason } if reason.contains("alpha")),
        "{error:?}",
    );
}

#[test]
fn reads_preserves_order_allows_cross_ecosystem_names_and_shares_namespace() {
    let documents = [
        batch_document(Ecosystem::Npm, "shared"),
        batch_document(Ecosystem::Cargo, "shared"),
        batch_document(Ecosystem::Npm, "second"),
    ];
    let notes = PublishNotes::default();
    let fence = BlobFence::default();
    let reads = Reads::new(&submission("acme", &documents, &notes, &fence)).unwrap();
    let names_and_ecosystems: Vec<_> = reads.keys
        .iter()
        .map(|key| (key.ecosystem, key.name.as_str()))
        .collect();
    assert_eq!(
        names_and_ecosystems,
        [(Ecosystem::Npm, "shared"), (Ecosystem::Cargo, "shared"), (Ecosystem::Npm, "second")],
    );
    for key in &reads.keys[1..] {
        assert!(Arc::ptr_eq(&reads.keys[0].namespace, &key.namespace));
    }
}

#[test]
fn reads_handles_large_batch_and_detects_trailing_duplicate() {
    let count = 5_000usize;
    let mut documents: Vec<BatchDocument> = (0..count)
        .map(|index| batch_document(Ecosystem::Npm, &format!("pkg-{index:04}")))
        .collect();
    let notes = PublishNotes::default();
    let fence = BlobFence::default();

    let reads = Reads::new(&submission("acme", &documents, &notes, &fence)).unwrap();
    assert_eq!(reads.keys.len(), count);
    assert_eq!(reads.keys.first().unwrap().name, "pkg-0000");
    assert_eq!(reads.keys.last().unwrap().name, "pkg-4999");
    assert!(Arc::ptr_eq(&reads.keys[0].namespace, &reads.keys[count - 1].namespace));

    documents.push(batch_document(Ecosystem::Npm, "pkg-0000"));
    let Err(error) = Reads::new(&submission("acme", &documents, &notes, &fence)) else {
        panic!("expected trailing duplicate rejection")
    };
    assert!(matches!(error, RegistryError::BadRequest { .. }), "{error:?}");
}
