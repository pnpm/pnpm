use super::{
    ECOSYSTEM,
    management,
    maven_timestamp_now,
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
        HostedTarget,
        read_hosted_document,
        stage_hosted_artifacts,
    },
    private_no_cache,
    publishing::{
        PublishTarget,
        commit_publishes,
        resolve_publish_target_for,
    },
    pypi::upload_errors,
};
use axum::{
    body::to_bytes,
    extract::Request,
    http::{
        StatusCode,
        header,
    },
    response::{
        IntoResponse,
        Response,
    },
};
use pnpr_error::RegistryError;
use pnpr_maven::{
    ArtifactDigests,
    MavenArtifactFile,
    MavenDocument,
    MavenFileKind,
    MavenPath,
    is_snapshot_version,
    parse_maven_path,
    validate_artifact_filename,
    verify_gradle_module_coordinates,
    verify_pom_coordinates,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;

const CHALLENGE: &str = r#"Basic realm="pnpr""#;

/// Authorized write target for a hosted Maven publication.
pub(in crate::server) struct MavenTarget {
    pub(super) key: CanonicalPackageName,
    pub(super) namespace: String,
    pub(super) registry: String,
    pub(super) publisher: Identity,
}

pub(in crate::server) async fn authorize_maven_publish(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    key: &CanonicalPackageName,
) -> Result<MavenTarget, RegistryError> {
    let package = key.as_str();
    let (source, namespace) =
        match resolve_publish_target_for(state, identity, registry, ECOSYSTEM, package) {
            PublishTarget::Hosted { source, namespace } => (source, namespace),
            PublishTarget::Reject(reason) => return Err(RegistryError::BadRequest { reason }),
            PublishTarget::Denied(err) => return Err(err),
            PublishTarget::NotFound => return Err(RegistryError::NotFound),
        };
    let hosted = RegistrySource::Hosted(source.clone());
    authorize_package(state, identity, &hosted, package, Action::Publish, Some(&namespace)).await?;
    Ok(MavenTarget { key: key.clone(), namespace, registry: source, publisher: identity.clone() })
}

pub(super) async fn handle_put(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    path_str: &str,
    request: Request,
) -> Response {
    if matches!(identity, Identity::Anonymous) {
        return with_auth_challenge(upload_errors::response(RegistryError::Unauthenticated {
            resource: "Maven repository uploads".to_owned(),
        }));
    }
    let response = match put_inner(state, identity, registry, path_str, request).await {
        Ok(status) => status.into_response(),
        Err(err) => with_auth_challenge(upload_errors::response(err)),
    };
    private_no_cache(response)
}

async fn put_inner(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    path_str: &str,
    request: Request,
) -> Result<StatusCode, RegistryError> {
    let path = parse_maven_path(path_str).map_err(bad_request)?;
    let key = CanonicalPackageName::parse(&path.package_name(), ECOSYSTEM)?;
    let target = authorize_maven_publish(state, identity, registry, &key).await?;
    match &path {
        MavenPath::ArtifactMetadata { group_id, artifact_id, checksum } => {
            let coords = (group_id.as_str(), artifact_id.as_str(), *checksum);
            management::put_artifact_metadata(state, &target, coords, request).await
        }
        MavenPath::SnapshotMetadata {
            group_id,
            artifact_id,
            version,
            checksum,
        } => {
            let coords = (group_id.as_str(), artifact_id.as_str(), version.as_str(), *checksum);
            management::put_snapshot_metadata(state, &target, coords, request).await
        }
        MavenPath::ArtifactFile {
            version,
            filename,
            checksum: Some(alg),
            ..
        } => {
            management::put_artifact_checksum(state, &target, version, filename, *alg, request)
                .await
        }
        MavenPath::ArtifactFile {
            group_id,
            artifact_id,
            version,
            filename,
            checksum: None,
        } => {
            let coords =
                (group_id.as_str(), artifact_id.as_str(), version.as_str(), filename.as_str());
            put_artifact_file(state, &target, coords, request).await
        }
    }
}

async fn put_artifact_file(
    state: &AppState,
    target: &MavenTarget,
    (group_id, artifact_id, version, filename): (&str, &str, &str, &str),
    request: Request,
) -> Result<StatusCode, RegistryError> {
    let limit = usize::try_from(state.max_tarball_bytes()).unwrap_or(usize::MAX);
    let bytes = read_limited_body(request, limit).await?;
    verify_artifact_payload(group_id, artifact_id, version, filename, &bytes)?;
    let digests = ArtifactDigests::compute_all(&bytes);
    let _guard = state.inner.locks.packages.lock(target.key.as_str()).await;
    if let Some(doc) = read_hosted_document::<MavenDocument>(
        state,
        &target.publisher,
        &target.registry,
        &target.key,
    )
    .await?
        && let Some(existing) = doc.find_file(version, filename)
        && !is_snapshot_version(version)
    {
        if existing.digests == digests {
            return Ok(StatusCode::CREATED);
        }
        return Err(RegistryError::AdminConflict {
            reason: format!("Maven release artifact {version}/{filename} is immutable"),
        });
    }
    stage_and_commit_single(
        state,
        target,
        (group_id, artifact_id, version, filename),
        bytes,
        digests,
    )
    .await?;
    Ok(StatusCode::CREATED)
}

async fn stage_and_commit_single(
    state: &AppState,
    target: &MavenTarget,
    (group_id, artifact_id, version, filename): (&str, &str, &str, &str),
    bytes: Vec<u8>,
    digests: ArtifactDigests,
) -> Result<(), RegistryError> {
    let file_entry =
        MavenArtifactFile { filename: filename.to_owned(), size: bytes.len() as u64, digests };
    let addition = MavenDocument::single_file_addition(
        group_id,
        artifact_id,
        version,
        file_entry,
        Some(maven_timestamp_now()),
    );
    let artifact_key = format!("{version}/{filename}");
    let hosted = HostedTarget {
        namespace: &target.namespace,
        registry: &target.registry,
        publisher: &target.publisher,
    };
    let staged = stage_hosted_artifacts(
        state,
        &hosted,
        &target.key,
        &[(artifact_key.as_str(), &bytes)],
        &|_| Ok(()),
        addition,
    )
    .await?;
    commit_publishes(state, vec![staged]).await
}

pub(super) fn verify_artifact_payload(
    group_id: &str,
    artifact_id: &str,
    version: &str,
    filename: &str,
    bytes: &[u8],
) -> Result<(), RegistryError> {
    let kind = validate_artifact_filename(artifact_id, version, filename).map_err(bad_request)?;
    match kind {
        MavenFileKind::Pom => {
            verify_pom_coordinates(bytes, group_id, artifact_id, version).map_err(bad_request)?;
        }
        MavenFileKind::GradleModule => {
            verify_gradle_module_coordinates(bytes, group_id, artifact_id, version)
                .map_err(bad_request)?;
        }
        MavenFileKind::Other => {}
    }
    Ok(())
}

pub(super) fn authorize_owner_publish(
    state: &AppState,
    target: &MavenTarget,
    doc: &MavenDocument,
) -> Result<(), RegistryError> {
    let hosted = RegistrySource::Hosted(target.registry.clone());
    let ownership = Ownership::Owners(doc.owners());
    authorize_with_ownership(
        state,
        &target.publisher,
        &hosted,
        (target.key.as_str(), &ownership),
        Action::Publish,
    )
}

pub(super) async fn read_limited_body(
    request: Request,
    limit: usize,
) -> Result<Vec<u8>, RegistryError> {
    to_bytes(request.into_body(), limit).await
        .map(|bytes| bytes.to_vec())
        .map_err(|_| bad_request(format!("upload body exceeds {limit} bytes or failed to read")))
}

pub(super) fn with_auth_challenge(mut response: Response) -> Response {
    if response.status() == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, header::HeaderValue::from_static(CHALLENGE));
    }
    response
}

pub(super) fn bad_request(reason: impl std::fmt::Display) -> RegistryError {
    RegistryError::BadRequest { reason: reason.to_string() }
}
