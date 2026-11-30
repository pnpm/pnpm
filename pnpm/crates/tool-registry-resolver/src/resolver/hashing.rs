//! Hashing a download that the release reports no digest for.

use std::sync::Arc;

use pnpm_network::ThrottledClient;
use ssri::{
    Algorithm,
    IntegrityOpts,
};

use super::result::{
    host_cpu,
    host_os,
};
use crate::{
    error::ToolResolverError,
    variants::Download,
};

/// Download and hash the host's download when it has no hash yet. Another
/// platform's is left without one: hashing it would download a file this
/// machine never runs.
pub(super) async fn hash_host_download(
    http_client: &ThrottledClient,
    downloads: &mut [Download],
) -> Result<(), ToolResolverError> {
    let is_host = |download: &&mut Download| {
        download.integrity.is_none()
            && download.target.os() == host_os()
            && download.target.cpu() == host_cpu()
    };
    for download in downloads.iter_mut().filter(is_host) {
        let url = download.url.clone();
        let failed =
            |error| ToolResolverError::Download { url: url.clone(), error: Arc::new(error) };
        let client = http_client.acquire_for_url(&url).await.map_err(failed)?;
        let response = client
            .get(&url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(failed)?;
        let body = response.bytes().await.map_err(failed)?;
        let integrity = IntegrityOpts::new()
            .algorithm(Algorithm::Sha256)
            .chain(&body)
            .result();
        download.integrity = Some(integrity);
    }
    Ok(())
}
