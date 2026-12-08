//! Publications and the recorded outcomes of publication requests.
//!
//! A publication is the commit that introduced one or more artifacts. Its id
//! is the namespace generation it committed, which is unique within the
//! namespace and orders publications with every other commit.

use super::{
    PackageKey,
    adapter::{
        Connection,
        Param,
        Query,
        Row,
    },
    batch::Batch,
    to_column,
    to_generation,
};
use crate::{
    database::{
        ArtifactMember,
        Publication,
        PublicationEvidence,
        PublicationRequest,
        RecordedOutcome,
    },
    publish::{
        iso_from_unix_millis,
        now_millis,
    },
};
use pnpr_error::{
    RegistryError,
    Result,
};
use pnpr_package_name::Ecosystem;
use pnpr_sql::DialectSql;
use std::time::Duration;

/// How long a recorded outcome answers a retry of its request.
pub(super) const OUTCOME_RETENTION: Duration = Duration::from_hours(7 * 24);

fn retention_cutoff() -> i64 {
    now_millis() - i64::try_from(OUTCOME_RETENTION.as_millis()).unwrap_or(i64::MAX)
}

/// The retained outcome of an identical request whose published members have
/// not been removed since it committed.
pub(super) fn recorded_outcome(
    connection: &dyn Connection,
    namespace: &str,
    request: &PublicationRequest,
) -> Result<Option<RecordedOutcome>> {
    let query = claim_query(namespace, request);
    let Some(mut row) = connection.query_optional(query.sql, &query.params)? else {
        return Ok(None);
    };
    if row.get::<String>(0)? != request.request_digest {
        return Ok(None);
    }
    outcome(namespace.to_owned(), row)
}

/// The read of the request's idempotency claim, which [`claim`] checks
/// inside the batch.
pub(super) fn claim_query<'query>(
    namespace: &'query str,
    request: &'query PublicationRequest,
) -> Query<'query> {
    Query {
        sql: "SELECT request_digest, generation, publication,
                     NOT EXISTS (
                         SELECT 1 FROM publication_members AS member
                         WHERE member.namespace = outcome.namespace
                           AND member.publication = outcome.publication
                           AND (
                               (member.ecosystem != 'oci' AND EXISTS (
                                   SELECT 1 FROM removed_versions AS removed
                                   WHERE removed.namespace = member.namespace
                                     AND removed.ecosystem = member.ecosystem
                                     AND removed.name = member.name
                                     AND removed.version = member.version
                                     AND removed.generation > outcome.generation
                               ))
                               OR (member.ecosystem = 'oci' AND EXISTS (
                                   SELECT 1 FROM oci_removed_manifests AS removed
                                   WHERE removed.namespace = member.namespace
                                     AND removed.name = member.name
                                     AND removed.artifact = member.artifact
                                     AND removed.generation > outcome.generation
                               ))
                           )
                     )
              FROM publication_outcomes AS outcome
              WHERE namespace = ?1 AND principal = ?2 AND idempotency_key = ?3
                AND publication IS NOT NULL AND committed_at >= ?4",
        params: vec![
            Param::Text(namespace),
            Param::Text(&request.principal),
            Param::Text(&request.idempotency_key),
            Param::Integer(retention_cutoff()),
        ],
    }
}

/// Check the request's idempotency claim, read by [`claim_query`]: the
/// replayable outcome of an identical request, `None` when the request must
/// be evaluated again, or a conflict when the key was used for another request.
pub(super) fn claim(
    batch: &Batch<'_>,
    request: &PublicationRequest,
    rows: Vec<Row>,
) -> Result<Option<RecordedOutcome>> {
    let Some(mut stored) = rows.into_iter().next() else { return Ok(None) };
    let digest: String = stored.get(0)?;
    if digest != request.request_digest {
        return Err(RegistryError::AdminConflict {
            reason: "the idempotency key was already used for a different request".to_string(),
        });
    }
    outcome(batch.namespace().to_owned(), stored)
}

fn outcome(namespace: String, mut row: Row) -> Result<Option<RecordedOutcome>> {
    if row.get::<i64>(3)? == 0 {
        return Ok(None);
    }
    let generation = to_generation(row.get(1)?);
    let publication = row.get::<Option<i64>>(2)?.map(to_generation);
    Ok(Some(RecordedOutcome { namespace, generation, publication }))
}

/// Record the publication the batch commits, when it introduced any
/// artifact, and the request's outcome. The request's principal is the
/// publisher; without a request, `publisher` is. `name_taken` reports that
/// the namespace already gave the request's publication name to another
/// publication, read by [`name_query`] inside the batch. Returns the
/// publication's id.
pub(super) fn record(
    batch: &Batch<'_>,
    request: Option<&PublicationRequest>,
    publisher: Option<&str>,
    artifacts: &[ArtifactMember],
    name_taken: bool,
) -> Result<Option<u64>> {
    let members = members_of(batch, artifacts);
    if members.is_empty() {
        return Ok(None);
    }
    let publisher = request.map_or(publisher, |request| Some(request.principal.as_str()));
    insert_publication(batch, request, publisher, &members, name_taken)?;
    let publication = batch.generation();
    if let Some(request) = request {
        record_outcome(batch, request, publication)?;
    }
    Ok(Some(publication))
}

/// The members of the publication the batch records: the npm versions it
/// accepted, and the `artifacts` of other ecosystems.
pub(super) fn members_of(batch: &Batch<'_>, artifacts: &[ArtifactMember]) -> Vec<ArtifactMember> {
    let mut members = batch.accepted();
    members.extend(artifacts.iter().cloned());
    members
}

const RECORD_OUTCOME: DialectSql = DialectSql::with_mysql(
    "INSERT INTO publication_outcomes (namespace, principal, idempotency_key, request_digest,
                                       generation, publication, committed_at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
     ON CONFLICT (namespace, principal, idempotency_key) DO UPDATE SET
       request_digest = excluded.request_digest, generation = excluded.generation,
       publication = excluded.publication, committed_at = excluded.committed_at",
    "INSERT INTO publication_outcomes (namespace, principal, idempotency_key, request_digest,
                                       generation, publication, committed_at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
     AS excluded ON DUPLICATE KEY UPDATE request_digest = excluded.request_digest, generation = excluded.generation,
       publication = excluded.publication, committed_at = excluded.committed_at",
);

fn record_outcome(batch: &Batch<'_>, request: &PublicationRequest, publication: u64) -> Result<()> {
    batch
        .transaction()
        .execute(
            "DELETE FROM publication_outcomes WHERE committed_at < ?1",
            params![retention_cutoff()],
        )?;
    batch
        .transaction()
        .execute(
            RECORD_OUTCOME.get(batch.transaction().dialect()),
            params![
                batch.namespace(),
                request.principal,
                request.idempotency_key,
                request.request_digest,
                to_column(batch.generation()),
                to_column(publication),
                now_millis(),
            ],
        )?;
    Ok(())
}

/// The members `rows` name, without those of an ecosystem this pnpr does not
/// know.
fn members(rows: Vec<Row>) -> Result<Vec<ArtifactMember>> {
    let members = rows
        .into_iter()
        .map(member_row)
        .collect::<Result<Vec<_>>>()?;
    Ok(members.into_iter().flatten().collect())
}

fn member_row(mut row: Row) -> Result<Option<ArtifactMember>> {
    let ecosystem: String = row.get(0)?;
    let Some(ecosystem) = Ecosystem::all().find(|known| known.as_str() == ecosystem) else {
        return Ok(None);
    };
    Ok(Some(ArtifactMember {
        ecosystem,
        name: row.get(1)?,
        version: row.get(2)?,
        artifact: row.get(3)?,
    }))
}

/// The `INSERT` of one publication row, with the evidence the request
/// recorded, if any.
fn insert_publication_row(
    batch: &Batch<'_>,
    id: i64,
    name: Option<&str>,
    principal: Option<&str>,
    evidence: Option<&PublicationEvidence>,
) -> Result<()> {
    let staged = evidence.is_some_and(|evidence| evidence.staged);
    batch
        .transaction()
        .execute(
            "INSERT INTO publications (namespace, id, name, principal, committed_at,
                                       principal_kind, workload, staged, approver)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                batch.namespace(),
                id,
                name,
                principal,
                now_millis(),
                evidence.map(|evidence| evidence.principal_kind.as_str()),
                evidence.and_then(|evidence| evidence.workload.as_deref()),
                i64::from(staged),
                evidence.and_then(|evidence| evidence.approver.as_deref()),
            ],
        )
}

const ADD_MEMBER: DialectSql = DialectSql::with_mysql(
    "INSERT INTO publication_members
       (namespace, publication, ecosystem, name, version, artifact)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
     ON CONFLICT DO NOTHING",
    "INSERT INTO publication_members
       (namespace, publication, ecosystem, name, version, artifact)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
     ON DUPLICATE KEY UPDATE namespace = publication_members.namespace",
);

fn insert_publication(
    batch: &Batch<'_>,
    request: Option<&PublicationRequest>,
    principal: Option<&str>,
    members: &[ArtifactMember],
    name_taken: bool,
) -> Result<()> {
    let id = to_column(batch.generation());
    let name = request.and_then(|request| request.name.as_deref());
    // The batch holds the write lock, so no other commit takes the name
    // between its read and this insert.
    if let Some(name) = name
        && name_taken
    {
        return Err(RegistryError::AdminConflict {
            reason: format!("a publication named {name} already exists"),
        });
    }
    insert_publication_row(
        batch,
        id,
        name,
        principal,
        request.and_then(|request| request.evidence.as_ref()),
    )?;
    for member in members {
        batch
            .transaction()
            .execute(
                ADD_MEMBER.get(batch.transaction().dialect()),
                params![
                    batch.namespace(),
                    id,
                    member.ecosystem.as_str(),
                    member.name,
                    member.version,
                    member.artifact,
                ],
            )?;
    }
    Ok(())
}

/// The read of whether the namespace already gave the publication name
/// `name` to a publication, for [`record`].
pub(super) fn name_query<'query>(namespace: &'query str, name: &'query str) -> Query<'query> {
    query!("SELECT 1 FROM publications WHERE namespace = ?1 AND name = ?2", namespace, name)
}

/// The publication `id_or_name` names in `namespace`: a decimal number is an
/// id, since a publication name never is one, and anything else a name.
pub(super) fn publication(
    connection: &dyn Connection,
    namespace: &str,
    id_or_name: &str,
) -> Result<Option<Publication>> {
    let decimal = !id_or_name.is_empty() && id_or_name.bytes().all(|byte| byte.is_ascii_digit());
    let (by_id, by_name) =
        if decimal { (id_or_name.parse::<i64>().ok(), None) } else { (None, Some(id_or_name)) };
    let row = connection.query_optional(
        "SELECT id, name, principal, committed_at, principal_kind, workload, staged, approver
         FROM publications
         WHERE namespace = ?1 AND (id = ?2 OR name = ?3)",
        params![namespace, by_id, by_name],
    )?;
    let Some(mut row) = row else { return Ok(None) };
    let principal_kind: Option<String> = row.get(4)?;
    let workload: Option<String> = row.get(5)?;
    // Rows written before step 5 hold NULL here, not 0.
    let staged = row
        .get::<Option<i64>>(6)?
        .is_some_and(|value| value != 0);
    let approver: Option<String> = row.get(7)?;
    let evidence = principal_kind.map(|principal_kind| PublicationEvidence {
        principal_kind,
        workload,
        staged,
        approver,
    });
    let publication = Publication {
        namespace: namespace.to_string(),
        id: to_generation(row.get(0)?),
        name: row.get(1)?,
        publisher: row.get(2)?,
        committed_at: iso_from_unix_millis(row.get(3)?),
        members: Vec::new(),
        evidence,
    };
    with_members(connection, publication).map(Some)
}

fn with_members(connection: &dyn Connection, mut publication: Publication) -> Result<Publication> {
    let rows = connection.query(
        "SELECT ecosystem, name, version, artifact FROM publication_members
         WHERE namespace = ?1 AND publication = ?2 ORDER BY ecosystem, name, version, artifact",
        params![publication.namespace, to_column(publication.id)],
    )?;
    publication.members = members(rows)?;
    Ok(publication)
}

/// The publication that introduced `version` of `key`.
pub(super) fn initial_publication(
    connection: &dyn Connection,
    key: &PackageKey,
    version: &str,
) -> Result<Option<Publication>> {
    let (namespace, ecosystem, name) = key.params();
    let id: Option<i64> = connection
        .query_one(
            "SELECT MIN(publication) FROM publication_members
             WHERE namespace = ?1 AND ecosystem = ?2 AND name = ?3 AND version = ?4",
            params![namespace, ecosystem, name, version],
        )?
        .get(0)?;
    id.map(|id| publication(connection, namespace, &id.to_string()))
        .unwrap_or(Ok(None))
}
