//! The `files` surface: a read-through mirror of a download server, such as
//! the Node.js, Bun, or Python distribution servers.
//!
//! A path is served from the upstream under the same relative path. A file
//! the upstream's checksum manifest lists is an artifact: verified against
//! the manifest and cached for good. Every other file is a document: cached
//! for the metadata freshness window and bounded in size.

use super::{
    AppState,
    AuthedCaller,
    RegistrySource,
    ecosystem::{
        UpstreamDocument,
        addressed_registry,
        caller_scoped,
        load_upstream_document,
        serve_upstream_artifact,
        sha256_hex,
        split_registry_prefix,
        upstream_for,
    },
    not_found,
    resolve_ecosystem_source,
};
use axum::{
    Router,
    extract::{
        Path,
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
    PickFileChecksumError,
    pick_file_checksum_from_shasums_file,
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_registry::Ecosystem;
use pnpr_upstream::Upstream;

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
) -> Response {
    let (registry, path) = split_registry_prefix(&raw_path);
    if !is_mirrored_path(path) {
        return not_found();
    }
    let Some(target) = addressed_registry(&state, registry, ECOSYSTEM) else {
        return not_found();
    };
    let response = file_response(&state, &identity, &target, path).await
        .unwrap_or_else(IntoResponse::into_response);
    caller_scoped(&state, ECOSYSTEM, registry, Some(PACKAGE), response)
}

/// Whether `path` names a file below the upstream's base URL. Each segment
/// is a plain file name, so no `..`, percent-escape, or query can make the
/// upstream URL leave the base.
fn is_mirrored_path(path: &str) -> bool {
    path.split('/')
        .all(|segment| {
            !segment.is_empty()
                && !segment.starts_with('.')
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-+@=~".contains(&byte))
        })
}

async fn file_response(
    state: &AppState,
    identity: &Identity,
    target: &str,
    path: &str,
) -> Result<Response, RegistryError> {
    let key = CanonicalPackageName::from_stored(PACKAGE, ECOSYSTEM);
    let source = resolve_ecosystem_source(state, target, ECOSYSTEM, PACKAGE);
    let manifest = checksum_manifest(state, &source);
    let (upstream, namespace) = upstream_for(state, identity, &source, &key)?;
    let mirror = Mirror { state, upstream: &upstream, namespace: &namespace };
    if let Some(manifest) = manifest
        && let Some(integrity) = mirror.listed_integrity(&manifest, path).await?
    {
        let filename = path.rsplit('/').next().unwrap_or(path);
        let url = upstream.document_url(path);
        return Ok(serve_upstream_artifact(
            state, &upstream, &namespace, &key, filename, &url, &integrity,
        )
        .await);
    }
    let bytes = mirror.document(path).await?;
    Ok(([(header::CONTENT_TYPE, content_type(path))], bytes).into_response())
}

fn checksum_manifest(state: &AppState, source: &RegistrySource) -> Option<String> {
    let RegistrySource::Upstream(name) = source else { return None };
    state
        .routing()
        .upstreams
        .get(name)?
        .caching
        .checksums
        .clone()
}

struct Mirror<'request> {
    state: &'request AppState,
    upstream: &'request Upstream,
    namespace: &'request str,
}

impl Mirror<'_> {
    /// The integrity the manifest of `path`'s top-level directory lists for
    /// it. `None` when the path has no such directory, the directory has no
    /// manifest, or the manifest does not list the file.
    async fn listed_integrity(
        &self,
        manifest: &str,
        path: &str,
    ) -> Result<Option<ssri::Integrity>, RegistryError> {
        let Some((directory, file)) = path.split_once('/') else { return Ok(None) };
        if file == manifest {
            return Ok(None);
        }
        let manifest_path = format!("{directory}/{manifest}");
        let Some(bytes) = self.fetch(&manifest_path).await? else { return Ok(None) };
        let invalid_manifest = |reason: String| RegistryError::UpstreamResponse {
            url: self.upstream.document_url(&manifest_path),
            reason,
        };
        let text =
            std::str::from_utf8(&bytes).map_err(|err| err.to_string()).map_err(invalid_manifest)?;
        match pick_file_checksum_from_shasums_file(text, file) {
            Ok(integrity) => Ok(Some(integrity.parse().expect("a validated SHA-256 SRI"))),
            Err(PickFileChecksumError::NotFound { .. }) => Ok(None),
            Err(err @ PickFileChecksumError::Malformed { .. }) => {
                Err(invalid_manifest(err.to_string()))
            }
        }
    }

    async fn document(&self, path: &str) -> Result<Vec<u8>, RegistryError> {
        self.fetch(path).await?.ok_or(RegistryError::NotFound)
    }

    /// A document through the proxy cache. The cache key is a digest of the
    /// path, so two paths never share an entry.
    async fn fetch(&self, path: &str) -> Result<Option<Vec<u8>>, RegistryError> {
        let name = CanonicalPackageName::from_stored(&sha256_hex(path.as_bytes()), ECOSYSTEM);
        let request = UpstreamDocument {
            name: &name,
            relative_path: path,
            accept: None,
            limit: DOCUMENT_LIMIT,
        };
        load_upstream_document(self.state, self.upstream, self.namespace, request, |doc| {
            Ok(doc.bytes)
        })
        .await
    }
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
