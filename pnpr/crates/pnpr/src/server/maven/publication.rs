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
        stage_hosted_slot,
    },
    private_no_cache,
    publishing::{
        PublishTarget,
        cleanup_tmp_slots,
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
use futures_util::StreamExt as _;
use pnpr_error::RegistryError;
use pnpr_maven::{
    ArtifactDigests,
    DigestHasher,
    MavenArtifactFile,
    MavenDocument,
    MavenFileKind,
    MavenPath,
    is_snapshot_version,
    parse_artifact_metadata_fallback,
    parse_maven_path,
    validate_artifact_filename,
    verify_gradle_module_coordinates,
    verify_pom_coordinates,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_storage::BlobId;
use tokio::io::AsyncWriteExt as _;

const CHALLENGE: &str = r#"Basic realm="pnpr""#;
const MAX_COORDINATE_METADATA_BYTES: usize = 2 * 1024 * 1024;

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
    let fallback = parse_artifact_metadata_fallback(path_str);
    let key = CanonicalPackageName::parse(&path.package_name(), ECOSYSTEM)?;
    let target = authorize_maven_publish(state, identity, registry, &key).await?;
    dispatch_put_path(state, (identity, registry, &target), (&path, fallback.as_ref()), request)
        .await
}

async fn dispatch_put_path(
    state: &AppState,
    (identity, registry, target): (&Identity, Option<&str>, &MavenTarget),
    (path, fallback): (&MavenPath, Option<&MavenPath>),
    request: Request,
) -> Result<StatusCode, RegistryError> {
    match path {
        MavenPath::ArtifactMetadata { group_id, artifact_id, checksum } => {
            management::put_artifact_metadata(
                state,
                target,
                (group_id, artifact_id, *checksum),
                request,
            )
            .await
        }
        MavenPath::SnapshotMetadata {
            group_id,
            artifact_id,
            version,
            checksum,
        } => {
            dispatch_snapshot_put(
                state,
                (identity, registry, target),
                ((group_id, artifact_id, version, *checksum), fallback),
                request,
            )
            .await
        }
        MavenPath::ArtifactFile {
            group_id,
            artifact_id,
            version,
            filename,
            checksum,
        } => {
            dispatch_artifact_put(
                state,
                target,
                (group_id, artifact_id, version, filename, *checksum),
                request,
            )
            .await
        }
    }
}

async fn dispatch_artifact_put(
    state: &AppState,
    target: &MavenTarget,
    (group_id, artifact_id, version, filename, checksum): (
        &str,
        &str,
        &str,
        &str,
        Option<pnpr_maven::ChecksumAlgorithm>,
    ),
    request: Request,
) -> Result<StatusCode, RegistryError> {
    match checksum {
        Some(alg) => {
            management::put_artifact_checksum(state, target, version, filename, alg, request).await
        }
        None => {
            put_artifact_file(state, target, (group_id, artifact_id, version, filename), request)
                .await
        }
    }
}

async fn dispatch_snapshot_put(
    state: &AppState,
    (identity, registry, target): (&Identity, Option<&str>, &MavenTarget),
    ((group_id, artifact_id, version, checksum), fallback): (
        (&str, &str, &str, Option<pnpr_maven::ChecksumAlgorithm>),
        Option<&MavenPath>,
    ),
    request: Request,
) -> Result<StatusCode, RegistryError> {
    if let Some(MavenPath::ArtifactMetadata {
        group_id: fb_g,
        artifact_id: fb_a,
        checksum: fb_c,
    }) = fallback
    {
        return management::put_disambiguated_metadata(
            state,
            (identity, registry),
            (target, (group_id, artifact_id, version, checksum)),
            (fb_g, fb_a, *fb_c),
            request,
        )
        .await;
    }
    management::put_snapshot_metadata(
        state,
        target,
        (group_id, artifact_id, version, checksum),
        request,
    )
    .await
}

async fn put_artifact_file(
    state: &AppState,
    target: &MavenTarget,
    (group_id, artifact_id, version, filename): (&str, &str, &str, &str),
    request: Request,
) -> Result<StatusCode, RegistryError> {
    let kind = validate_artifact_filename(artifact_id, version, filename).map_err(bad_request)?;
    let artifact_key = format!("{version}/{filename}");
    let storage = state.inner.storage.for_hosted(&target.namespace, ECOSYSTEM);
    let max_bytes = usize::try_from(state.max_tarball_bytes()).unwrap_or(usize::MAX);
    let (slot, size, digests) = match kind {
        MavenFileKind::Pom | MavenFileKind::GradleModule => {
            let bytes =
                read_limited_body(request, max_bytes.min(MAX_COORDINATE_METADATA_BYTES)).await?;
            verify_coordinate_kind(kind, (group_id, artifact_id, version), &bytes)?;
            let digests = ArtifactDigests::compute_all(&bytes);
            let slot = storage.reserve_hosted_blob(&target.key, &artifact_key).await?;
            let slot = slot.write_bytes(&bytes).await?;
            (slot, bytes.len() as u64, digests)
        }
        MavenFileKind::Other => {
            let slot = storage.reserve_hosted_blob(&target.key, &artifact_key).await?;
            let (size, digests) = stream_to_slot(&slot.tmp_path, request, max_bytes).await?;
            (slot, size, digests)
        }
    };
    commit_uploaded_slot(
        state,
        target,
        (group_id, artifact_id, version, filename),
        (slot, size, digests),
    )
    .await
}

async fn stream_to_slot(
    path: &std::path::Path,
    request: Request,
    max_bytes: usize,
) -> Result<(u64, ArtifactDigests), RegistryError> {
    let mut file = tokio::fs::File::create(path).await?;
    let mut hasher = DigestHasher::new();
    let mut total = 0usize;
    let mut stream = request.into_body().into_data_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|_| bad_request("failed reading upload body"))?;
        total = total
            .checked_add(bytes.len())
            .filter(|sum| *sum <= max_bytes)
            .ok_or_else(|| bad_request(format!("upload body exceeds {max_bytes} bytes")))?;
        hasher.update(&bytes);
        file.write_all(&bytes).await?;
    }
    file.flush().await?;
    Ok((total as u64, hasher.finalize()))
}

async fn commit_uploaded_slot(
    state: &AppState,
    target: &MavenTarget,
    (group_id, artifact_id, version, filename): (&str, &str, &str, &str),
    (slot, size, digests): (pnpr_storage::BlobSlot, u64, ArtifactDigests),
) -> Result<StatusCode, RegistryError> {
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
        cleanup_tmp_slots(vec![slot]).await;
        if existing.digests == digests {
            return Ok(StatusCode::CREATED);
        }
        return Err(RegistryError::AdminConflict {
            reason: format!("Maven release artifact {version}/{filename} is immutable"),
        });
    }
    let blob_id = BlobId::parse(&format!("sha256-{}", digests.sha256))
        .expect("sha256 digest always builds a valid BlobId");
    let file_entry = MavenArtifactFile { filename: filename.to_owned(), size, digests };
    let addition = MavenDocument::single_file_addition(
        group_id,
        artifact_id,
        version,
        file_entry,
        Some(maven_timestamp_now()),
    );
    let hosted = HostedTarget {
        namespace: &target.namespace,
        registry: &target.registry,
        publisher: &target.publisher,
    };
    let staged =
        stage_hosted_slot(state, &hosted, (&target.key, blob_id, slot), &|_| Ok(()), addition)
            .await?;
    commit_publishes(state, vec![staged]).await?;
    Ok(StatusCode::CREATED)
}

pub(super) fn verify_artifact_payload(
    group_id: &str,
    artifact_id: &str,
    version: &str,
    filename: &str,
    bytes: &[u8],
) -> Result<(), RegistryError> {
    let kind = validate_artifact_filename(artifact_id, version, filename).map_err(bad_request)?;
    verify_coordinate_kind(kind, (group_id, artifact_id, version), bytes)
}

fn verify_coordinate_kind(
    kind: MavenFileKind,
    (group_id, artifact_id, version): (&str, &str, &str),
    bytes: &[u8],
) -> Result<(), RegistryError> {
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
