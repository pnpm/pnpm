//! Atomic publications, their recorded outcomes, and publication lookups.

use super::{
    Db,
    npm,
    packument,
    read,
    schema::execute,
    storage,
    write,
};
use crate::{
    database::{
        ArtifactMember,
        BatchDocument,
        PublicationCommit,
        PublicationEvidence,
        PublicationRequest,
        PublishNotes,
        ReleaseRecords,
        SqlDatabase,
        sql::{
            adapter::ReadSource,
            schema,
        },
    },
    publish::now_millis,
};
use pnpr_error::RegistryError;
use pnpr_package_name::{
    CanonicalPackageName,
    Ecosystem,
};
use serde_json::{
    Value,
    json,
};
use std::{
    sync::Arc,
    time::{
        Duration,
        Instant,
    },
};

fn document(name: &str, document: &Value) -> BatchDocument {
    BatchDocument {
        ecosystem: Ecosystem::Npm,
        name: name.to_string(),
        bytes: serde_json::to_vec(document).unwrap(),
        expected: None,
        principal: Some("alice".to_string()),
        records: ReleaseRecords::new(),
    }
}

fn request(digest: &str, name: Option<&str>) -> PublicationRequest {
    PublicationRequest {
        principal: "alice".to_string(),
        idempotency_key: format!("request:{digest}"),
        request_digest: digest.to_string(),
        name: name.map(str::to_string),
        evidence: None,
    }
}

async fn commit(
    database: &Arc<SqlDatabase>,
    documents: Vec<BatchDocument>,
    request: PublicationRequest,
) -> Result<PublicationCommit, RegistryError> {
    database.commit_publication(
        "acme",
        documents,
        Vec::new(),
        PublishNotes::default(),
        Some(request),
    )
    .await
}

async fn a_batch_commits_every_package_under_one_generation_or_none(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let acme = storage.for_hosted("acme", Ecosystem::Npm);
    let core = packument("core", &["2.0.0"]);
    let widgets = packument("widgets", &["2.0.0"]);
    let batch = vec![document("core", &core), document("widgets", &widgets)];
    let committed = commit(database, batch, request("one", Some("v2"))).await.unwrap();
    assert_eq!(committed.generation.value, 1);
    assert_eq!(committed.publication, Some(1));
    assert_eq!(read(&acme, "core").await, core);
    assert_eq!(read(&acme, "widgets").await, widgets);

    // A batch whose second member rewrites an accepted version commits none
    // of its members.
    let mut changed = packument("widgets", &["2.0.0"]);
    changed["versions"]["2.0.0"]["description"] = json!("changed");
    let batch =
        vec![document("fresh", &packument("fresh", &["1.0.0"])), document("widgets", &changed)];
    let err = commit(database, batch, request("two", None)).await.unwrap_err();
    assert!(matches!(err, RegistryError::DocumentWriteConflict { .. }), "{err:?}");
    assert!(
        acme.read_hosted_document(&npm("fresh")).await
            .unwrap()
            .is_none(),
    );
    assert_eq!(database.namespace_generation("acme").await.unwrap(), 1);
}

async fn a_retried_request_gets_its_recorded_outcome(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let doc = packument("core", &["1.0.0"]);
    let first = commit(database, vec![document("core", &doc)], request("digest", None))
        .await
        .unwrap();
    let retry = commit(database, vec![document("core", &doc)], request("digest", None))
        .await
        .unwrap();
    assert!(retry.replayed);
    assert_eq!((retry.generation, retry.publication), (first.generation, first.publication));
    let recorded = database
        .recorded_outcome("acme", &request("digest", None))
        .await
        .unwrap();
    assert_eq!(recorded.map(|outcome| outcome.generation), Some(1));
    let mut by_bob = request("digest", None);
    by_bob.principal = "bob".to_string();
    // Another principal, or the same request sent to another namespace, is a
    // publish of its own.
    for (namespace, other) in [("acme", by_bob), ("other", request("digest", None))] {
        let found = database.recorded_outcome(namespace, &other).await.unwrap();
        assert!(found.is_none(), "{namespace}");
    }

    let mut reused = request("other", None);
    reused.idempotency_key = "request:digest".to_string();
    let err = commit(database, vec![document("core", &doc)], reused).await.unwrap_err();
    assert!(matches!(err, RegistryError::AdminConflict { .. }), "{err:?}");
}

async fn outcome_keys(db: &Db) -> Vec<String> {
    let adapter = db.instance_adapter();
    tokio::task::spawn_blocking(move || {
        let mut keys = Vec::new();
        adapter
            .read(ReadSource::Primary, &mut |connection| {
                keys = connection
                    .query(
                        "SELECT idempotency_key FROM publication_outcomes ORDER BY idempotency_key",
                        params![],
                    )?
                    .into_iter()
                    .map(|mut row| row.get::<String>(0))
                    .collect::<pnpr_error::Result<Vec<_>>>()?;
                Ok(())
            })
            .unwrap();
        keys
    })
    .await
    .unwrap()
}

async fn sweep_query_plan(db: &Db) -> Vec<String> {
    let sql = db
        .sql(
            "EXPLAIN QUERY PLAN DELETE FROM publication_outcomes WHERE committed_at < ?1",
            "EXPLAIN (COSTS OFF) DELETE FROM publication_outcomes WHERE committed_at < ?1",
            "EXPLAIN FORMAT=JSON DELETE FROM publication_outcomes WHERE committed_at < ?1",
        )
        .to_string();
    let disable_seqscan = db.sql("", "SET LOCAL enable_seqscan = off", "");
    let column =
        if disable_seqscan.is_empty() && sql.starts_with("EXPLAIN QUERY PLAN") { 3 } else { 0 };
    let adapter = db.instance_adapter();
    tokio::task::spawn_blocking(move || {
        let mut details = Vec::new();
        adapter
            .read(ReadSource::Replica, &mut |connection| {
                if !disable_seqscan.is_empty() {
                    connection.begin_read()?;
                    connection.execute(disable_seqscan, params![])?;
                }
                details = connection
                    .query(&sql, params![0_i64])?
                    .into_iter()
                    .map(|mut row| row.get::<String>(column))
                    .collect::<pnpr_error::Result<Vec<_>>>()?;
                if !disable_seqscan.is_empty() {
                    connection.commit()?;
                }
                Ok(())
            })
            .unwrap();
        details
    })
    .await
    .unwrap()
}

async fn the_outcome_sweep_uses_the_committed_at_index(db: Db) {
    let storage = storage(&db);
    commit(
        storage.sql_database(),
        vec![document("core", &packument("core", &["1.0.0"]))],
        request("one", None),
    )
    .await
    .unwrap();
    let plan = sweep_query_plan(&db).await;
    assert!(
        plan.iter()
            .any(|detail| detail.contains("publication_outcomes_by_committed_at")),
        "{plan:?}",
    );
    assert!(
        !plan
            .iter()
            .any(|detail| detail.contains("SCAN publication_outcomes")),
        "{plan:?}",
    );
}

async fn expired_outcomes_are_swept(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    commit(
        database,
        vec![document("core", &packument("core", &["1.0.0"]))],
        request("stale", None),
    )
    .await
    .unwrap();
    commit(
        database,
        vec![document("widgets", &packument("widgets", &["1.0.0"]))],
        request("retained", None),
    )
    .await
    .unwrap();

    execute(
        &db,
        &["UPDATE publication_outcomes SET committed_at = 0 WHERE idempotency_key = 'request:stale'"],
    )
    .await;
    assert!(
        database
            .recorded_outcome("acme", &request("stale", None))
            .await
            .unwrap()
            .is_none(),
    );
    assert_eq!(outcome_keys(&db).await, ["request:retained", "request:stale"]);

    commit(
        database,
        vec![document("extra", &packument("extra", &["1.0.0"]))],
        request("fresh", None),
    )
    .await
    .unwrap();
    assert_eq!(outcome_keys(&db).await, ["request:fresh", "request:retained"]);
}

async fn an_unpublished_member_invalidates_the_recorded_outcome(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let acme = storage.for_hosted("acme", Ecosystem::Npm);
    let core = packument("core", &["1.0.0"]);
    let widgets = packument("widgets", &["1.0.0"]);
    commit(
        database,
        vec![document("core", &core), document("widgets", &widgets)],
        request("one", None),
    )
    .await
    .unwrap();
    assert!(
        acme.remove_package(&npm("widgets"), None).await
            .unwrap(),
    );
    assert!(
        database
            .recorded_outcome("acme", &request("one", None))
            .await
            .unwrap()
            .is_none(),
    );

    let mut retained = document("core", &core);
    retained.expected = Some(crate::HostedDocumentVersion::Unversioned);
    let mut widgets_doc = document("widgets", &widgets);
    widgets_doc.expected =
        Some(crate::HostedDocumentVersion::Tombstone(vec!["u-someone".to_string()]));
    let err = commit(database, vec![retained, widgets_doc], request("one", None))
        .await
        .unwrap_err();
    assert!(matches!(err, RegistryError::CannotRepublishUnpublishedVersion { .. }), "{err:?}");
    assert_eq!(database.namespace_generation("acme").await.unwrap(), 2);
    assert_eq!(read(&acme, "core").await, core);
    let mut reused = request("different", None);
    reused.idempotency_key = "request:one".to_string();
    let err = commit(database, vec![document("core", &core)], reused).await.unwrap_err();
    assert!(matches!(err, RegistryError::AdminConflict { .. }), "{err:?}");
}

fn oci_document(name: &str, digests: &[&str], tags: &[(&str, &str)]) -> Value {
    let manifests: Vec<Value> = digests
        .iter()
        .map(|digest| {
            json!({
                "digest": digest,
                "mediaType": "application/vnd.oci.image.manifest.v1+json",
                "size": 128,
            })
        })
        .collect();
    let tags: Vec<Value> = tags
        .iter()
        .map(|(tag, digest)| json!({ "tag": tag, "digest": digest, "updated": 1 }))
        .collect();
    json!({
        "formatVersion": 1,
        "name": name,
        "manifests": manifests,
        "tags": tags,
    })
}

async fn a_deleted_oci_manifest_invalidates_the_outcome_without_blocking_republish(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let oci_org = storage.for_hosted("acme", Ecosystem::Oci);
    let key = CanonicalPackageName::parse("acme/app", Ecosystem::Oci).unwrap();
    let digest = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    let artifact = "sha256-1111111111111111111111111111111111111111111111111111111111111111";
    let kept_digest = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
    let kept_artifact = "sha256-2222222222222222222222222222222222222222222222222222222222222222";
    let member = ArtifactMember {
        ecosystem: Ecosystem::Oci,
        name: "acme/app".to_string(),
        version: String::new(),
        artifact: artifact.to_string(),
    };
    let kept_member = ArtifactMember {
        ecosystem: Ecosystem::Oci,
        name: "acme/app".to_string(),
        version: String::new(),
        artifact: kept_artifact.to_string(),
    };
    let doc = |digests: &[&str], tags: &[(&str, &str)], expected| BatchDocument {
        ecosystem: Ecosystem::Oci,
        name: "acme/app".to_string(),
        bytes: serde_json::to_vec(&oci_document("acme/app", digests, tags)).unwrap(),
        expected,
        principal: Some("alice".to_string()),
        records: ReleaseRecords::new(),
    };
    let first = database
        .commit_publication(
            "acme",
            vec![doc(&[digest], &[("1.0", digest)], None)],
            vec![member.clone()],
            PublishNotes::default(),
            Some(request("oci-one", Some("oci-v1"))),
        )
        .await
        .unwrap();
    assert_eq!((first.generation.value, first.publication), (1, Some(1)));
    let kept = database
        .commit_publication(
            "acme",
            vec![doc(
                &[digest, kept_digest],
                &[("1.0", digest), ("kept", kept_digest)],
                Some(crate::HostedDocumentVersion::Unversioned),
            )],
            vec![kept_member.clone()],
            PublishNotes::default(),
            Some(request("oci-kept", Some("oci-kept-v1"))),
        )
        .await
        .unwrap();
    assert_eq!((kept.generation.value, kept.publication), (2, Some(2)));

    // Deleting only a tag leaves both manifests in the document, so the batch
    // outcome stays replayable.
    oci_org
        .update_hosted_document_with_retry(&key, 1, None, |_| {
            Ok(Some(
                serde_json::to_vec(&oci_document(
                    "acme/app",
                    &[digest, kept_digest],
                    &[("kept", kept_digest)],
                ))
                .unwrap(),
            ))
        })
        .await
        .unwrap();
    let replayed = database
        .commit_publication(
            "acme",
            vec![doc(&[digest], &[("1.0", digest)], None)],
            vec![member.clone()],
            PublishNotes::default(),
            Some(request("oci-one", Some("oci-v1"))),
        )
        .await
        .unwrap();
    assert!(replayed.replayed);
    assert_eq!((replayed.generation.value, replayed.publication), (1, Some(1)));

    // Deleting one manifest from the document invalidates only its recorded
    // outcome, while another manifest in the same repository stays replayable.
    oci_org
        .update_hosted_document_with_retry(&key, 1, None, |_| {
            Ok(Some(
                serde_json::to_vec(&oci_document(
                    "acme/app",
                    &[kept_digest],
                    &[("kept", kept_digest)],
                ))
                .unwrap(),
            ))
        })
        .await
        .unwrap();
    assert!(
        database
            .recorded_outcome("acme", &request("oci-one", None))
            .await
            .unwrap()
            .is_none(),
    );
    let kept_replayed = database
        .commit_publication(
            "acme",
            vec![doc(&[digest, kept_digest], &[("1.0", digest), ("kept", kept_digest)], None)],
            vec![kept_member.clone()],
            PublishNotes::default(),
            Some(request("oci-kept", Some("oci-kept-v1"))),
        )
        .await
        .unwrap();
    assert!(kept_replayed.replayed);
    assert_eq!((kept_replayed.generation.value, kept_replayed.publication), (2, Some(2)));
    let mut reused = request("different", None);
    reused.idempotency_key = "request:oci-one".to_string();
    let err = commit(database, Vec::new(), reused).await.unwrap_err();
    assert!(matches!(err, RegistryError::AdminConflict { .. }), "{err:?}");

    // Republishing the deleted OCI manifest in a later publication succeeds,
    // records its membership in the new publication while keeping the earlier
    // outcome invalidated, and invalidates again if the package is removed.
    let second = database
        .commit_publication(
            "acme",
            vec![doc(
                &[kept_digest, digest],
                &[("kept", kept_digest), ("2.0", digest)],
                Some(crate::HostedDocumentVersion::Unversioned),
            )],
            vec![member.clone()],
            PublishNotes::default(),
            Some(request("oci-two", Some("oci-v2"))),
        )
        .await
        .unwrap();
    assert!(!second.replayed);
    assert_eq!(second.publication, Some(second.generation.value));
    assert_eq!(
        database
            .publication("acme", "oci-v1")
            .await
            .unwrap()
            .unwrap()
            .members,
        vec![member.clone()],
    );
    assert_eq!(
        database
            .publication("acme", "oci-v2")
            .await
            .unwrap()
            .unwrap()
            .members,
        vec![member],
    );
    assert!(
        database
            .recorded_outcome("acme", &request("oci-one", None))
            .await
            .unwrap()
            .is_none(),
    );
    assert_eq!(
        database
            .recorded_outcome("acme", &request("oci-two", None))
            .await
            .unwrap()
            .map(|outcome| outcome.generation),
        Some(second.generation.value),
    );
    assert!(oci_org.remove_package(&key, None).await.unwrap());
    assert!(
        database
            .recorded_outcome("acme", &request("oci-two", None))
            .await
            .unwrap()
            .is_none(),
    );
}

async fn publications_are_found_by_id_name_and_member(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let batch = vec![
        document("core", &packument("core", &["1.0.0"])),
        document("widgets", &packument("widgets", &["1.0.0"])),
    ];
    commit(database, batch, request("one", Some("v1"))).await.unwrap();
    let by_name = database
        .publication("acme", "v1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(database.publication("acme", "1").await.unwrap(), Some(by_name.clone()));
    let members: Vec<_> = by_name.members
        .iter()
        .map(|member| member.name.as_str())
        .collect();
    assert_eq!(members, ["core", "widgets"]);
    assert_eq!(by_name.publisher.as_deref(), Some("alice"));
    assert_eq!(by_name.members[0].artifact, "sha512-1.0.0");
    let initial = database
        .initial_publication(&npm("widgets"), "acme", "1.0.0")
        .await
        .unwrap();
    assert_eq!(initial.map(|publication| publication.id), Some(1));

    let mut taken = document("core", &packument("core", &["1.0.0", "1.1.0"]));
    taken.expected = Some(crate::HostedDocumentVersion::Unversioned);
    let taken = vec![taken];
    let err = commit(database, taken, request("two", Some("v1"))).await.unwrap_err();
    assert!(matches!(err, RegistryError::AdminConflict { .. }), "{err:?}");
}

async fn a_version_written_outside_a_publish_request_gets_a_publication(db: Db) {
    let storage = storage(&db);
    write(&storage, "plain", &packument("plain", &["1.0.0"])).await;
    write(&storage, "plain", &packument("plain", &["1.0.0", "1.1.0"])).await;
    let database = storage.sql_database();
    let first = database
        .initial_publication(&npm("plain"), "", "1.0.0")
        .await
        .unwrap()
        .unwrap();
    assert_eq!((first.id, first.publisher), (1, None));
    let second = database
        .initial_publication(&npm("plain"), "", "1.1.0")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.id, 2);
    let versions: Vec<&str> = second.members
        .iter()
        .map(|member| member.version.as_str())
        .collect();
    assert_eq!(versions, ["1.1.0"]);
    assert!(
        database
            .initial_publication(&npm("plain"), "", "9.9.9")
            .await
            .unwrap()
            .is_none(),
    );
}

async fn a_publication_without_a_request_records_its_publisher(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    // No request, as a staged publish's approval commits: the publisher still
    // comes from the document.
    let mut core = document("core", &packument("core", &["1.0.0"]));
    core.principal = Some("carol".to_string());
    database
        .commit_publication("acme", vec![core], Vec::new(), PublishNotes::default(), None)
        .await
        .unwrap();
    let history = database
        .tag_history(&npm("core"), "acme", "latest")
        .await
        .unwrap();
    let principals: Vec<_> = history
        .iter()
        .map(|entry| entry.principal.as_deref())
        .collect();
    assert_eq!(principals, [Some("carol")]);
    let publication = database
        .initial_publication(&npm("core"), "acme", "1.0.0")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(publication.publisher.as_deref(), Some("carol"));
}

async fn publication_evidence_is_recorded_with_the_publication(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let mut request = request("one", Some("v1"));
    // A workload larger than any bounded column: the claims alone run past
    // 2 KiB.
    let big_claim = "x".repeat(4096);
    request.evidence = Some(PublicationEvidence {
        principal_kind: "oidc-workload".to_string(),
        workload: Some(
            json!({
                "issuer": "https://ci.example",
                "subject": "repo:acme/widget:ref:refs/heads/main",
                "claims": { "repository": "acme/widget", "note": big_claim },
            })
            .to_string(),
        ),
        staged: true,
        approver: Some("alice".to_string()),
    });
    commit(database, vec![document("core", &packument("core", &["1.0.0"]))], request)
        .await
        .unwrap();
    let publication = database
        .initial_publication(&npm("core"), "acme", "1.0.0")
        .await
        .unwrap()
        .unwrap();
    let evidence = publication.evidence.unwrap();
    assert_eq!(evidence.principal_kind, "oidc-workload");
    let workload: Value = serde_json::from_str(evidence.workload.as_deref().unwrap()).unwrap();
    assert_eq!(workload["issuer"], "https://ci.example");
    assert_eq!(workload["claims"]["repository"], "acme/widget");
    assert_eq!(
        workload["claims"]["note"]
            .as_str()
            .unwrap()
            .len(),
        4096,
    );
    assert!(evidence.staged);
    assert_eq!(evidence.approver.as_deref(), Some("alice"));

    // A publication committed without a request records no evidence.
    let mut plain = document("plain", &packument("plain", &["1.0.0"]));
    plain.principal = Some("carol".to_string());
    database
        .commit_publication("acme", vec![plain], Vec::new(), PublishNotes::default(), None)
        .await
        .unwrap();
    let publication = database
        .initial_publication(&npm("plain"), "acme", "1.0.0")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(publication.evidence, None);
}

async fn a_publication_recorded_before_the_evidence_columns_reads_back_without_evidence(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    // Force the schema to exist before the raw insert.
    database.publication("acme", "999").await.unwrap();
    // A row as step 5 found it: the evidence columns all NULL.
    execute(
        &db,
        &["INSERT INTO publications (namespace, id, name, principal, committed_at)
           VALUES ('acme', 1, NULL, 'alice', 1000)"],
    )
    .await;
    let publication = storage
        .sql_database()
        .publication("acme", "1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(publication.publisher.as_deref(), Some("alice"));
    assert_eq!(publication.evidence, None);
}

async fn a_publication_cannot_bring_back_a_removed_version(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let acme = storage.for_hosted("acme", Ecosystem::Npm);
    let batch = vec![document("core", &packument("core", &["1.0.0"]))];
    commit(database, batch, request("one", None)).await.unwrap();
    let removed = acme
        .remove_package(&npm("core"), None)
        .await
        .unwrap();
    assert!(removed);

    let mut core_doc = document("core", &packument("core", &["1.0.0", "2.0.0"]));
    core_doc.expected =
        Some(crate::HostedDocumentVersion::Tombstone(vec!["u-someone".to_string()]));
    let batch = vec![core_doc];
    let err = commit(database, batch, request("two", None)).await.unwrap_err();
    assert!(matches!(err, RegistryError::CannotRepublishUnpublishedVersion { .. }), "{err:?}");
    assert!(
        acme.read_hosted_document(&npm("core")).await
            .unwrap()
            .is_none(),
    );
}

async fn competing_publications_of_one_version_commit_once(db: Db) {
    // Two stores over one database: two writers that share no in-process lock.
    let (first, second) = (storage(&db), storage(&db));
    let mut theirs = packument("core", &["1.0.0"]);
    theirs["versions"]["1.0.0"]["dist"]["integrity"] = json!("sha512-theirs");
    let ours = vec![
        document("core", &packument("core", &["1.0.0"])),
        document("extra", &packument("extra", &["1.0.0"])),
    ];
    let theirs = vec![document("core", &theirs)];
    let left = commit(first.sql_database(), ours, request("ours", None));
    let right = commit(second.sql_database(), theirs, request("theirs", None));
    let (left, right) = tokio::join!(left, right);
    let winner = match (left, right) {
        (Ok(won), Err(RegistryError::DocumentWriteConflict { .. })) => {
            assert!(read(&first.for_hosted("acme", Ecosystem::Npm), "extra").await.is_object());
            won
        }
        (Err(RegistryError::DocumentWriteConflict { .. }), Ok(won)) => {
            // The losing batch committed none of its members.
            let extra = first
                .for_hosted("acme", Ecosystem::Npm)
                .read_hosted_document(&npm("extra"))
                .await
                .unwrap();
            assert!(extra.is_none());
            won
        }
        outcomes => panic!("exactly one publication commits, got {outcomes:?}"),
    };
    assert_eq!(winner.generation.value, 1);
    let database = first.sql_database();
    assert_eq!(database.namespace_generation("acme").await.unwrap(), 1);
    let second_publication = database.publication("acme", "2").await.unwrap();
    assert!(second_publication.is_none());
}

/// A packument of `name` whose versions were accepted under the npm profile.
fn verified(name: &str, versions: &[&str]) -> Value {
    let mut document = packument(name, versions);
    for version in versions {
        document["versions"][*version]["_archiveManifest"] =
            json!({ "profile": "npm-install-manifest/1", "packageJson": "sha512-input" });
    }
    document
}

/// A release record of `name@version`, revision 0, under the npm profile.
fn record_of(name: &str, version: &str) -> Vec<u8> {
    let record = json!({
        "schema": "pnpr-release-record/1",
        "purl": format!("pkg:npm/{name}@{version}"),
        "name": name,
        "version": version,
        "revision": 0,
        "interpretation": "npm-install-manifest/1",
        "manifest": {},
    });
    serde_json::to_vec(&record).unwrap()
}

async fn a_version_is_accepted_with_its_release_record(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let acme = storage.for_hosted("acme", Ecosystem::Npm);
    let mut core = document("core", &verified("core", &["1.0.0"]));
    let record = record_of("core", "1.0.0");
    core.records.insert("1.0.0".to_string(), record.clone());
    commit(database, vec![core], request("one", None)).await.unwrap();
    let read_record = async |version, revision| {
        acme.read_release_record(&npm("core"), version, revision).await
            .unwrap()
    };
    assert_eq!(read_record("1.0.0", 0).await, Some(record.clone()));
    assert_eq!(read_record("1.0.0", 1).await, None);
    assert_eq!(read_record("2.0.0", 0).await, None);

    // A version the store holds keeps the record it was accepted with.
    let mut restated = document("core", &read(&acme, "core").await);
    restated.expected = Some(crate::HostedDocumentVersion::Generation(1));
    restated.records.insert("1.0.0".to_string(), record_of("core", "1.0.0-other"));
    commit(database, vec![restated], request("two", None)).await.unwrap();
    assert_eq!(read_record("1.0.0", 0).await, Some(record));

    // Removing the version removes its record.
    write(&acme, "core", &packument("core", &[])).await;
    assert_eq!(read_record("1.0.0", 0).await, None);
}

async fn a_release_record_must_describe_its_version(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let acme = storage.for_hosted("acme", Ecosystem::Npm);
    for (version, record) in [
        ("1.0.0", record_of("core", "2.0.0")),
        ("1.0.0", record_of("other", "1.0.0")),
        ("1.0.0", b"{}".to_vec()),
    ] {
        let mut core = document("core", &verified("core", &[version]));
        core.records.insert(version.to_string(), record);
        let err = commit(database, vec![core], request("one", None)).await.unwrap_err();
        assert!(matches!(err, RegistryError::Internal { .. }), "{err:?}");
    }
    assert!(
        acme.read_hosted_document(&npm("core")).await
            .unwrap()
            .is_none(),
    );
}

async fn a_batch_rejects_duplicate_package_names(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let acme = storage.for_hosted("acme", Ecosystem::Npm);
    let batch = vec![
        document("core", &packument("core", &["1.0.0"])),
        document("widgets", &packument("widgets", &["1.0.0"])),
        document("core", &packument("core", &["2.0.0"])),
    ];
    let err = commit(database, batch, request("dup", None)).await.unwrap_err();
    assert!(matches!(err, RegistryError::BadRequest { .. }), "{err:?}");
    assert!(
        acme.read_hosted_document(&npm("core")).await
            .unwrap()
            .is_none(),
    );
    assert!(
        acme.read_hosted_document(&npm("widgets")).await
            .unwrap()
            .is_none(),
    );
    assert_eq!(database.namespace_generation("acme").await.unwrap(), 0);
}

async fn a_large_batch_commits_all_packages(db: Db) {
    let storage = storage(&db);
    let database = storage.sql_database();
    let acme = storage.for_hosted("acme", Ecosystem::Npm);
    let count = 200usize;
    let batch: Vec<BatchDocument> = (0..count)
        .map(|index| {
            let name = format!("pkg-{index:03}");
            document(&name, &packument(&name, &["1.0.0"]))
        })
        .collect();
    let committed = commit(database, batch, request("large", Some("large-release")))
        .await
        .unwrap();
    assert_eq!(committed.generation.value, 1);
    assert_eq!(committed.publication, Some(1));
    assert_eq!(read(&acme, "pkg-000").await, packument("pkg-000", &["1.0.0"]));
    assert_eq!(read(&acme, "pkg-100").await, packument("pkg-100", &["1.0.0"]));
    assert_eq!(read(&acme, "pkg-199").await, packument("pkg-199", &["1.0.0"]));
}

conformance! {
    a_version_is_accepted_with_its_release_record,
    a_release_record_must_describe_its_version,
    a_batch_commits_every_package_under_one_generation_or_none,
    a_batch_rejects_duplicate_package_names,
    a_large_batch_commits_all_packages,
    a_retried_request_gets_its_recorded_outcome,
    expired_outcomes_are_swept,
    an_unpublished_member_invalidates_the_recorded_outcome,
    a_deleted_oci_manifest_invalidates_the_outcome_without_blocking_republish,
    publications_are_found_by_id_name_and_member,
    a_version_written_outside_a_publish_request_gets_a_publication,
    a_publication_without_a_request_records_its_publisher,
    publication_evidence_is_recorded_with_the_publication,
    a_publication_recorded_before_the_evidence_columns_reads_back_without_evidence,
    a_publication_cannot_bring_back_a_removed_version,
    competing_publications_of_one_version_commit_once,
}

/// `EXPLAIN QUERY PLAN` is `SQLite` syntax.
mod embedded_query_plan {
    use super::the_outcome_sweep_uses_the_committed_at_index;
    embedded_conformance!(the_outcome_sweep_uses_the_committed_at_index);
}

#[derive(Debug, Clone, Copy)]
enum OutcomeIndex {
    WithoutIndex,
    WithIndex,
}

async fn seed_outcomes(db: &Db, prefix: &str, count: usize, base_millis: i64) {
    if count == 0 {
        return;
    }
    let sql = format!(
        "WITH RECURSIVE series(i) AS (
             SELECT 1
             UNION ALL
             SELECT i + 1 FROM series WHERE i < {count}
         )
         INSERT INTO publication_outcomes (
             namespace, principal, idempotency_key, request_digest,
             generation, publication, committed_at
         )
         SELECT
             'acme',
             'principal-' || (i % 64),
             '{prefix}-' || printf('%06d', i),
             'digest-' || printf('%056d', i),
             i,
             i,
             {base_millis} + i
         FROM series",
    );
    execute(db, &[&sql]).await;
}

async fn measure_outcome_sweep(
    db: Db,
    layout: OutcomeIndex,
    retained: usize,
    expired_per_publish: usize,
) {
    let mut tables = schema::TABLES.sqlite.to_string();
    if matches!(layout, OutcomeIndex::WithoutIndex) {
        tables = tables.replace(
            "CREATE INDEX IF NOT EXISTS publication_outcomes_by_committed_at\n    ON publication_outcomes (committed_at);\n",
            "",
        );
        assert!(!tables.contains("publication_outcomes_by_committed_at"));
    }
    let mut statements: Vec<_> = schema::statements(&tables).collect();
    statements.push(schema::MARKER_TABLE.sqlite.to_string());
    statements.push(format!(
        "INSERT INTO {} (version, applied_at) VALUES ({}, 1)",
        schema::MARKER,
        schema::SCHEMA_VERSION,
    ));
    let refs: Vec<_> = statements
        .iter()
        .map(String::as_str)
        .collect();
    execute(&db, &refs).await;
    seed_outcomes(&db, "retained", retained, now_millis()).await;

    let storage = storage(&db);
    let database = storage.sql_database();
    let mut times = Vec::new();
    for sample in 0..16 {
        let prefix = format!("expired-{sample}");
        seed_outcomes(&db, &prefix, expired_per_publish, 1).await;
        let name = format!("pkg-{sample}");
        let batch = vec![document(&name, &packument(&name, &["1.0.0"]))];
        let req = request(&name, None);
        let started = Instant::now();
        commit(database, batch, req).await.unwrap();
        let elapsed = started.elapsed();
        if sample > 0 {
            times.push(elapsed);
        }
    }
    assert_eq!(outcome_keys(&db).await.len(), retained + 16);
    times.sort();
    let milliseconds = |duration: Duration| duration.as_secs_f64() * 1000.0;
    eprintln!(
        "{layout:?} (retained={retained}, expired_per_publish={expired_per_publish}): median {:.2} ms, min {:.2} ms, max {:.2} ms ({} publishes)",
        milliseconds(times[times.len() / 2]),
        milliseconds(times[0]),
        milliseconds(times[times.len() - 1]),
        times.len(),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual outcome-retention sweep benchmark"]
async fn outcome_retention_sweep_on_sqlite() {
    for (retained, expired) in [(10_000, 0), (10_000, 100), (50_000, 0), (50_000, 500)] {
        for layout in [OutcomeIndex::WithoutIndex, OutcomeIndex::WithIndex] {
            measure_outcome_sweep(Db::sqlite(), layout, retained, expired).await;
        }
    }
}

#[cfg(feature = "backend-libsql")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual outcome-retention sweep benchmark"]
async fn outcome_retention_sweep_on_libsql_primary() {
    for (retained, expired) in [(10_000, 0), (10_000, 100), (50_000, 0), (50_000, 500)] {
        for layout in [OutcomeIndex::WithoutIndex, OutcomeIndex::WithIndex] {
            measure_outcome_sweep(Db::libsql(false).await, layout, retained, expired).await;
        }
    }
}
