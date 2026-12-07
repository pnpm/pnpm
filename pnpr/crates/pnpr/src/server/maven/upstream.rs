use super::{
    apply_head,
    content_type_for_filename,
    xml_or_checksum_response,
};
use crate::server::{
    AppState,
    RegistrySource,
    conditional_requests::is_not_modified,
    ecosystem::{
        UpstreamCacheSubtree,
        UpstreamDocument,
        load_upstream_document,
        serve_upstream_artifact,
        sha256_hex,
        upstream_for,
    },
    not_found,
};
use axum::{
    body::Body,
    http::{
        HeaderMap,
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
    ChecksumAlgorithm,
    MavenPath,
    parse_artifact_metadata,
    parse_snapshot_metadata,
    parse_upstream_integrity,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_upstream::{
    FetchOutcome,
    Upstream,
};
use ssri::Integrity;

const METADATA_LIMIT: usize = 16 * 1024 * 1024;
const CHECKSUM_LIMIT: usize = 4096;

/// Order SHA verification sidecars from most universally published in Maven 2
/// repos (`.sha1`) through modern SHA-256 and SHA-512 fallbacks.
const SHA_ALGORITHMS: [ChecksumAlgorithm; 3] =
    [ChecksumAlgorithm::Sha1, ChecksumAlgorithm::Sha256, ChecksumAlgorithm::Sha512];

struct UpstreamContext {
    upstream: Upstream,
    namespace: String,
    base_url: String,
}

pub(super) async fn handle_upstream_get(
    state: &AppState,
    identity: &Identity,
    source: &RegistrySource,
    key: &CanonicalPackageName,
    path: &MavenPath,
    headers: &HeaderMap,
    is_head: bool,
) -> Response {
    let Ok((upstream, namespace)) = upstream_for(state, identity, source, key) else {
        return match upstream_for(state, identity, source, key) {
            Err(err) => err.into_response(),
            Ok(_) => unreachable!(),
        };
    };
    let RegistrySource::Upstream(source_name) = source else {
        return not_found();
    };
    let Some(base_url) = state
        .routing()
        .upstreams
        .get(source_name)
        .map(|cfg| cfg.url.clone())
    else {
        return not_found();
    };
    let ctx = UpstreamContext { upstream, namespace, base_url };
    let response = dispatch_upstream(state, &ctx, key, path, headers).await;
    apply_head(response, is_head)
}

async fn dispatch_upstream(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    path: &MavenPath,
    headers: &HeaderMap,
) -> Response {
    match path {
        MavenPath::ArtifactMetadata { checksum, .. } => {
            serve_upstream_metadata(state, ctx, key, path, *checksum, false, headers).await
        }
        MavenPath::SnapshotMetadata { checksum, .. } => {
            serve_upstream_metadata(state, ctx, key, path, *checksum, true, headers).await
        }
        MavenPath::ArtifactFile { checksum: Some(_), .. } => {
            serve_upstream_checksum(state, ctx, key, path, headers).await
        }
        MavenPath::ArtifactFile {
            version, filename, checksum: None, ..
        } => serve_upstream_file(state, ctx, key, path, version, filename, headers).await,
    }
}

async fn serve_upstream_metadata(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    path: &MavenPath,
    checksum: Option<ChecksumAlgorithm>,
    is_snapshot: bool,
    headers: &HeaderMap,
) -> Response {
    let rel_path = path.upstream_relative_path();
    if checksum.is_some() {
        return serve_upstream_checksum(state, ctx, key, path, headers).await;
    }
    let rel_for_err = rel_path.clone();
    let fetched = load_cached_document(state, ctx, key, &rel_path, METADATA_LIMIT, move |bytes| {
        let parsed = if is_snapshot {
            parse_snapshot_metadata(&bytes).map(|_| ())
        } else {
            parse_artifact_metadata(&bytes).map(|_| ())
        };
        parsed
            .map(|()| bytes)
            .map_err(|err| RegistryError::UpstreamResponse {
                url: rel_for_err,
                reason: err.to_string(),
            })
    })
    .await;
    match fetched {
        Ok(Some(bytes)) => xml_or_checksum_response(&bytes, None, headers),
        Ok(None) => not_found(),
        Err(err) => err.into_response(),
    }
}

async fn serve_upstream_checksum(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    path: &MavenPath,
    headers: &HeaderMap,
) -> Response {
    let rel_path = path.upstream_relative_path();
    match load_cached_document(state, ctx, key, &rel_path, CHECKSUM_LIMIT, Ok).await {
        Ok(Some(bytes)) => text_bytes_response(bytes, "text/plain; charset=utf-8", headers),
        Ok(None) => not_found(),
        Err(err) => err.into_response(),
    }
}

async fn serve_upstream_file(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    path: &MavenPath,
    version: &str,
    filename: &str,
    headers: &HeaderMap,
) -> Response {
    let rel_path = path.upstream_relative_path();
    let artifact_url =
        format!("{}/{}", ctx.base_url.trim_end_matches('/'), rel_path.trim_start_matches('/'));
    let integrity = match resolve_upstream_sha(state, ctx, key, &rel_path).await {
        Ok(Some(integrity)) => integrity,
        Ok(None) => return handle_missing_sha(&ctx.upstream, &artifact_url, &rel_path).await,
        Err(err) => return err.into_response(),
    };
    let etag = format!(r#""{integrity}""#);
    if is_not_modified(headers, &etag, None) {
        return not_modified_response(&etag);
    }
    let artifact_key = format!("{version}/{filename}");
    let mut response = serve_upstream_artifact(
        state,
        &ctx.upstream,
        &ctx.namespace,
        key,
        &artifact_key,
        &artifact_url,
        &integrity,
    )
    .await;
    attach_artifact_headers(&mut response, filename, &etag);
    response
}

fn not_modified_response(etag: &str) -> Response {
    Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::ETAG, etag)
        .body(Body::empty())
        .expect("static-shape response always builds")
}

fn attach_artifact_headers(response: &mut Response, filename: &str, etag: &str) {
    if !response.status().is_success() {
        return;
    }
    response
        .headers_mut()
        .insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static(content_type_for_filename(filename)),
        );
    if let Ok(value) = header::HeaderValue::from_str(etag) {
        response.headers_mut().insert(header::ETAG, value);
    }
}

async fn resolve_upstream_sha(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    artifact_rel_path: &str,
) -> Result<Option<Integrity>, RegistryError> {
    for alg in SHA_ALGORITHMS {
        let sidecar_path = format!("{artifact_rel_path}.{}", alg.extension());
        let Some(bytes) =
            load_cached_document(state, ctx, key, &sidecar_path, CHECKSUM_LIMIT, Ok).await?
        else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        if let Some(integrity) = parse_upstream_integrity(&text, alg) {
            return Ok(Some(integrity));
        }
        return Err(RegistryError::UpstreamResponse {
            url: sidecar_path,
            reason: format!("malformed {} checksum from upstream", alg.extension()),
        });
    }
    Ok(None)
}

async fn handle_missing_sha(upstream: &Upstream, artifact_url: &str, rel_path: &str) -> Response {
    match upstream.fetch_artifact_response(artifact_url).await {
        Ok(FetchOutcome::NotFound) => not_found(),
        Ok(FetchOutcome::Ok(_response)) => RegistryError::UpstreamResponse {
            url: rel_path.to_owned(),
            reason: "upstream Maven artifact has no SHA checksum sidecar".to_owned(),
        }
        .into_response(),
        Err(err) => err.into_response(),
    }
}

async fn load_cached_document(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    rel_path: &str,
    limit: usize,
    validate: impl FnOnce(Vec<u8>) -> Result<Vec<u8>, RegistryError>,
) -> Result<Option<Vec<u8>>, RegistryError> {
    let cache_namespace =
        UpstreamCacheSubtree::Metadata(rel_path.as_bytes()).within(&ctx.namespace);
    let request = UpstreamDocument { name: key, relative_path: rel_path, accept: None, limit };
    load_upstream_document(state, &ctx.upstream, &cache_namespace, request, |document| {
        validate(document.bytes)
    })
    .await
}

fn text_bytes_response(
    bytes: Vec<u8>,
    content_type: &'static str,
    headers: &HeaderMap,
) -> Response {
    let etag = format!(r#""{}""#, sha256_hex(&bytes));
    if is_not_modified(headers, &etag, None) {
        return not_modified_response(&etag);
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ETAG, etag)
        .body(Body::from(bytes))
        .expect("static-shape response always builds")
}
