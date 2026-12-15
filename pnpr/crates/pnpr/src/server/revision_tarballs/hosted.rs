//! Revision `0` of a hosted version: the tar of its published `.tgz`, or the
//! tar a hosted tar registry stores.

use super::{
    super::{
        Integrity,
        Storage,
        Value,
        hosted_read_namespace,
        is_tar_registry,
        serve_hosted_stored_tar,
        tgz_integrity_key,
    },
    AppState,
    CanonicalPackageName,
    HeaderMap,
    Identity,
    RegistryError,
    Response,
    RevisionResource,
    TarSource,
    TarballRevision,
    TgzTrust,
    ensure_osv_allowed,
    not_found,
    private_no_cache,
    revision_tarball_response,
    tar_decode_limit,
};
use axum::response::IntoResponse;
use pnpm_crypto_hash::has_complete_sha512_digest;

pub(super) async fn serve_hosted_revision_tarball(
    state: &AppState,
    identity: &Identity,
    headers: &HeaderMap,
    source: &str,
    (package, version, revision): (&CanonicalPackageName, &str, TarballRevision),
) -> Response {
    let namespace = match hosted_read_namespace(state, identity, source, package.as_str()) {
        Ok(namespace) => namespace,
        Err(err) => return err.into_response(),
    };
    // `serve_hosted_stored_tar` screens the version itself.
    if revision.get() == 0 && is_tar_registry(state, source) {
        let tar = serve_hosted_stored_tar(state, headers, &namespace, (package, version));
        return private_no_cache(tar.await);
    }
    if let Err(err) = ensure_osv_allowed(state, package, version) {
        return err.into_response();
    }
    if revision.get() != 0 {
        return not_found();
    }
    let storage = state.inner.storage.for_hosted(&namespace, pnpr_registry::Ecosystem::Npm);
    let original = match hosted_original(&storage, package, version).await {
        Ok(Some(original)) => original,
        Ok(None) => return not_found(),
        Err(err) => return err.into_response(),
    };
    open_hosted_revision_tarball(state, headers, &storage, package, version, original).await
}

/// The published `.tgz` of a hosted version.
struct HostedOriginal {
    /// The version's `.tgz` integrity, which keys the tar-integrity table and
    /// the level-19 variant.
    tgz_integrity: String,
    unpacked_size: Option<u64>,
}

/// The hosted version's published `.tgz`, while its tar has a recorded
/// `sha512` digest. A version without a recorded tar has none to serve.
async fn hosted_original(
    storage: &Storage,
    package: &CanonicalPackageName,
    version: &str,
) -> Result<Option<HostedOriginal>, RegistryError> {
    let Some(manifest) = storage.read_hosted_version(package, version).await? else {
        return Ok(None);
    };
    let manifest = serde_json::from_str::<Value>(&manifest)?;
    let Some(dist) = manifest.get("dist").and_then(Value::as_object) else {
        return Ok(None);
    };
    let Some(tgz_integrity) = tgz_integrity_key(dist) else { return Ok(None) };
    let table = storage.read_tar_integrities(package).await?;
    let derived = table.get(&tgz_integrity);
    let has_tar = derived
        .and_then(|tar| tar.tar_integrity.parse::<Integrity>().ok())
        .is_some_and(|tar| has_complete_sha512_digest(&tar));
    let unpacked_size = derived
        .and_then(|tar| tar.unpacked_size)
        .or_else(|| dist.get("unpackedSize").and_then(Value::as_u64));
    Ok(has_tar.then_some(HostedOriginal { tgz_integrity, unpacked_size }))
}

async fn open_hosted_revision_tarball(
    state: &AppState,
    headers: &HeaderMap,
    storage: &Storage,
    package: &CanonicalPackageName,
    version: &str,
    original: HostedOriginal,
) -> Response {
    let filename = package.tarball_name_for_version(version);
    let (body, len) = match storage.open_hosted_blob(package, &filename).await {
        Ok(Some(blob)) => blob,
        Ok(None) => return not_found(),
        Err(err) => return err.into_response(),
    };
    let source = TarSource {
        name: Some(package.clone()),
        tgz_integrity: Some(original.tgz_integrity),
        keeps_content: true,
        trust: TgzTrust::Verified,
        tar_integrity_known: true,
        decode_limit: tar_decode_limit(original.unpacked_size),
    };
    revision_tarball_response(state, headers, body, len, RevisionResource::Gzip(source)).await
}
