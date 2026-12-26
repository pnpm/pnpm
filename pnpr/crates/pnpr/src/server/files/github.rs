//! GitHub's release layout, served through GitHub's API at the upstream's
//! URL (`https://api.github.com`).
//!
//! - `-/api/repos/<owner>/<repo>/releases` and `.../tags`: the same API
//!   path, with `per_page` and `page`.
//! - `-/api/repos/<owner>/<repo>/releases/tags/<tag>` and
//!   `.../git/ref/tags/<tag>`: the same API path.
//! - `<owner>/<repo>/releases/download/<tag>/<name>`: the release of
//!   `<tag>`, then the asset's download URL.
//! - `<owner>/<repo>/raw/<ref>/<path>`: `repos/<owner>/<repo>/contents/<path>?ref=<ref>`.
//!
//! A GitHub owner name cannot start with `-`, so the API paths never collide
//! with a download. API responses and raw files are documents. An asset is
//! verified against the digest the release reports and kept in the artifact
//! cache. An asset without a digest is streamed through uncached.

use super::{
    DOCUMENT_LIMIT,
    Mirror,
    document_key,
    is_mirrored_path,
};
use crate::server::{
    ecosystem::{
        UpstreamDocument,
        load_upstream_document,
        serve_upstream_artifact,
        sha256_integrity,
    },
    package_responses::{
        tarball_response,
        tarball_stream_error,
    },
};
use axum::{
    http::header,
    response::{
        IntoResponse,
        Response,
    },
};
use percent_encoding::{
    AsciiSet,
    NON_ALPHANUMERIC,
    utf8_percent_encode,
};
use pnpm_github_releases::{
    Release,
    ReleaseDownload,
};
use pnpr_config::is_plain_file_name;
use pnpr_error::RegistryError;
use pnpr_storage::streaming;
use pnpr_upstream::{
    FetchOutcome,
    FetchedDocument,
};

const API_PREFIX: &str = "-/api/";

/// What a path segment or query value escapes in a request to the API.
const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');
const API_MEDIA_TYPE: &str = "application/vnd.github+json";
const RAW_MEDIA_TYPE: &str = "application/vnd.github.raw";

/// The largest page number or page size a paged list request may name.
const MAX_PAGE_PARAMETER: u32 = 10_000;

pub(super) async fn response(
    mirror: &Mirror<'_>,
    path: &str,
    query: Option<&str>,
) -> Result<Response, RegistryError> {
    if let Some(api_path) = path.strip_prefix(API_PREFIX) {
        let request = is_mirrored_path(api_path)
            .then(|| api_request(api_path, query))
            .flatten()
            .ok_or(RegistryError::NotFound)?;
        let bytes = api_document(mirror, &request, Expect::Json).await?;
        return Ok(([(header::CONTENT_TYPE, "application/json")], bytes).into_response());
    }
    if let Some(download) = ReleaseDownload::from_path(path) {
        // The asset's name is a file name of the artifact cache.
        if !is_mirrored_path(path) {
            return Err(RegistryError::NotFound);
        }
        return release_asset(mirror, &download).await;
    }
    let request = raw_request(path).ok_or(RegistryError::NotFound)?;
    let bytes = api_document(mirror, &request, Expect::Raw).await?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
}

/// The API request for `api_path`, when it is one of the release reads
/// pnpm makes. A paged list keeps only `per_page` and `page`, in one order,
/// so a request has one cache entry.
fn api_request(api_path: &str, query: Option<&str>) -> Option<String> {
    let segments: Vec<&str> = api_path.split('/').collect();
    match segments.as_slice() {
        ["repos", _, _, "releases" | "tags"] => Some(match query {
            Some(query) => format!("{api_path}?{}", paged_query(query)?),
            None => api_path.to_owned(),
        }),
        ["repos", _, _, "releases", "tags", tag @ ..]
        | ["repos", _, _, "git", "ref", "tags", tag @ ..]
            if !tag.is_empty() =>
        {
            Some(api_path.to_owned())
        }
        _ => None,
    }
}

fn paged_query(query: &str) -> Option<String> {
    let (mut per_page, mut page) = (None, None);
    for pair in query
        .split('&')
        .filter(|pair| !pair.is_empty())
    {
        let (key, value) = pair.split_once('=')?;
        let value = value
            .parse::<u32>()
            .ok()
            .filter(|value| *value <= MAX_PAGE_PARAMETER)?;
        match key {
            "per_page" => per_page = Some(value),
            "page" => page = Some(value),
            _ => return None,
        }
    }
    let parameters = [("per_page", per_page), ("page", page)]
        .into_iter()
        .filter_map(|(key, value)| Some(format!("{key}={}", value?)))
        .collect::<Vec<_>>();
    Some(parameters.join("&"))
}

/// The contents request for `<owner>/<repo>/raw/<ref>/<path>`. The ref is
/// one segment. The file path may name any file of the repository, such as
/// `.github/workflows/build.yml`, and is escaped into the request.
fn raw_request(path: &str) -> Option<String> {
    let mut segments = path.split('/');
    let (owner, repository) = (segments.next()?, segments.next()?);
    let (raw, reference) = (segments.next()?, segments.next()?);
    let file: Vec<&str> = segments.collect();
    if raw != "raw"
        || ![owner, repository, reference].into_iter().all(is_plain_file_name)
        || file.is_empty()
        || !file.iter().all(|segment| is_repository_segment(segment))
    {
        return None;
    }
    let file = file
        .iter()
        .map(|segment| utf8_percent_encode(segment, ESCAPED).to_string())
        .collect::<Vec<_>>()
        .join("/");
    let reference = utf8_percent_encode(reference, ESCAPED);
    Some(format!("repos/{owner}/{repository}/contents/{file}?ref={reference}"))
}

/// A segment of a file path in a repository: anything but `.`, `..`, or a
/// control character.
fn is_repository_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..") && !segment.chars().any(char::is_control)
}

/// What an API response holds. A JSON response that does not parse is an
/// upstream failure, so the cached copy stays in use.
#[derive(Clone, Copy)]
enum Expect {
    Json,
    Raw,
}

impl Expect {
    fn accept(self) -> &'static str {
        match self {
            Self::Json => API_MEDIA_TYPE,
            Self::Raw => RAW_MEDIA_TYPE,
        }
    }

    fn check(self, doc: FetchedDocument) -> Result<Vec<u8>, RegistryError> {
        if matches!(self, Self::Json)
            && let Err(err) = serde_json::from_slice::<serde::de::IgnoredAny>(&doc.bytes)
        {
            return Err(RegistryError::UpstreamResponse { url: doc.url, reason: err.to_string() });
        }
        Ok(doc.bytes)
    }
}

/// An API response through the proxy cache, keyed by the request and the
/// media type it asks for.
async fn api_document(
    mirror: &Mirror<'_>,
    request: &str,
    expect: Expect,
) -> Result<Vec<u8>, RegistryError> {
    let accept = expect.accept();
    let name = document_key(&format!("github\0{accept}\0{request}"));
    let document = UpstreamDocument {
        name: &name,
        relative_path: request,
        accept: Some(accept),
        limit: DOCUMENT_LIMIT,
    };
    load_upstream_document(mirror.state, mirror.upstream, mirror.namespace, document, |doc| {
        expect.check(doc)
    })
    .await?
    .ok_or(RegistryError::NotFound)
}

async fn release_asset(
    mirror: &Mirror<'_>,
    download: &ReleaseDownload,
) -> Result<Response, RegistryError> {
    let release_path =
        format!("repos/{}/releases/tags/{}", download.repository, download.tag_path());
    let bytes = api_document(mirror, &release_path, Expect::Json).await?;
    let release: Release = serde_json::from_slice(&bytes)
        .map_err(|err| RegistryError::UpstreamResponse {
            url: mirror.upstream.document_url(&release_path),
            reason: err.to_string(),
        })?;
    let asset = release.assets
        .into_iter()
        .find(|asset| asset.name == download.name)
        .ok_or(RegistryError::NotFound)?;
    let integrity = asset.digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .and_then(sha256_integrity);
    let Some(integrity) = integrity else {
        return stream_unverified(mirror, &download.name, &asset.url).await;
    };
    let (state, upstream, namespace) = (mirror.state, mirror.upstream, mirror.namespace);
    Ok(serve_upstream_artifact(
        state,
        upstream,
        namespace,
        mirror.key,
        &download.name,
        &asset.url,
        &integrity,
    )
    .await)
}

/// An asset the release reports no digest for: served through a temporary
/// file and not cached, since nothing can verify what a cache would keep.
async fn stream_unverified(
    mirror: &Mirror<'_>,
    filename: &str,
    url: &str,
) -> Result<Response, RegistryError> {
    let fetched = mirror.upstream.fetch_artifact_response(url).await?;
    let FetchOutcome::Ok(response) = fetched else { return Err(RegistryError::NotFound) };
    let storage = &mirror.state.inner.storage;
    let mut write = storage.open_upstream_blob_tmp(mirror.namespace, mirror.key, filename).await?;
    let max_bytes = mirror.state.max_tarball_bytes();
    if let Err(err) = streaming::download_unverified(response, &mut write, max_bytes).await {
        write.abandon().await;
        return Err(tarball_stream_error(err, mirror.key, filename));
    }
    let (file, len, tmp_path) = write.into_temp_file().await.map_err(RegistryError::Io)?;
    Ok(tarball_response(streaming::stream_file_and_remove(file, tmp_path), Some(len)))
}

#[cfg(test)]
mod tests;
