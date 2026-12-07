//! The Maven 2 repository surface.
//!
//! Serves hosted and upstream-proxied Maven artifacts, `maven-metadata.xml`
//! (both artifact-level and `<version>-SNAPSHOT/`), and sidecar checksums
//! (`.md5`, `.sha1`, `.sha256`, `.sha512`) under `/maven/` and `/maven/~<name>/`.

pub(super) use batch::{
    MavenPublication,
    parse_batch_maven_entry,
};
pub(in crate::server::maven) use responses::{
    apply_artifact_download_headers,
    apply_head,
    maven_timestamp_now,
    xml_or_checksum_response,
};

mod batch;
mod management;
mod publication;
mod responses;
mod upstream;

use responses::{
    etag_text_response,
    not_modified_with_etag,
};

use super::{
    AppState,
    AuthedCaller,
    RegistrySource,
    conditional_requests::is_not_modified,
    documents::read_hosted_document,
    ecosystem::{
        addressed_registry,
        caller_scoped,
    },
    hosted_read_namespace,
    not_found,
    package_owners::{
        MAX_OWNER_BODY_BYTES,
        OwnerChange,
        OwnerRequest,
        change_owners,
        list_owners,
        owner_routes,
    },
    package_responses::tarball_response,
    private_no_cache,
    resolve_ecosystem_source,
};
use axum::{
    Json,
    Router,
    body::{
        Body,
        to_bytes,
    },
    extract::{
        DefaultBodyLimit,
        Path,
        State,
    },
    http::{
        HeaderMap,
        Method,
        StatusCode,
        header,
    },
    response::{
        IntoResponse,
        Response,
    },
    routing::any,
};
use pnpr_maven::{
    ChecksumAlgorithm,
    MavenDocument,
    MavenPath,
    parse_artifact_metadata_fallback,
    parse_maven_path,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_registry::Ecosystem;

const ECOSYSTEM: Ecosystem = Ecosystem::Maven;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadMethod {
    Get,
    Head,
}

#[derive(Clone, Copy)]
struct ReadOptions<'req> {
    headers: &'req HeaderMap,
    method: ReadMethod,
}

pub(super) fn routes() -> Router<AppState> {
    let prefix = Ecosystem::Maven.base_path();
    Router::new()
        .route(&format!("{prefix}/-/owners/{{*name}}"), owner_routes::<MavenDocument>())
        .route(&format!("{prefix}/{{*path}}"), any(dispatch).layer(DefaultBodyLimit::disable()))
}

async fn dispatch(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    Path(raw_path): Path<String>,
    request: axum::extract::Request,
) -> Response {
    let (registry, inner_path) = split_registry_prefix(&raw_path);
    if let Some(owner_name) = strip_owners_prefix(inner_path) {
        return dispatch_named_owners(&state, &identity, registry, owner_name, request).await;
    }
    let headers = request.headers().clone();
    match *request.method() {
        Method::GET => {
            handle_get(&state, &identity, registry, inner_path, &headers, ReadMethod::Get).await
        }
        Method::HEAD => {
            handle_get(&state, &identity, registry, inner_path, &headers, ReadMethod::Head).await
        }
        Method::PUT => {
            publication::handle_put(&state, &identity, registry, inner_path, request).await
        }
        Method::DELETE => management::handle_delete(&state, &identity, registry, inner_path).await,
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

fn split_registry_prefix(raw_path: &str) -> (Option<&str>, &str) {
    let Some(after_tilde) = raw_path.strip_prefix('~') else {
        return (None, raw_path);
    };
    match after_tilde.split_once('/') {
        Some((registry, rest)) if !registry.is_empty() => (Some(registry), rest),
        _ => (Some(after_tilde), ""),
    }
}

fn strip_owners_prefix(path: &str) -> Option<&str> {
    path.strip_prefix("-/owners/")
}

async fn dispatch_named_owners(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    name: &str,
    request: axum::extract::Request,
) -> Response {
    let package = name.to_owned();
    let method = request.method().clone();
    let result = match method {
        Method::GET => {
            list_owners::<MavenDocument>(state, identity, registry, Some(&package)).await
        }
        Method::PUT | Method::DELETE => {
            let change = if method == Method::PUT { OwnerChange::Add } else { OwnerChange::Remove };
            let Ok(body) = to_bytes(request.into_body(), MAX_OWNER_BODY_BYTES).await else {
                return private_no_cache(StatusCode::BAD_REQUEST.into_response());
            };
            let req = OwnerRequest { registry, name: Some(&package), body };
            change_owners::<MavenDocument>(state, identity, req, change).await
        }
        _ => return StatusCode::METHOD_NOT_ALLOWED.into_response(),
    };
    private_no_cache(result.map(Json).into_response())
}

async fn handle_get(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    path_str: &str,
    headers: &HeaderMap,
    method: ReadMethod,
) -> Response {
    let Ok(maven_path) = parse_maven_path(path_str) else {
        return not_found();
    };
    let Some(target) = addressed_registry(state, registry, ECOSYSTEM) else {
        return not_found();
    };
    let opts = ReadOptions { headers, method };
    let Some(fallback_path) = parse_artifact_metadata_fallback(path_str) else {
        return try_resolve_get(state, (identity, &target, registry), &maven_path, opts)
            .await
            .unwrap_or_else(not_found);
    };
    resolve_disambiguated_get(
        state,
        (identity, &target, registry),
        (&maven_path, &fallback_path),
        opts,
    )
    .await
}

async fn resolve_disambiguated_get(
    state: &AppState,
    registry_scope: (&Identity, &str, Option<&str>),
    (primary, fallback): (&MavenPath, &MavenPath),
    opts: ReadOptions<'_>,
) -> Response {
    if let (
        MavenPath::SnapshotMetadata { checksum: Some(alg), .. },
        MavenPath::ArtifactMetadata { checksum: Some(_), .. },
    ) = (primary, fallback)
    {
        return resolve_disambiguated_checksum(
            state,
            registry_scope,
            (primary, fallback),
            *alg,
            opts,
        )
        .await;
    }
    resolve_disambiguated_document(state, registry_scope, (primary, fallback), opts).await
}

async fn resolve_disambiguated_checksum(
    state: &AppState,
    registry_scope: (&Identity, &str, Option<&str>),
    (primary, fallback): (&MavenPath, &MavenPath),
    alg: ChecksumAlgorithm,
    opts: ReadOptions<'_>,
) -> Response {
    let xml_primary = without_checksum(primary);
    let xml_fallback = without_checksum(fallback);
    let empty_headers = HeaderMap::new();
    let xml_opts = ReadOptions { headers: &empty_headers, method: ReadMethod::Get };
    let xml_resp = resolve_disambiguated_document(
        state,
        registry_scope,
        (&xml_primary, &xml_fallback),
        xml_opts,
    )
    .await;
    if !xml_resp.status().is_success() {
        return apply_head(xml_resp, opts.method == ReadMethod::Head);
    }
    let cache_control = xml_resp
        .headers()
        .get(header::CACHE_CONTROL)
        .cloned();
    let Ok(xml_bytes) = to_bytes(xml_resp.into_body(), upstream::METADATA_LIMIT).await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let mut sidecar = xml_or_checksum_response(&xml_bytes, Some(alg), opts.headers);
    if let Some(value) = cache_control {
        sidecar.headers_mut().insert(header::CACHE_CONTROL, value);
    }
    apply_head(sidecar, opts.method == ReadMethod::Head)
}

async fn resolve_disambiguated_document(
    state: &AppState,
    registry_scope: (&Identity, &str, Option<&str>),
    (primary, fallback): (&MavenPath, &MavenPath),
    opts: ReadOptions<'_>,
) -> Response {
    let primary_resp = try_resolve_get(state, registry_scope, primary, opts).await;
    if let Some(resp) = &primary_resp
        && is_success_or_not_modified(resp.status())
    {
        return primary_resp.expect("checked Some");
    }
    let primary_denied = primary_resp
        .as_ref()
        .is_some_and(|resp| {
            matches!(resp.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
        });
    let fallback_resp = try_resolve_get(state, registry_scope, fallback, opts).await;
    pick_disambiguated_response(primary_resp, fallback_resp, primary_denied)
}

fn pick_disambiguated_response(
    primary_resp: Option<Response>,
    fallback_resp: Option<Response>,
    primary_denied: bool,
) -> Response {
    match (primary_resp, fallback_resp) {
        (None, fb) => fb.unwrap_or_else(not_found),
        (Some(_), Some(fb)) if is_success_or_not_modified(fb.status()) => {
            if primary_denied {
                private_no_cache(fb)
            } else {
                fb
            }
        }
        (Some(prim), _) => prim,
    }
}

fn is_success_or_not_modified(status: StatusCode) -> bool {
    status.is_success() || status == StatusCode::NOT_MODIFIED
}

fn without_checksum(path: &MavenPath) -> MavenPath {
    match path {
        MavenPath::ArtifactMetadata { group_id, artifact_id, .. } => MavenPath::ArtifactMetadata {
            group_id: group_id.clone(),
            artifact_id: artifact_id.clone(),
            checksum: None,
        },
        MavenPath::SnapshotMetadata { group_id, artifact_id, version, .. } => {
            MavenPath::SnapshotMetadata {
                group_id: group_id.clone(),
                artifact_id: artifact_id.clone(),
                version: version.clone(),
                checksum: None,
            }
        }
        MavenPath::ArtifactFile {
            group_id,
            artifact_id,
            version,
            filename,
            ..
        } => MavenPath::ArtifactFile {
            group_id: group_id.clone(),
            artifact_id: artifact_id.clone(),
            version: version.clone(),
            filename: filename.clone(),
            checksum: None,
        },
    }
}

async fn try_resolve_get(
    state: &AppState,
    (identity, target, registry): (&Identity, &str, Option<&str>),
    maven_path: &MavenPath,
    opts: ReadOptions<'_>,
) -> Option<Response> {
    let key = CanonicalPackageName::parse(&maven_path.package_name(), ECOSYSTEM).ok()?;
    let is_head = opts.method == ReadMethod::Head;
    let response = match resolve_ecosystem_source(state, target, ECOSYSTEM, key.as_str()) {
        RegistrySource::Hosted(source) => {
            serve_hosted(state, (identity, &source, &key), maven_path, opts.headers, is_head).await?
        }
        source @ RegistrySource::Upstream(_) => {
            upstream::handle_upstream_get(
                state,
                (identity, &source, &key),
                maven_path,
                opts.headers,
                is_head,
            )
            .await?
        }
        RegistrySource::Unclaimed | RegistrySource::NotFound => return None,
    };
    Some(caller_scoped(state, ECOSYSTEM, registry, Some(key.as_str()), response))
}

async fn serve_hosted(
    state: &AppState,
    (identity, source, key): (&Identity, &str, &CanonicalPackageName),
    path: &MavenPath,
    headers: &HeaderMap,
    is_head: bool,
) -> Option<Response> {
    let doc = match read_hosted_document::<MavenDocument>(state, identity, source, key).await {
        Ok(Some(doc)) => doc,
        Ok(None) => return None,
        Err(err) => return Some(err.into_response()),
    };
    let response = match path {
        MavenPath::ArtifactMetadata { checksum, .. } => {
            let xml = doc.render_artifact_metadata()?;
            xml_or_checksum_response(xml.as_bytes(), *checksum, headers)
        }
        MavenPath::SnapshotMetadata { version, checksum, .. } => {
            let xml = doc.render_snapshot_metadata(version)?;
            xml_or_checksum_response(xml.as_bytes(), *checksum, headers)
        }
        MavenPath::ArtifactFile { version, filename, checksum, .. } => {
            serve_hosted_file(
                state,
                (identity, source, key),
                &doc,
                (version, filename, *checksum),
                (headers, is_head),
            )
            .await?
        }
    };
    Some(apply_head(response, is_head))
}

async fn serve_hosted_file(
    state: &AppState,
    (identity, source, key): (&Identity, &str, &CanonicalPackageName),
    doc: &MavenDocument,
    (version, filename, checksum): (&str, &str, Option<ChecksumAlgorithm>),
    (headers, is_head): (&HeaderMap, bool),
) -> Option<Response> {
    let entry = doc.find_file(version, filename)?;
    if let Some(alg) = checksum {
        let hex = entry.digests.get(alg)?;
        return Some(etag_text_response(hex.as_bytes(), "text/plain; charset=utf-8", headers));
    }
    let namespace = match hosted_read_namespace(state, identity, source, key.as_str()) {
        Ok(namespace) => namespace,
        Err(err) => return Some(err.into_response()),
    };
    let storage = state.inner.storage.for_hosted(&namespace, ECOSYSTEM);
    let blob = match storage.hosted_blob_of(key, &format!("{version}/{filename}")).await {
        Ok(Some(blob)) => blob,
        Ok(None) => return None,
        Err(err) => return Some(err.into_response()),
    };
    serve_hosted_blob_ref(&storage, &blob, filename, (headers, is_head)).await
}

async fn serve_hosted_blob_ref(
    storage: &pnpr_storage::Storage,
    blob: &pnpr_storage::database::BlobRef,
    filename: &str,
    (headers, is_head): (&HeaderMap, bool),
) -> Option<Response> {
    let digest_hex = blob.id
        .as_str()
        .strip_prefix("sha256-")
        .unwrap_or(blob.id.as_str());
    let etag = format!(r#""{digest_hex}""#);
    if is_not_modified(headers, &etag, None) {
        return Some(not_modified_with_etag(&etag));
    }
    let mut response = if is_head {
        let rows = match storage.blob_rows(vec![blob.id.clone()]).await {
            Ok(rows) => rows,
            Err(err) => return Some(err.into_response()),
        };
        let size = rows
            .get(&blob.id)
            .filter(|row| row.incarnation == blob.incarnation)
            .map(|row| row.size);
        tarball_response(Body::empty(), size)
    } else {
        match storage.open_stored_archive(blob).await {
            Ok(Some((body, len))) => tarball_response(body, len),
            Ok(None) => return None,
            Err(err) => return Some(err.into_response()),
        }
    };
    apply_artifact_download_headers(&mut response, filename, &etag);
    Some(response)
}
