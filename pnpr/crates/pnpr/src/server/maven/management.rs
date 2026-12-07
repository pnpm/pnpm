use super::{
    ECOSYSTEM,
    publication::{
        MavenTarget,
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
    SnapshotMetadata,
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
    let doc = read_hosted_document::<MavenDocument>(
        state,
        &target.publisher,
        &target.registry,
        &target.key,
    )
    .await?
    .ok_or(RegistryError::NotFound)?;
    authorize_owner_publish(state, target, &doc)?;
    let file = doc.find_file(version, filename).ok_or(RegistryError::NotFound)?;
    if !file.digests.verify(alg, &text) {
        return Err(bad_request(format!(
            "uploaded {} checksum does not match {version}/{filename}",
            alg.extension(),
        )));
    }
    Ok(StatusCode::CREATED)
}

pub(super) async fn put_artifact_metadata(
    state: &AppState,
    target: &MavenTarget,
    (group_id, artifact_id, checksum): (&str, &str, Option<ChecksumAlgorithm>),
    request: Request,
) -> Result<StatusCode, RegistryError> {
    let limit = if checksum.is_some() { CHECKSUM_BODY_LIMIT } else { METADATA_BODY_LIMIT };
    let bytes = read_limited_body(request, limit).await?;
    let _guard = state.inner.locks.packages.lock(target.key.as_str()).await;
    let doc = read_hosted_document::<MavenDocument>(
        state,
        &target.publisher,
        &target.registry,
        &target.key,
    )
    .await?
    .ok_or(RegistryError::NotFound)?;
    authorize_owner_publish(state, target, &doc)?;
    if let Some(alg) = checksum {
        let xml = doc.render_artifact_metadata().ok_or(RegistryError::NotFound)?;
        verify_xml_checksum(&xml, alg, bytes)?;
        return Ok(StatusCode::CREATED);
    }
    let parsed = parse_artifact_metadata(&bytes).map_err(bad_request)?;
    if parsed.group_id != group_id || parsed.artifact_id != artifact_id {
        return Err(bad_request("maven-metadata.xml coordinates do not match upload path"));
    }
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
    let _guard = state.inner.locks.packages.lock(target.key.as_str()).await;
    if let Some(alg) = checksum {
        let doc = read_hosted_document::<MavenDocument>(
            state,
            &target.publisher,
            &target.registry,
            &target.key,
        )
        .await?
        .ok_or(RegistryError::NotFound)?;
        authorize_owner_publish(state, target, &doc)?;
        let xml = doc.render_snapshot_metadata(version).ok_or(RegistryError::NotFound)?;
        verify_xml_checksum(&xml, alg, bytes)?;
        return Ok(StatusCode::CREATED);
    }
    let parsed = parse_snapshot_metadata(&bytes).map_err(bad_request)?;
    if parsed.group_id != group_id || parsed.artifact_id != artifact_id || parsed.version != version
    {
        return Err(bad_request(
            "snapshot maven-metadata.xml coordinates do not match upload path",
        ));
    }
    persist_snapshot_metadata(state, target, group_id, artifact_id, version, parsed.snapshot)
        .await?;
    Ok(StatusCode::CREATED)
}

fn verify_xml_checksum(
    xml: &str,
    alg: ChecksumAlgorithm,
    bytes: Vec<u8>,
) -> Result<(), RegistryError> {
    let text = String::from_utf8(bytes).map_err(|_| bad_request("checksum must be UTF-8"))?;
    if !ArtifactDigests::compute_all(xml.as_bytes()).verify(alg, &text) {
        return Err(bad_request("metadata checksum mismatch"));
    }
    Ok(())
}

async fn persist_snapshot_metadata(
    state: &AppState,
    target: &MavenTarget,
    group_id: &str,
    artifact_id: &str,
    version: &str,
    snapshot: SnapshotMetadata,
) -> Result<(), RegistryError> {
    let storage = state.inner.storage.for_hosted(&target.namespace, ECOSYSTEM);
    let hosted = RegistrySource::Hosted(target.registry.clone());
    let outcome = storage.update_hosted_document_with_retry(
        &target.key,
        DOCUMENT_WRITE_RETRIES,
        None,
        |existing| {
            let Some(bytes) = existing else {
                return Err(RegistryError::NotFound);
            };
            let mut doc = MavenDocument::parse(bytes)?;
            let ownership = Ownership::Owners(doc.owners());
            authorize_with_ownership(
                state,
                &target.publisher,
                &hosted,
                (target.key.as_str(), &ownership),
                Action::Publish,
            )?;
            let addition = MavenDocument::snapshot_metadata_addition(
                group_id,
                artifact_id,
                version,
                snapshot.clone(),
            );
            Ok(doc.merge(addition).then(|| doc.to_bytes()))
        },
    )
    .await?;
    if matches!(outcome, DocumentUpdate::NotFound) {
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
    let MavenPath::ArtifactFile {
        version, filename, checksum: None, ..
    } = parse_maven_path(path_str).map_err(bad_request)?
    else {
        return Err(RegistryError::NotFound);
    };
    let path = parse_maven_path(path_str).map_err(bad_request)?;
    let key = CanonicalPackageName::parse(&path.package_name(), ECOSYSTEM)?;
    require_admin(state, identity, "delete", format!("Maven file {version}/{filename}"))?;
    let target = resolve_write_target_for(state, identity, registry, ECOSYSTEM, &key)?;
    let _guard = state.inner.locks.packages.lock(key.as_str()).await;
    let hosted = RegistrySource::Hosted(target.source.clone());
    let outcome = state.inner.storage
        .for_hosted(&target.namespace, ECOSYSTEM)
        .update_hosted_document_with_retry(&key, DOCUMENT_WRITE_RETRIES, None, |existing| {
            let Some(bytes) = existing else { return Ok(None) };
            let mut doc = MavenDocument::parse(bytes)?;
            let Some(entry) = doc.versions.get_mut(&version) else { return Ok(None) };
            if entry.files.remove(&filename).is_none() {
                return Ok(None);
            }
            if entry.files.is_empty() {
                doc.versions.remove(&version);
            }
            Ok(Some(doc.to_bytes()))
        })
        .await?;
    if matches!(outcome, DocumentUpdate::NotFound) {
        return Err(RegistryError::NotFound);
    }
    authorize_package(
        state,
        identity,
        &hosted,
        key.as_str(),
        Action::Annotate,
        Some(&target.namespace),
    )
    .await
}
