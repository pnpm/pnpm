//! The `files` surface: a read-through mirror of a download server, such as
//! the Node.js, Bun, or Python distribution servers.
//!
//! A path is served from the upstream under the same relative path. A file
//! the upstream's checksum manifest lists is an artifact: verified against
//! the manifest and cached for good. Every other file is a document: cached
//! for the metadata freshness window and bounded in size.
//!
//! A GitHub upstream serves GitHub's own layout instead: see [`github`].

use super::{
    AppState,
    authentication::AuthedCaller,
    ecosystem::{
        UpstreamDocument,
        addressed_registry,
        cached_upstream_artifact,
        caller_scoped,
        load_upstream_document,
        serve_upstream_artifact,
        sha256_hex,
        split_registry_prefix,
        upstream_for,
    },
    not_found,
    package_reads::{
        RegistrySource,
        resolve_ecosystem_source,
    },
    singleflight::Singleflight,
};
use axum::{
    Router,
    extract::{
        Path,
        RawQuery,
        State,
    },
    http::header,
    response::{
        IntoResponse,
        Response,
    },
    routing::get,
};
use pnpm_crypto_shasums_file::{
    ShasumsFileItem,
    parse_shasums_file,
};
use pnpr_config::{
    FileChecksums,
    is_plain_file_name,
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_registry::Ecosystem;
use pnpr_upstream::{
    FetchedDocument,
    Upstream,
};
use std::sync::Arc;

mod github;

const ECOSYSTEM: Ecosystem = Ecosystem::Files;

/// The name routing and grants see for every file. A `files` registry
/// mirrors one download server, so its grants cover the whole registry.
const PACKAGE: &str = "files";

const DOCUMENT_LIMIT: usize = 16 * 1024 * 1024;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(&format!("{}/{{*path}}", ECOSYSTEM.base_path()), get(get_file))
}

async fn get_file(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    Path(raw_path): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let (registry, path) = split_registry_prefix(&raw_path);
    let Some(target) = addressed_registry(&state, registry, ECOSYSTEM) else {
        return not_found();
    };
    let request = FileRequest { path, query: query.as_deref() };
    let response = file_response(&state, &identity, &target, request).await
        .unwrap_or_else(IntoResponse::into_response);
    caller_scoped(&state, ECOSYSTEM, registry, Some(PACKAGE), response)
}

/// Whether `path` names a file below the upstream's base URL.
fn is_mirrored_path(path: &str) -> bool {
    path.split('/').all(is_plain_file_name)
}

/// The requested path below the registry, and the query string, which only
/// the GitHub API's paged lists read.
struct FileRequest<'request> {
    path: &'request str,
    query: Option<&'request str>,
}

async fn file_response(
    state: &AppState,
    identity: &Identity,
    target: &str,
    FileRequest { path, query }: FileRequest<'_>,
) -> Result<Response, RegistryError> {
    let key = CanonicalPackageName::from_stored(PACKAGE, ECOSYSTEM);
    let source = resolve_ecosystem_source(state, target, ECOSYSTEM, PACKAGE);
    let checksums = file_checksums(state, &source);
    let (upstream, namespace) = upstream_for(state, identity, &source, &key)?;
    let mirror = Mirror { state, upstream: &upstream, namespace: &namespace, key: &key };
    let manifest = match checksums {
        Some(FileChecksums::GitHub) => return github::response(&mirror, path, query).await,
        _ if !is_mirrored_path(path) => return Err(RegistryError::NotFound),
        Some(FileChecksums::Manifest(manifest)) => Some(manifest),
        None => None,
    };
    let is_manifest = manifest.as_deref().is_some_and(|manifest| is_manifest_path(path, manifest));
    if let Some(manifest) = manifest
        && let Some(listed) = ListedFile::of(path, &manifest)
        && let Some(response) = mirror.listed_file(&listed).await?
    {
        return Ok(response);
    }
    let bytes = if is_manifest {
        mirror.fetch_manifest(path).await?.ok_or(RegistryError::NotFound)?
    } else {
        mirror.document(path).await?
    };
    Ok(([(header::CONTENT_TYPE, content_type(path))], bytes).into_response())
}

/// Whether `path` is the checksum manifest of a top-level directory. A
/// direct request for one is cached under the key the manifest reads use, so
/// it is checked the same way.
fn is_manifest_path(path: &str, manifest: &str) -> bool {
    path.split_once('/')
        .is_some_and(|(_, entry)| entry == manifest)
}

fn file_checksums(state: &AppState, source: &RegistrySource) -> Option<FileChecksums> {
    let RegistrySource::Upstream(name) = source else { return None };
    state
        .routing()
        .upstreams
        .get(name)?
        .caching
        .checksums
        .clone()
}

/// A requested file below a top-level directory, and the manifest that
/// directory would list it in.
struct ListedFile<'request> {
    path: &'request str,
    /// The path relative to the directory, as the manifest names it.
    entry: &'request str,
    manifest_path: String,
}

impl<'request> ListedFile<'request> {
    /// `None` for a file at the top level, and for the manifest itself.
    fn of(path: &'request str, manifest: &str) -> Option<Self> {
        let (directory, entry) = path.split_once('/')?;
        (entry != manifest).then(|| Self {
            path,
            entry,
            manifest_path: format!("{directory}/{manifest}"),
        })
    }

    fn filename(&self) -> &'request str {
        self.path
            .rsplit('/')
            .next()
            .unwrap_or(self.path)
    }
}

/// The checksum manifest fetches in flight. Every fetch of a manifest,
/// for a request or in the background, joins the one in flight, so an older
/// response never replaces a newer one in the cache.
#[derive(Default)]
pub(super) struct ManifestFetches(
    Singleflight<String, Result<Option<Vec<u8>>, Arc<RegistryError>>>,
);

struct Mirror<'request> {
    state: &'request AppState,
    upstream: &'request Upstream,
    namespace: &'request str,
    key: &'request CanonicalPackageName,
}

impl Mirror<'_> {
    /// The listed file as an artifact. `None` when the directory has no
    /// manifest or the manifest does not list the file.
    ///
    /// A manifest past its freshness window is trusted only for a file the
    /// artifact cache holds, while a background fetch replaces it. Any other
    /// request waits for the current manifest.
    async fn listed_file(
        &self,
        listed: &ListedFile<'_>,
    ) -> Result<Option<Response>, RegistryError> {
        let storage = &self.state.inner.storage;
        let name = manifest_key(&listed.manifest_path);
        let ttl =
            self.upstream.packument_ttl().unwrap_or(self.state.inner.config.http.packument_ttl);
        let fresh = storage.read_upstream_document(self.namespace, &name, ttl).await?;
        let manifest = if fresh.is_some() {
            fresh
        } else {
            if let Some(cached) = self.cached_by_stale_manifest(listed, &name).await? {
                self.refresh_in_background(listed.manifest_path.clone());
                return Ok(Some(cached));
            }
            self.fetch_manifest(&listed.manifest_path).await?
        };
        let Some(integrity) = manifest
            .map(|bytes| self.listed_integrity(listed, &bytes))
            .transpose()?
            .flatten()
        else {
            return Ok(None);
        };
        let url = self.upstream.document_url(listed.path);
        Ok(Some(
            serve_upstream_artifact(
                self.state,
                self.upstream,
                self.namespace,
                self.key,
                listed.filename(),
                &url,
                &integrity,
            )
            .await,
        ))
    }

    async fn cached_by_stale_manifest(
        &self,
        listed: &ListedFile<'_>,
        name: &CanonicalPackageName,
    ) -> Result<Option<Response>, RegistryError> {
        let storage = &self.state.inner.storage;
        let Some(stale) = storage.read_upstream_document_any(self.namespace, name).await? else {
            return Ok(None);
        };
        let Some(integrity) = self.listed_integrity(listed, &stale)? else { return Ok(None) };
        let file = (self.key, listed.filename());
        Ok(cached_upstream_artifact(self.state, self.upstream, self.namespace, file, &integrity)
            .await)
    }

    fn refresh_in_background(&self, manifest_path: String) {
        let (state, upstream) = (self.state.clone(), self.upstream.clone());
        let (namespace, key) = (self.namespace.to_owned(), self.key.clone());
        tokio::spawn(async move {
            let mirror =
                Mirror { state: &state, upstream: &upstream, namespace: &namespace, key: &key };
            if let Err(err) = mirror.fetch_manifest(&manifest_path).await {
                tracing::warn!(?err, manifest_path, "checksum manifest refresh failed");
            }
        });
    }

    /// The integrity `manifest` lists for the file. A row for it that does
    /// not parse is an upstream failure, not an unlisted file.
    fn listed_integrity(
        &self,
        listed: &ListedFile<'_>,
        manifest: &[u8],
    ) -> Result<Option<ssri::Integrity>, RegistryError> {
        let rows = manifest_rows(manifest)
            .map_err(|reason| RegistryError::UpstreamResponse {
                url: self.upstream.document_url(&listed.manifest_path),
                reason: reason.to_owned(),
            })?;
        let Some(row) = rows
            .into_iter()
            .find(|row| row.file_name == listed.entry)
        else {
            return Ok(None);
        };
        Ok(Some(row.integrity.parse().expect("a validated SHA-256 SRI")))
    }

    /// A checksum manifest through the proxy cache, joining a fetch of it
    /// already in flight. A body that is not a checksum manifest is an
    /// upstream failure, so the cached copy stays. A caller that may not
    /// have the origin fetched reads the cache alone, outside the flight, so
    /// its refusal never reaches a caller that may.
    async fn fetch_manifest(&self, path: &str) -> Result<Option<Vec<u8>>, RegistryError> {
        if self.upstream.ensure_may_fetch().is_err() {
            return self.fetch_with(&manifest_key(path), path, checked_manifest).await;
        }
        let flight = format!("{}\0{}", self.namespace, self.upstream.document_url(path));
        let fetch = || async {
            self.fetch_with(&manifest_key(path), path, checked_manifest).await
                .map_err(Arc::new)
        };
        self.state.inner.proxy.manifest_fetches.0
            .work(flight, fetch)
            .await
            .map_err(RegistryError::Shared)
    }

    async fn document(&self, path: &str) -> Result<Vec<u8>, RegistryError> {
        self.fetch_with(&document_key(path), path, |doc| Ok(doc.bytes)).await?
            .ok_or(RegistryError::NotFound)
    }

    async fn fetch_with(
        &self,
        name: &CanonicalPackageName,
        path: &str,
        encode: impl FnOnce(FetchedDocument) -> Result<Vec<u8>, RegistryError>,
    ) -> Result<Option<Vec<u8>>, RegistryError> {
        let request =
            UpstreamDocument { name, relative_path: path, accept: None, limit: DOCUMENT_LIMIT };
        load_upstream_document(self.state, self.upstream, self.namespace, request, encode).await
    }
}

/// The body of a fetched checksum manifest, when [`manifest_rows`] reads it.
fn checked_manifest(doc: FetchedDocument) -> Result<Vec<u8>, RegistryError> {
    if let Err(reason) = manifest_rows(&doc.bytes) {
        return Err(RegistryError::UpstreamResponse { url: doc.url, reason: reason.to_owned() });
    }
    Ok(doc.bytes)
}

/// The rows of a checksum manifest. Every non-blank line must be exactly a
/// SHA-256 and a file name, so a file the manifest names is never read as
/// unlisted.
fn manifest_rows(manifest: &[u8]) -> Result<Vec<ShasumsFileItem>, &'static str> {
    let text = std::str::from_utf8(manifest).map_err(|_| "not UTF-8")?;
    let malformed = "a row is not `<sha256>  <file>`";
    let mut lines = 0;
    for line in text
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        if line.split_whitespace().count() != 2 {
            return Err(malformed);
        }
        lines += 1;
    }
    let rows = parse_shasums_file(text);
    if rows.len() == lines { Ok(rows) } else { Err(malformed) }
}

/// The cache key of a document: a digest of its path, so two paths never
/// share an entry.
fn document_key(path: &str) -> CanonicalPackageName {
    CanonicalPackageName::from_stored(&sha256_hex(path.as_bytes()), ECOSYSTEM)
}

/// The cache key of a checksum manifest, apart from [`document_key`], so a
/// copy cached unchecked as a document is never read as a checked manifest.
fn manifest_key(path: &str) -> CanonicalPackageName {
    let digest = sha256_hex(format!("checksums\0{path}").as_bytes());
    CanonicalPackageName::from_stored(&digest, ECOSYSTEM)
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, extension)| extension) {
        Some("json") => "application/json",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests;
