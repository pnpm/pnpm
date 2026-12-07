//! The Maven 2 repository surface.
//!
//! Serves hosted and upstream-proxied Maven artifacts, `maven-metadata.xml`
//! (both artifact-level and `<version>-SNAPSHOT/`), and sidecar checksums
//! (`.md5`, `.sha1`, `.sha256`, `.sha512`) under `/maven/` and `/maven/~<name>/`.

pub(super) use batch::{
    MavenPublication,
    parse_batch_maven_entry,
};

mod batch;
mod management;
mod publication;
mod upstream;

use super::{
    AppState,
    AuthedCaller,
    RegistrySource,
    conditional_requests::is_not_modified,
    documents::read_hosted_document,
    ecosystem::{
        addressed_registry,
        caller_scoped,
        sha256_hex,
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
    ArtifactDigests,
    ChecksumAlgorithm,
    MavenDocument,
    MavenPath,
    parse_artifact_metadata_fallback,
    parse_maven_path,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_registry::Ecosystem;
use pnpr_storage::publish::now_iso;

const ECOSYSTEM: Ecosystem = Ecosystem::Maven;
const XML_SANDBOX_CSP: &str = "default-src 'none'; sandbox";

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
    let primary_resp = try_resolve_get(state, registry_scope, primary, opts).await;
    let try_fallback = match &primary_resp {
        None => true,
        Some(resp) => matches!(
            resp.status(),
            StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT,
        ),
    };
    if !try_fallback {
        return primary_resp.unwrap_or_else(not_found);
    }
    let fallback_resp = try_resolve_get(state, registry_scope, fallback, opts).await;
    match (primary_resp, fallback_resp) {
        (None, fb) => fb.unwrap_or_else(not_found),
        (Some(_), Some(fb))
            if fb.status().is_success() || fb.status() == StatusCode::NOT_MODIFIED =>
        {
            fb
        }
        (Some(prim), _) => prim,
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
    serve_hosted_blob_ref(&storage, &blob, (filename, entry.size), (headers, is_head)).await
}

async fn serve_hosted_blob_ref(
    storage: &pnpr_storage::Storage,
    blob: &pnpr_storage::database::BlobRef,
    (filename, size): (&str, u64),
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
        tarball_response(Body::empty(), Some(size))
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

fn not_modified_with_etag(etag: &str) -> Response {
    Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::ETAG, etag)
        .body(Body::empty())
        .expect("static-shape response always builds")
}

pub(super) fn apply_artifact_download_headers(response: &mut Response, filename: &str, etag: &str) {
    if !response.status().is_success() {
        return;
    }
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(content_type_for_filename(filename)),
    );
    headers.insert(header::CONTENT_DISPOSITION, header::HeaderValue::from_static("attachment"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        header::HeaderValue::from_static(XML_SANDBOX_CSP),
    );
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    if let Ok(value) = header::HeaderValue::from_str(etag) {
        headers.insert(header::ETAG, value);
    }
}

pub(super) fn xml_or_checksum_response(
    xml_bytes: &[u8],
    checksum: Option<ChecksumAlgorithm>,
    headers: &HeaderMap,
) -> Response {
    if let Some(alg) = checksum {
        let digests = ArtifactDigests::compute_all(xml_bytes);
        let Some(hex) = digests.get(alg) else {
            return not_found();
        };
        return etag_text_response(hex.as_bytes(), "text/plain; charset=utf-8", headers);
    }
    let mut response = etag_text_response(xml_bytes, "application/xml; charset=utf-8", headers);
    if response.status().is_success() {
        response
            .headers_mut()
            .insert(
                header::CONTENT_SECURITY_POLICY,
                header::HeaderValue::from_static(XML_SANDBOX_CSP),
            );
        response
            .headers_mut()
            .insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    }
    response
}

fn etag_text_response(bytes: &[u8], content_type: &'static str, headers: &HeaderMap) -> Response {
    let etag = format!(r#""{}""#, sha256_hex(bytes));
    if is_not_modified(headers, &etag, None) {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .body(Body::empty())
            .expect("static-shape response always builds");
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ETAG, etag)
        .body(Body::from(bytes.to_vec()))
        .expect("static-shape response always builds")
}

pub(super) fn apply_head(mut response: Response, is_head: bool) -> Response {
    if is_head {
        *response.body_mut() = Body::empty();
    }
    response
}

pub(super) fn content_type_for_filename(filename: &str) -> &'static str {
    if filename.ends_with(".pom") || filename.ends_with(".xml") {
        "application/xml; charset=utf-8"
    } else if filename.ends_with(".module") || filename.ends_with(".json") {
        "application/json; charset=utf-8"
    } else if filename.ends_with(".asc") {
        "text/plain; charset=utf-8"
    } else if filename.ends_with(".jar") || filename.ends_with(".war") || filename.ends_with(".ear")
    {
        "application/java-archive"
    } else {
        "application/octet-stream"
    }
}

pub(super) fn maven_timestamp_now() -> String {
    now_iso()
        .chars()
        .filter(char::is_ascii_digit)
        .take(14)
        .collect()
}
