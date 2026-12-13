//! Fetchers for SHASUMS files whose `OpenPGP` signature is verified
//! against embedded release keys before their rows are trusted.

use std::{
    path::Path,
    sync::Arc,
};

use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};

use crate::{
    FetchVerifiedBunShasumsError,
    FetchVerifiedNodeShasumsError,
    ReleaseSignatureError,
    ShasumsFileItem,
    TrustedReleaseKey,
    disk_cache::{
        ShasumsTrust,
        read_cached_bytes,
        read_cached_shasums,
        write_cached_shasums,
    },
    fetch_shasums_file_raw_with_auth,
    parse_shasums_file,
    signatures::{
        cleartext_signed_by_trusted_key,
        is_signed_by_trusted_node_release_key,
    },
};

/// Fetch a Node.js release's `SHASUMS256.txt` and verify its
/// detached `OpenPGP` signature (`SHASUMS256.txt.sig`) against the
/// embedded Node.js release keys before returning the body.
pub async fn fetch_verified_node_shasums(
    http_client: &ThrottledClient,
    shasums_url: &str,
) -> Result<String, FetchVerifiedNodeShasumsError> {
    let (body, _signature) =
        fetch_verified_node_shasums_with_signature(http_client, shasums_url, None).await?;
    Ok(body)
}

/// [`fetch_verified_node_shasums`], additionally returning the verified
/// detached signature so the disk cache can persist it as the entry's
/// verification evidence.
async fn fetch_verified_node_shasums_with_signature(
    http_client: &ThrottledClient,
    shasums_url: &str,
    auth_headers: Option<&AuthHeaders>,
) -> Result<(String, Vec<u8>), FetchVerifiedNodeShasumsError> {
    let shasums_bytes =
        fetch_node_shasums_bytes(http_client, shasums_url, "SHASUMS256.txt", auth_headers).await?;
    let signature_url = format!("{shasums_url}.sig");
    let signature_bytes =
        fetch_node_shasums_bytes(http_client, &signature_url, "SHASUMS256.txt.sig", auth_headers)
            .await?;

    if !is_signed_by_trusted_node_release_key(&shasums_bytes, &signature_bytes)? {
        return Err(FetchVerifiedNodeShasumsError::SignatureInvalid {
            url: pnpm_network::redact_url_for_display(shasums_url),
        });
    }

    let body = String::from_utf8(shasums_bytes)
        .map_err(|error| FetchVerifiedNodeShasumsError::InvalidUtf8 {
            url: pnpm_network::redact_url_for_display(shasums_url),
            error: Arc::new(error),
        })?;
    Ok((body, signature_bytes))
}

/// Like [`fetch_shasums_file`](crate::fetch_shasums_file), but first verifies the SHASUMS file's
/// detached `OpenPGP` signature against the Node.js release keys.
pub async fn fetch_verified_node_shasums_file(
    http_client: &ThrottledClient,
    shasums_url: &str,
) -> Result<Vec<ShasumsFileItem>, FetchVerifiedNodeShasumsError> {
    fetch_verified_node_shasums_file_cached(http_client, shasums_url, None).await
}

/// Like [`fetch_verified_node_shasums_file`], backed by the disk cache
/// when `cache_dir` is given. The cache stores the body together with
/// its detached signature, and a cache hit re-verifies that signature
/// against the embedded release keys: the cache directory is
/// project-configurable, so a pre-seeded entry must prove it is a
/// genuine release body before it is served. Any verification failure
/// is a miss and the pair is refetched. `shasums_url` must be
/// version-pinned, a mutable URL must never be handed to the cache.
pub async fn fetch_verified_node_shasums_file_cached(
    http_client: &ThrottledClient,
    shasums_url: &str,
    cache_dir: Option<&Path>,
) -> Result<Vec<ShasumsFileItem>, FetchVerifiedNodeShasumsError> {
    fetch_verified_node_shasums_file_cached_inner(http_client, shasums_url, cache_dir, None).await
}

/// Like [`fetch_verified_node_shasums_file_cached`], selecting URL-scoped
/// authorization independently for the body and detached signature.
/// Auth-aware fetches bypass the URL-keyed cache so redirects cannot move
/// metadata across credential boundaries.
pub async fn fetch_verified_node_shasums_file_cached_with_auth_headers(
    http_client: &ThrottledClient,
    shasums_url: &str,
    cache_dir: Option<&Path>,
    auth_headers: &AuthHeaders,
) -> Result<Vec<ShasumsFileItem>, FetchVerifiedNodeShasumsError> {
    fetch_verified_node_shasums_file_cached_inner(
        http_client,
        shasums_url,
        cache_dir,
        Some(auth_headers),
    )
    .await
}

async fn fetch_verified_node_shasums_file_cached_inner(
    http_client: &ThrottledClient,
    shasums_url: &str,
    cache_dir: Option<&Path>,
    auth_headers: Option<&AuthHeaders>,
) -> Result<Vec<ShasumsFileItem>, FetchVerifiedNodeShasumsError> {
    let signature_url = format!("{shasums_url}.sig");
    let cache_dir = if auth_headers.is_some() { None } else { cache_dir };
    if let Some(body) = read_cached_shasums(cache_dir, ShasumsTrust::Verified, shasums_url, None)
        && let Some(signature) =
            read_cached_bytes(cache_dir, ShasumsTrust::Verified, &signature_url, None)
        && is_signed_by_trusted_node_release_key(body.as_bytes(), &signature).unwrap_or(false)
    {
        return Ok(parse_shasums_file(&body));
    }
    let (body, signature) =
        fetch_verified_node_shasums_with_signature(http_client, shasums_url, auth_headers).await?;
    write_cached_shasums(cache_dir, ShasumsTrust::Verified, shasums_url, body.as_bytes());
    write_cached_shasums(cache_dir, ShasumsTrust::Verified, &signature_url, &signature);
    Ok(parse_shasums_file(&body))
}

/// Bun's release signing key, as Bun's official Docker images embed it
/// (<https://github.com/oven-sh/bun/tree/b6a5ecee50b62a502cb5c60fcf38a6d8a7a2a086/dockerhub>).
const BUN_RELEASE_KEYS: &[TrustedReleaseKey] = &[TrustedReleaseKey {
    fingerprint: "F3DCC08A8572C0749B3E18888EAB4D40A7B22B59",
    armored_key: include_str!("bun_release_keys/F3DCC08A8572C0749B3E18888EAB4D40A7B22B59.asc"),
}];

/// Download a Bun release's clearsigned `SHASUMS256.txt.asc` and parse its
/// rows once its signature verifies against the embedded Bun release key.
///
/// Backed by the disk cache when `cache_dir` is given. The cache stores the
/// signed file, and a cache hit re-verifies its signature: the cache
/// directory is project-configurable, so a pre-seeded entry must prove it
/// is a genuine release before it is served. Any verification failure is a
/// miss and the file is refetched under `retry_opts`.
/// `signed_shasums_url` must be version-pinned, a mutable URL must never be
/// handed to the cache.
pub async fn fetch_verified_bun_shasums_file_cached(
    http_client: &ThrottledClient,
    signed_shasums_url: &str,
    cache_dir: Option<&Path>,
    retry_opts: RetryOpts,
) -> Result<Vec<ShasumsFileItem>, FetchVerifiedBunShasumsError> {
    if let Some(message) =
        read_cached_shasums(cache_dir, ShasumsTrust::Verified, signed_shasums_url, None)
        && let Ok(Some(text)) = cleartext_signed_by_trusted_key(&message, BUN_RELEASE_KEYS)
    {
        return Ok(parse_shasums_file(&text));
    }
    let message =
        fetch_shasums_file_raw_with_auth(http_client, signed_shasums_url, None, retry_opts)
            .await
            .map_err(FetchVerifiedBunShasumsError::Fetch)?;
    let text = cleartext_signed_by_trusted_key(&message, BUN_RELEASE_KEYS)
        .map_err(|error| bun_signature_error(signed_shasums_url, error))?
        .ok_or_else(|| FetchVerifiedBunShasumsError::SignatureInvalid {
            url: pnpm_network::redact_url_for_display(signed_shasums_url),
        })?;
    write_cached_shasums(cache_dir, ShasumsTrust::Verified, signed_shasums_url, message.as_bytes());
    Ok(parse_shasums_file(&text))
}

fn bun_signature_error(url: &str, error: ReleaseSignatureError) -> FetchVerifiedBunShasumsError {
    match error {
        ReleaseSignatureError::Unreadable { error } => {
            FetchVerifiedBunShasumsError::SignatureUnreadable {
                url: pnpm_network::redact_url_for_display(url),
                error,
            }
        }
        ReleaseSignatureError::FingerprintMismatch { expected, actual } => {
            FetchVerifiedBunShasumsError::EmbeddedKeyFingerprintMismatch { expected, actual }
        }
    }
}

async fn fetch_node_shasums_bytes(
    http_client: &ThrottledClient,
    url: &str,
    what: &'static str,
    auth_headers: Option<&AuthHeaders>,
) -> Result<Vec<u8>, FetchVerifiedNodeShasumsError> {
    let (status, body) = if let Some(auth_headers) = auth_headers {
        let response = http_client
            .get_bytes_with_secure_auth_headers(url, auth_headers)
            .await
            .map_err(|error| node_shasums_network_error(what, url, error))?;
        (response.status, response.body)
    } else {
        let response = http_client
            .acquire_for_url(url)
            .await
            .map_err(|error| node_shasums_network_error(what, url, error))?
            .get(url)
            .send()
            .await
            .map_err(|error| node_shasums_network_error(what, url, error))?;
        let status = response.status();
        let body =
            response.bytes().await.map_err(|error| node_shasums_network_error(what, url, error))?;
        (status, body.to_vec())
    };
    if !status.is_success() {
        return Err(FetchVerifiedNodeShasumsError::StatusNotOk {
            what,
            url: pnpm_network::redact_url_for_display(url),
            status: status.as_u16(),
        });
    }
    Ok(body)
}

fn node_shasums_network_error(
    what: &'static str,
    url: &str,
    error: reqwest::Error,
) -> FetchVerifiedNodeShasumsError {
    FetchVerifiedNodeShasumsError::Network {
        what,
        url: pnpm_network::redact_url_for_display(url),
        error: Arc::new(pnpm_network::redact_request_error(error)),
    }
}
