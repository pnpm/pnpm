use super::{
    ECOSYSTEM,
    publication::{
        MavenTarget,
        authorize_maven_publish,
        authorize_owner_publish,
        bad_request,
        read_limited_body,
        with_auth_challenge,
    },
};
use crate::server::{
    Action,
    AppState,
    Ownership,
    RegistrySource,
    authorize_package,
    authorize_with_ownership,
    documents::{
        HostedDocument,
        read_hosted_document,
    },
    private_no_cache,
    pypi::upload_errors,
    require_admin,
    resolve_write_target_for,
};
use axum::{
    extract::Request,
    http::StatusCode,
    response::{
        IntoResponse,
        Response,
    },
};
use pnpr_error::RegistryError;
use pnpr_maven::{
    ArtifactDigests,
    ChecksumAlgorithm,
    MavenDocument,
    MavenPath,
    ParsedSnapshotMetadata,
    SnapshotMetadata,
    is_maven_timestamp,
    parse_artifact_metadata,
    parse_maven_path,
    parse_snapshot_metadata,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_storage::{
    DOCUMENT_WRITE_RETRIES,
    DocumentUpdate,
};

const CHECKSUM_BODY_LIMIT: usize = 4096;
const METADATA_BODY_LIMIT: usize = 4 * 1024 * 1024;

pub(super) async fn handle_delete(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    path_str: &str,
) -> Response {
    let response = match delete_inner(state, identity, registry, path_str).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => with_auth_challenge(upload_errors::response(err)),
    };
    private_no_cache(response)
}

pub(super) async fn put_artifact_checksum(
    state: &AppState,
    target: &MavenTarget,
    version: &str,
    filename: &str,
    alg: ChecksumAlgorithm,
    request: Request,
) -> Result<StatusCode, RegistryError> {
    let bytes = read_limited_body(request, CHECKSUM_BODY_LIMIT).await?;
    let text = String::from_utf8(bytes).map_err(|_| bad_request("checksum must be UTF-8 text"))?;
    let _guard = state.inner.locks.packages.lock(target.key.as_str()).await;
    let doc = read_authorized_doc(state, target).await?;
    let file = doc.find_file(version, filename).ok_or(RegistryError::NotFound)?;
    if !file.digests.verify(alg, &text) {
        return Err(bad_request(format!(
            "uploaded {} checksum does not match {version}/{filename}",
            alg.extension(),
        )));
    }
    Ok(StatusCode::CREATED)
}

enum FallbackOutcome {
    Handled(StatusCode),
    Mismatch(RegistryError),
    NotApplicable,
}

pub(super) async fn put_disambiguated_metadata(
    state: &AppState,
    caller: (&Identity, Option<&str>),
    snap: (&str, &str, &str, Option<ChecksumAlgorithm>),
    fallback: (&str, &str, Option<ChecksumAlgorithm>),
    request: Request,
) -> Result<StatusCode, RegistryError> {
    let (snap_auth, fb_auth) =
        authorize_either_target(state, caller, (snap.0, snap.1), (fallback.0, fallback.1)).await?;
    let limit = if snap.3.is_some() { CHECKSUM_BODY_LIMIT } else { METADATA_BODY_LIMIT };
    let bytes = read_limited_body(request, limit).await?;
    let fallback_mismatch =
        match try_disambiguated_fallback(state, fb_auth, fallback, snap.3, &bytes).await? {
            FallbackOutcome::Handled(status) => return Ok(status),
            FallbackOutcome::Mismatch(err) => Some(err),
            FallbackOutcome::NotApplicable => None,
        };
    let snap_result = match snap_auth {
        Ok(snap_target) => put_snapshot_metadata_bytes(state, &snap_target, snap, bytes).await,
        Err(err) => Err(err),
    };
    match (snap_result, fallback_mismatch) {
        (Err(RegistryError::NotFound), Some(mismatch)) => Err(mismatch),
        (result, _) => result,
    }
}

async fn try_disambiguated_fallback(
    state: &AppState,
    fb_auth: Result<MavenTarget, RegistryError>,
    (fb_group, fb_artifact, fb_checksum): (&str, &str, Option<ChecksumAlgorithm>),
    snap_checksum: Option<ChecksumAlgorithm>,
    bytes: &[u8],
) -> Result<FallbackOutcome, RegistryError> {
    if snap_checksum.is_none() {
        return Ok(
            match try_fallback_metadata_xml(state, fb_auth, (fb_group, fb_artifact), bytes).await? {
                Some(status) => FallbackOutcome::Handled(status),
                None => FallbackOutcome::NotApplicable,
            },
        );
    }
    if let (Some(alg), Ok(fb_target)) = (fb_checksum, &fb_auth) {
        return try_fallback_metadata_checksum(state, fb_target, (alg, bytes)).await;
    }
    Ok(FallbackOutcome::NotApplicable)
}

async fn authorize_either_target(
    state: &AppState,
    caller: (&Identity, Option<&str>),
    snap: (&str, &str),
    fallback: (&str, &str),
) -> Result<(Result<MavenTarget, RegistryError>, Result<MavenTarget, RegistryError>), RegistryError>
{
    let snap_auth = authorize_candidate_target(state, caller, snap).await;
    let fb_auth = authorize_candidate_target(state, caller, fallback).await;
    match (snap_auth, fb_auth) {
        (Err(snap_err), Err(fb_err)) => {
            if matches!(snap_err, RegistryError::NotFound | RegistryError::BadRequest { .. })
                && !matches!(fb_err, RegistryError::NotFound)
            {
                Err(fb_err)
            } else {
                Err(snap_err)
            }
        }
        other => Ok(other),
    }
}

async fn authorize_candidate_target(
    state: &AppState,
    (identity, registry): (&Identity, Option<&str>),
    (group_id, artifact_id): (&str, &str),
) -> Result<MavenTarget, RegistryError> {
    let key = CanonicalPackageName::parse(&format!("{group_id}/{artifact_id}"), ECOSYSTEM)?;
    authorize_maven_publish(state, identity, registry, &key).await
}

async fn try_fallback_metadata_xml(
    state: &AppState,
    fb_auth: Result<MavenTarget, RegistryError>,
    (fb_group, fb_artifact): (&str, &str),
    bytes: &[u8],
) -> Result<Option<StatusCode>, RegistryError> {
    let Ok(parsed) = parse_artifact_metadata(bytes) else {
        return Ok(None);
    };
    if parsed.group_id != fb_group || parsed.artifact_id != fb_artifact {
        return Ok(None);
    }
    let fb_target = fb_auth?;
    let _guard = state.inner.locks.packages.lock(fb_target.key.as_str()).await;
    persist_artifact_metadata(state, &fb_target, ArtifactDigests::compute_all(bytes)).await?;
    Ok(Some(StatusCode::CREATED))
}

async fn try_fallback_metadata_checksum(
    state: &AppState,
    fb_target: &MavenTarget,
    (alg, bytes): (ChecksumAlgorithm, &[u8]),
) -> Result<FallbackOutcome, RegistryError> {
    let _guard = state.inner.locks.packages.lock(fb_target.key.as_str()).await;
    let Some(doc) = read_hosted_document::<MavenDocument>(
        state,
        &fb_target.publisher,
        &fb_target.registry,
        &fb_target.key,
    )
    .await?
    else {
        return Ok(FallbackOutcome::NotApplicable);
    };
    if authorize_owner_publish(state, fb_target, &doc).is_err() {
        return Ok(FallbackOutcome::NotApplicable);
    }
    let Some(expected) = artifact_metadata_digests(&doc) else {
        return Ok(FallbackOutcome::NotApplicable);
    };
    Ok(match verify_digests_checksum(&expected, alg, bytes.to_vec()) {
        Ok(()) => FallbackOutcome::Handled(StatusCode::CREATED),
        Err(err) => FallbackOutcome::Mismatch(err),
    })
}

fn artifact_metadata_digests(doc: &MavenDocument) -> Option<ArtifactDigests> {
    doc.metadata_digests
        .clone()
        .or_else(|| {
            doc.render_artifact_metadata().map(|xml| ArtifactDigests::compute_all(xml.as_bytes()))
        })
}

pub(super) async fn put_artifact_metadata(
    state: &AppState,
    target: &MavenTarget,
    (group_id, artifact_id, checksum): (&str, &str, Option<ChecksumAlgorithm>),
    request: Request,
) -> Result<StatusCode, RegistryError> {
    let limit = if checksum.is_some() { CHECKSUM_BODY_LIMIT } else { METADATA_BODY_LIMIT };
    let bytes = read_limited_body(request, limit).await?;
    if let Some(alg) = checksum {
        let _guard = state.inner.locks.packages.lock(target.key.as_str()).await;
        let doc = read_authorized_doc(state, target).await?;
        let expected = artifact_metadata_digests(&doc).ok_or(RegistryError::NotFound)?;
        verify_digests_checksum(&expected, alg, bytes)?;
        return Ok(StatusCode::CREATED);
    }
    let parsed = parse_artifact_metadata(&bytes).map_err(bad_request)?;
    if parsed.group_id != group_id || parsed.artifact_id != artifact_id {
        return Err(bad_request("maven-metadata.xml coordinates do not match upload path"));
    }
    let digests = ArtifactDigests::compute_all(&bytes);
    let _guard = state.inner.locks.packages.lock(target.key.as_str()).await;
    persist_artifact_metadata(state, target, digests).await?;
    Ok(StatusCode::CREATED)
}

pub(super) async fn put_snapshot_metadata(
    state: &AppState,
    target: &MavenTarget,
    (group_id, artifact_id, version, checksum): (&str, &str, &str, Option<ChecksumAlgorithm>),
    request: Request,
) -> Result<StatusCode, RegistryError> {
    let limit = if checksum.is_some() { CHECKSUM_BODY_LIMIT } else { METADATA_BODY_LIMIT };
    let bytes = read_limited_body(request, limit).await?;
    put_snapshot_metadata_bytes(state, target, (group_id, artifact_id, version, checksum), bytes)
        .await
}

async fn put_snapshot_metadata_bytes(
    state: &AppState,
    target: &MavenTarget,
    (group_id, artifact_id, version, checksum): (&str, &str, &str, Option<ChecksumAlgorithm>),
    bytes: Vec<u8>,
) -> Result<StatusCode, RegistryError> {
    let _guard = state.inner.locks.packages.lock(target.key.as_str()).await;
    if let Some(alg) = checksum {
        let doc = read_authorized_doc(state, target).await?;
        let expected = doc.versions
            .get(version)
            .and_then(|entry| entry.snapshot.as_ref())
            .and_then(|snap| snap.uploaded_digests.clone())
            .or_else(|| {
                doc.render_snapshot_metadata(version)
                    .map(|xml| ArtifactDigests::compute_all(xml.as_bytes()))
            })
            .ok_or(RegistryError::NotFound)?;
        verify_digests_checksum(&expected, alg, bytes)?;
        return Ok(StatusCode::CREATED);
    }
    let uploaded_digests = Some(ArtifactDigests::compute_all(&bytes));
    let mut parsed = parse_snapshot_metadata(&bytes).map_err(bad_request)?;
    check_snapshot_metadata(&parsed, (group_id, artifact_id, version))?;
    parsed.snapshot.uploaded_digests = uploaded_digests;
    persist_snapshot_metadata(state, target, (group_id, artifact_id, version), parsed.snapshot)
        .await?;
    Ok(StatusCode::CREATED)
}

fn check_snapshot_metadata(
    parsed: &ParsedSnapshotMetadata,
    (group_id, artifact_id, version): (&str, &str, &str),
) -> Result<(), RegistryError> {
    if parsed.group_id != group_id || parsed.artifact_id != artifact_id || parsed.version != version
    {
        return Err(bad_request(
            "snapshot maven-metadata.xml coordinates do not match upload path",
        ));
    }
    if parsed.snapshot.last_updated
        .as_deref()
        .is_some_and(|value| !is_maven_timestamp(value))
    {
        return Err(bad_request(
            "snapshot maven-metadata.xml <lastUpdated> must be yyyyMMddHHmmss",
        ));
    }
    Ok(())
}

fn verify_digests_checksum(
    digests: &ArtifactDigests,
    alg: ChecksumAlgorithm,
    bytes: Vec<u8>,
) -> Result<(), RegistryError> {
    let text = String::from_utf8(bytes).map_err(|_| bad_request("checksum must be UTF-8"))?;
    if !digests.verify(alg, &text) {
        return Err(bad_request("metadata checksum mismatch"));
    }
    Ok(())
}

async fn read_authorized_doc(
    state: &AppState,
    target: &MavenTarget,
) -> Result<MavenDocument, RegistryError> {
    let doc = read_hosted_document::<MavenDocument>(
        state,
        &target.publisher,
        &target.registry,
        &target.key,
    )
    .await?
    .ok_or(RegistryError::NotFound)?;
    authorize_owner_publish(state, target, &doc)?;
    Ok(doc)
}

async fn persist_artifact_metadata(
    state: &AppState,
    target: &MavenTarget,
    digests: ArtifactDigests,
) -> Result<(), RegistryError> {
    update_owned_maven_document(state, target, |doc| {
        if doc.metadata_digests.as_ref() == Some(&digests) {
            return false;
        }
        doc.metadata_digests = Some(digests.clone());
        true
    })
    .await
}

async fn persist_snapshot_metadata(
    state: &AppState,
    target: &MavenTarget,
    (group_id, artifact_id, version): (&str, &str, &str),
    snapshot: SnapshotMetadata,
) -> Result<(), RegistryError> {
    update_owned_maven_document(state, target, |doc| {
        let addition = MavenDocument::snapshot_metadata_addition(
            group_id,
            artifact_id,
            version,
            snapshot.clone(),
        );
        doc.merge(addition)
    })
    .await
}

async fn update_owned_maven_document(
    state: &AppState,
    target: &MavenTarget,
    mut mutate: impl FnMut(&mut MavenDocument) -> bool,
) -> Result<(), RegistryError> {
    let storage = state.inner.storage.for_hosted(&target.namespace, ECOSYSTEM);
    let hosted = RegistrySource::Hosted(target.registry.clone());
    let mut found = false;
    let outcome = storage.update_hosted_document_with_retry(
        &target.key,
        DOCUMENT_WRITE_RETRIES,
        None,
        |existing| {
            let Some(bytes) = existing else {
                found = false;
                return Err(RegistryError::NotFound);
            };
            found = true;
            let mut doc = MavenDocument::parse(bytes)?;
            let ownership = Ownership::Owners(doc.owners());
            authorize_with_ownership(
                state,
                &target.publisher,
                &hosted,
                (target.key.as_str(), &ownership),
                Action::Publish,
            )?;
            Ok(mutate(&mut doc).then(|| doc.to_bytes()))
        },
    )
    .await?;
    if !found && matches!(outcome, DocumentUpdate::NotFound) {
        return Err(RegistryError::NotFound);
    }
    Ok(())
}

async fn delete_inner(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    path_str: &str,
) -> Result<(), RegistryError> {
    let path = parse_maven_path(path_str).map_err(bad_request)?;
    let package_name = path.package_name();
    let MavenPath::ArtifactFile {
        version, filename, checksum: None, ..
    } = path
    else {
        return Err(RegistryError::NotFound);
    };
    let key = CanonicalPackageName::parse(&package_name, ECOSYSTEM)?;
    require_admin(state, identity, "delete", format!("Maven file {version}/{filename}"))?;
    let target = resolve_write_target_for(state, identity, registry, ECOSYSTEM, &key)?;
    let _guard = state.inner.locks.packages.lock(key.as_str()).await;
    let hosted = RegistrySource::Hosted(target.source.clone());
    authorize_package(
        state,
        identity,
        &hosted,
        key.as_str(),
        Action::Annotate,
        Some(&target.namespace),
    )
    .await?;
    let outcome = state.inner.storage
        .for_hosted(&target.namespace, ECOSYSTEM)
        .update_hosted_document_with_retry(&key, DOCUMENT_WRITE_RETRIES, None, |existing| {
            remove_version_file(existing, &version, &filename)
        })
        .await?;
    if matches!(outcome, DocumentUpdate::NotFound) {
        return Err(RegistryError::NotFound);
    }
    Ok(())
}

fn remove_version_file(
    existing: Option<&[u8]>,
    version: &str,
    filename: &str,
) -> Result<Option<Vec<u8>>, RegistryError> {
    let Some(bytes) = existing else {
        return Ok(None);
    };
    let mut doc = MavenDocument::parse(bytes)?;
    let Some(entry) = doc.versions.get_mut(version) else {
        return Ok(None);
    };
    if entry.files.remove(filename).is_none() {
        return Ok(None);
    }
    if entry.files.is_empty() {
        doc.versions.remove(version);
    }
    Ok(Some(doc.to_bytes()))
}
