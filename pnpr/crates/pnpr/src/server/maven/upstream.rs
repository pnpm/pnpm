use super::{
    ReadMethod,
    ReadOptions,
    apply_artifact_download_headers,
    apply_head,
    xml_or_checksum_response,
};
use crate::server::{
    AppState,
    conditional_requests::is_not_modified,
    ecosystem::{
        UpstreamCacheSubtree,
        UpstreamDocument,
        load_upstream_document,
        serve_upstream_artifact,
        sha256_hex,
        upstream_for,
    },
    package_reads::RegistrySource,
    package_responses::tarball_response,
    upstream_tarballs::cached_upstream_tarball,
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
    parse_checksum_text,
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

pub(super) const METADATA_LIMIT: usize = 16 * 1024 * 1024;
const CHECKSUM_LIMIT: usize = 4096;

/// Order SHA verification sidecars from strongest digest to legacy SHA-1.
const SHA_ALGORITHMS: [ChecksumAlgorithm; 3] =
    [ChecksumAlgorithm::Sha256, ChecksumAlgorithm::Sha512, ChecksumAlgorithm::Sha1];

struct UpstreamContext {
    upstream: Upstream,
    namespace: String,
    base_url: String,
}

#[derive(Clone, Copy)]
enum MetadataLevel {
    Artifact,
    Snapshot,
}

#[derive(Clone, Copy)]
enum CacheMode {
    Cached,
    NetworkOnly,
}

fn artifact_cache_mode(ctx: &UpstreamContext) -> CacheMode {
    if ctx.upstream.caches() { CacheMode::Cached } else { CacheMode::NetworkOnly }
}

pub(super) async fn handle_upstream_get(
    state: &AppState,
    (identity, source, key): (&Identity, &RegistrySource, &CanonicalPackageName),
    path: &MavenPath,
    opts: ReadOptions<'_>,
) -> Option<Response> {
    let (upstream, namespace) = match upstream_for(state, identity, source, key) {
        Ok(resolved) => resolved,
        Err(RegistryError::NotFound) => return None,
        Err(err) => return Some(err.into_response()),
    };
    let RegistrySource::Upstream(source_name) = source else {
        return None;
    };
    let base_url = state
        .routing()
        .upstreams
        .get(source_name)
        .map(|cfg| cfg.url.clone())?;
    let ctx = UpstreamContext { upstream, namespace, base_url };
    let response = dispatch_upstream(state, &ctx, key, path, opts).await?;
    Some(apply_head(response, opts.method))
}

async fn dispatch_upstream(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    path: &MavenPath,
    opts: ReadOptions<'_>,
) -> Option<Response> {
    match path {
        MavenPath::ArtifactMetadata { checksum, .. } => {
            serve_upstream_metadata(
                state,
                ctx,
                key,
                (path, *checksum, MetadataLevel::Artifact),
                opts.headers,
            )
            .await
        }
        MavenPath::SnapshotMetadata { checksum, .. } => {
            serve_upstream_metadata(
                state,
                ctx,
                key,
                (path, *checksum, MetadataLevel::Snapshot),
                opts.headers,
            )
            .await
        }
        MavenPath::ArtifactFile { checksum: Some(alg), .. } => {
            serve_upstream_checksum(
                state,
                ctx,
                key,
                (path, *alg, artifact_cache_mode(ctx)),
                opts.headers,
            )
            .await
        }
        MavenPath::ArtifactFile {
            version, filename, checksum: None, ..
        } => serve_upstream_file(state, ctx, key, (path, version, filename), opts).await,
    }
}

async fn serve_upstream_metadata(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    (path, checksum, level): (&MavenPath, Option<ChecksumAlgorithm>, MetadataLevel),
    headers: &HeaderMap,
) -> Option<Response> {
    if let Some(alg) = checksum {
        return serve_upstream_checksum(state, ctx, key, (path, alg, CacheMode::Cached), headers)
            .await;
    }
    let rel_path = path.upstream_relative_path();
    let rel_for_err = rel_path.clone();
    let fetched = load_document(
        state,
        ctx,
        key,
        (&rel_path, METADATA_LIMIT, CacheMode::Cached),
        move |bytes| {
            let parsed = match level {
                MetadataLevel::Snapshot => parse_snapshot_metadata(&bytes).map(|_| ()),
                MetadataLevel::Artifact => parse_artifact_metadata(&bytes).map(|_| ()),
            };
            parsed
                .map(|()| bytes)
                .map_err(|err| RegistryError::UpstreamResponse {
                    url: rel_for_err,
                    reason: err.to_string(),
                })
        },
    )
    .await;
    match fetched {
        Ok(Some(bytes)) => Some(xml_or_checksum_response(&bytes, None, headers)),
        Ok(None) => None,
        Err(err) => Some(err.into_response()),
    }
}

async fn serve_upstream_checksum(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    (path, alg, mode): (&MavenPath, ChecksumAlgorithm, CacheMode),
    headers: &HeaderMap,
) -> Option<Response> {
    let rel_path = path.upstream_relative_path();
    let rel_for_err = rel_path.clone();
    let fetched = load_document(state, ctx, key, (&rel_path, CHECKSUM_LIMIT, mode), move |bytes| {
        let text = String::from_utf8_lossy(&bytes);
        if parse_checksum_text(&text, alg).is_some() {
            Ok(bytes)
        } else {
            Err(RegistryError::UpstreamResponse {
                url: rel_for_err,
                reason: format!("malformed {} checksum from upstream", alg.extension()),
            })
        }
    })
    .await;
    match fetched {
        Ok(Some(bytes)) => Some(text_bytes_response(bytes, "text/plain; charset=utf-8", headers)),
        Ok(None) => None,
        Err(err) => Some(err.into_response()),
    }
}

async fn serve_upstream_file(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    (path, version, filename): (&MavenPath, &str, &str),
    opts: ReadOptions<'_>,
) -> Option<Response> {
    let rel_path = path.upstream_relative_path();
    let artifact_url =
        format!("{}/{}", ctx.base_url.trim_end_matches('/'), rel_path.trim_start_matches('/'));
    let integrity = match resolve_upstream_sha(state, ctx, key, &rel_path).await {
        Ok(Some(integrity)) => integrity,
        Ok(None) => return handle_missing_sha(&ctx.upstream, &artifact_url, &rel_path).await,
        Err(err) => return Some(err.into_response()),
    };
    let etag = format!(r#""{integrity}""#);
    if is_not_modified(opts.headers, &etag, None) {
        return Some(not_modified_response(&etag));
    }
    let artifact_key = format!("{version}/{filename}");
    let mut response = match opts.method {
        ReadMethod::Head => {
            serve_upstream_file_head(state, ctx, key, (&artifact_key, &artifact_url, &integrity))
                .await?
        }
        ReadMethod::Get => {
            serve_upstream_artifact(
                state,
                &ctx.upstream,
                &ctx.namespace,
                key,
                &artifact_key,
                &artifact_url,
                &integrity,
            )
            .await
        }
    };
    apply_artifact_download_headers(&mut response, filename, &etag);
    Some(response)
}

async fn serve_upstream_file_head(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    (artifact_key, artifact_url, integrity): (&str, &str, &Integrity),
) -> Option<Response> {
    let cache_ns =
        UpstreamCacheSubtree::Artifact(integrity.to_string().as_bytes()).within(&ctx.namespace);
    if ctx.upstream.caches()
        && let Some(response) = cached_upstream_tarball(state, &cache_ns, key, artifact_key).await
    {
        return Some(response);
    }
    match ctx.upstream.fetch_artifact_response(artifact_url).await {
        Ok(FetchOutcome::NotFound) => None,
        Ok(FetchOutcome::Ok(response)) => {
            Some(tarball_response(Body::empty(), response.content_length()))
        }
        Err(err) => Some(err.into_response()),
    }
}

fn not_modified_response(etag: &str) -> Response {
    Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::ETAG, etag)
        .body(Body::empty())
        .expect("static-shape response always builds")
}

async fn resolve_upstream_sha(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    artifact_rel_path: &str,
) -> Result<Option<Integrity>, RegistryError> {
    let mode = artifact_cache_mode(ctx);
    let cached = match mode {
        CacheMode::Cached => read_cached_upstream_sha(state, ctx, key, artifact_rel_path).await?,
        CacheMode::NetworkOnly => None,
    };
    if let Some(integrity) = cached {
        return Ok(Some(integrity));
    }
    let mut last_err = None;
    for alg in SHA_ALGORITHMS {
        match fetch_verified_sha(state, ctx, key, (artifact_rel_path, alg, mode)).await {
            Ok(Some(integrity)) => return Ok(Some(integrity)),
            Ok(None) => {}
            Err(err) => last_err = Some(err),
        }
    }
    if let Some(err) = last_err {
        return Err(err);
    }
    Ok(None)
}

async fn fetch_verified_sha(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    (artifact_rel_path, alg, mode): (&str, ChecksumAlgorithm, CacheMode),
) -> Result<Option<Integrity>, RegistryError> {
    let sidecar_path = format!("{artifact_rel_path}.{}", alg.extension());
    let sidecar_for_err = sidecar_path.clone();
    let Some(bytes) =
        load_document(state, ctx, key, (&sidecar_path, CHECKSUM_LIMIT, mode), move |bytes| {
            let text = String::from_utf8_lossy(&bytes);
            parse_upstream_integrity(&text, alg)
                .map(|_| bytes)
                .ok_or_else(|| RegistryError::UpstreamResponse {
                    url: sidecar_for_err,
                    reason: format!("malformed {} checksum from upstream", alg.extension()),
                })
        })
        .await?
    else {
        return Ok(None);
    };
    Ok(parse_upstream_integrity(&String::from_utf8_lossy(&bytes), alg))
}

async fn read_cached_upstream_sha(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    artifact_rel_path: &str,
) -> Result<Option<Integrity>, RegistryError> {
    let ttl = ctx.upstream.packument_ttl().unwrap_or(state.inner.config.http.packument_ttl);
    for alg in SHA_ALGORITHMS {
        let sidecar_path = format!("{artifact_rel_path}.{}", alg.extension());
        let cache_ns =
            UpstreamCacheSubtree::Metadata(sidecar_path.as_bytes()).within(&ctx.namespace);
        let Some(bytes) = state.inner.storage.read_upstream_document(&cache_ns, key, ttl).await?
        else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        if let Some(integrity) = parse_upstream_integrity(&text, alg) {
            return Ok(Some(integrity));
        }
    }
    Ok(None)
}

async fn handle_missing_sha(
    upstream: &Upstream,
    artifact_url: &str,
    rel_path: &str,
) -> Option<Response> {
    match upstream.fetch_artifact_response(artifact_url).await {
        Ok(FetchOutcome::NotFound) => None,
        Ok(FetchOutcome::Ok(_response)) => Some(
            RegistryError::UpstreamResponse {
                url: rel_path.to_owned(),
                reason: "upstream Maven artifact has no SHA checksum sidecar".to_owned(),
            }
            .into_response(),
        ),
        Err(err) => Some(err.into_response()),
    }
}

async fn load_document(
    state: &AppState,
    ctx: &UpstreamContext,
    key: &CanonicalPackageName,
    (rel_path, limit, mode): (&str, usize, CacheMode),
    validate: impl FnOnce(Vec<u8>) -> Result<Vec<u8>, RegistryError>,
) -> Result<Option<Vec<u8>>, RegistryError> {
    match mode {
        CacheMode::Cached => {
            let cache_namespace =
                UpstreamCacheSubtree::Metadata(rel_path.as_bytes()).within(&ctx.namespace);
            let request =
                UpstreamDocument { name: key, relative_path: rel_path, accept: None, limit };
            load_upstream_document(state, &ctx.upstream, &cache_namespace, request, |document| {
                validate(document.bytes)
            })
            .await
        }
        CacheMode::NetworkOnly => match ctx.upstream.fetch_document(rel_path, None, limit).await? {
            FetchOutcome::Ok(document) => validate(document.bytes).map(Some),
            FetchOutcome::NotFound => Ok(None),
        },
    }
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
