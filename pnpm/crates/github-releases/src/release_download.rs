//! A second route to a release file, through the API.

use crate::{
    GITHUB_API_URL,
    GitHubAuth,
    GithubApi,
    GithubApiError,
};
use percent_encoding::{
    AsciiSet,
    NON_ALPHANUMERIC,
    percent_decode_str,
    utf8_percent_encode,
};
use pnpm_env_replace::{
    EnvVar,
    SystemEnv,
};
use pnpm_network::{
    ThrottledClient,
    UNPRIORITIZED,
};
use serde::Deserialize;
use std::sync::Arc;

/// The address release files are downloaded from.
pub const GITHUB_DOWNLOAD_URL: &str = "https://github.com";

/// Finds the storage address of a release file through the API, for a
/// download whose own address keeps failing. Both addresses redirect to the
/// same storage, so this helps when only the download address is degraded.
#[derive(Debug, Clone)]
pub struct ReleaseDownloadFallback {
    api: GithubApi,
    download_url: String,
}

impl ReleaseDownloadFallback {
    /// The fallback for files on GitHub, with the credential policy `auth`.
    #[must_use]
    pub fn new<Sys: EnvVar>(auth: GitHubAuth) -> Self {
        Self {
            api: GithubApi::new::<Sys>(GITHUB_API_URL, auth),
            download_url: GITHUB_DOWNLOAD_URL.to_string(),
        }
    }

    /// Read downloads under `download_url` from the API at `api_url`,
    /// anonymously.
    #[must_use]
    pub fn with_sources(mut self, download_url: &str, api_url: &str) -> Self {
        self.api = GithubApi::new::<SystemEnv>(api_url, GitHubAuth::Anonymous);
        self.download_url = download_url.trim_end_matches('/').to_string();
        self
    }

    /// The name of the release file `url` downloads, or `None` when `url` is
    /// not a release download this fallback covers.
    #[must_use]
    pub fn covers(&self, url: &str) -> Option<String> {
        ReleaseDownload::parse(&self.download_url, url).map(|file| file.name)
    }

    /// The address the API redirects to for the release file `url`
    /// downloads. `None` when `url` is not such a download, the release no
    /// longer has the file, or the API answers without a redirect.
    pub async fn storage_url(
        &self,
        http_client: &ThrottledClient,
        url: &str,
    ) -> Result<Option<String>, GithubApiError> {
        let Some(file) = ReleaseDownload::parse(&self.download_url, url) else { return Ok(None) };
        let api = &self.api;
        let release_url =
            format!("{}/repos/{}/releases/tags/{}", api.url, file.repository, file.tag_path());
        let body = api.get(http_client, &release_url).await?;
        let release: ReleaseFiles = serde_json::from_str(&body)
            .map_err(|error| GithubApiError::Parse { url: release_url, error: Arc::new(error) })?;
        let Some(asset) = release.assets
            .into_iter()
            .find(|asset| asset.name == file.name)
        else {
            return Ok(None);
        };
        let asset_url =
            format!("{}/repos/{}/releases/assets/{}", api.url, file.repository, asset.id);
        api.asset_location(http_client, &asset_url).await
    }
}

impl GithubApi {
    /// Where the API redirects a request for the bytes of the asset at
    /// `url`, once it stops redirecting to itself, as it does for a
    /// repository that was renamed.
    async fn asset_location(
        &self,
        http_client: &ThrottledClient,
        url: &str,
    ) -> Result<Option<String>, GithubApiError> {
        let mut url = url.to_string();
        for _ in 0..=MAX_API_REDIRECTS {
            match self.asset_redirect(http_client, &url).await? {
                Some(location) if self.is_own_url(&location) => url = location,
                location => return Ok(location),
            }
        }
        Ok(None)
    }

    /// The `Location` the API answers a request for the bytes of the asset
    /// at `url` with, or `None` when it answers without a redirect.
    async fn asset_redirect(
        &self,
        http_client: &ThrottledClient,
        url: &str,
    ) -> Result<Option<String>, GithubApiError> {
        let network =
            |error| GithubApiError::Network { url: url.to_string(), error: Arc::new(error) };
        let client = http_client
            .acquire_for_url_without_redirects_with_priority(url, UNPRIORITIZED)
            .await
            .map_err(network)?;
        // Without this media type the API answers with the asset's description.
        let mut request = client.get(url).header("accept", "application/octet-stream");
        if let Some(token) = &self.token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let response = request.send().await.map_err(network)?;
        if response.status().is_redirection() {
            return Ok(response
                .headers()
                .get("location")
                .map(reqwest::header::HeaderValue::to_str)
                .and_then(Result::ok)
                .map(str::to_string));
        }
        if !response.status().is_success() {
            return Err(self.status_error(url.to_string(), &response));
        }
        Ok(None)
    }
}

/// How many times the API may redirect an asset request to itself.
const MAX_API_REDIRECTS: usize = 3;

/// A release file, as its download address names it.
#[derive(Debug, PartialEq, Eq)]
pub struct ReleaseDownload {
    /// `<owner>/<repository>`.
    pub repository: String,
    pub tag: String,
    pub name: String,
}

impl ReleaseDownload {
    /// Read `<download_url>/<owner>/<repository>/releases/download/<tag>/<name>`.
    fn parse(download_url: &str, url: &str) -> Option<Self> {
        Self::from_path(url.strip_prefix(download_url)?.strip_prefix('/')?)
    }

    /// Read `<owner>/<repository>/releases/download/<tag>/<name>`, a download
    /// address relative to the host.
    #[must_use]
    pub fn from_path(path: &str) -> Option<Self> {
        if path.contains(['?', '#']) {
            return None;
        }
        let (repository, file) = path.split_once("/releases/download/")?;
        let (owner, name) = repository.split_once('/')?;
        let (tag, file_name) = file.rsplit_once('/')?;
        let tag = percent_decode_str(tag)
            .decode_utf8()
            .ok()?
            .into_owned();
        let file_name = percent_decode_str(file_name)
            .decode_utf8()
            .ok()?
            .into_owned();
        if !is_account_or_repository_name(owner)
            || !is_account_or_repository_name(name)
            || tag
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
            || matches!(file_name.as_str(), "" | "." | "..")
            || file_name.contains(['/', '\\'])
        {
            return None;
        }
        Some(Self { repository: repository.to_string(), tag, name: file_name })
    }
}

impl ReleaseDownload {
    /// The tag as a URL path. A `/` of the tag stays a separator, which the
    /// API reads as part of the tag.
    #[must_use]
    pub fn tag_path(&self) -> String {
        self.tag
            .split('/')
            .map(|part| utf8_percent_encode(part, ESCAPED_IN_PATH_PART).to_string())
            .collect::<Vec<_>>()
            .join("/")
    }
}

const ESCAPED_IN_PATH_PART: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn is_account_or_repository_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[derive(Deserialize)]
struct ReleaseFiles {
    #[serde(default)]
    assets: Vec<ReleaseFileId>,
}

#[derive(Deserialize)]
struct ReleaseFileId {
    id: u64,
    name: String,
}

#[cfg(test)]
mod tests;
