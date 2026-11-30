//! Reading a repository's releases from the GitHub API.

use std::sync::Arc;

use derive_more::{
    Display,
    Error,
};
use jiff::Timestamp;
use miette::Diagnostic;
use pnpm_network::ThrottledClient;
use serde::Deserialize;

/// The API's own address. A credential is sent nowhere else.
pub const GITHUB_API_URL: &str = "https://api.github.com";

/// How many releases one request asks for, the most the API returns.
pub const PAGE_SIZE: usize = 100;

#[derive(Debug, Display, Error, Diagnostic)]
pub enum ReleaseError {
    #[display("Failed to fetch {url}: {error}")]
    #[diagnostic(code(ERR_PNPM_TOOL_REGISTRY_FETCH))]
    Network {
        url: String,
        #[error(source)]
        error: Arc<reqwest::Error>,
    },

    #[display("Fetching {url} responded with status {status}")]
    #[diagnostic(code(ERR_PNPM_TOOL_REGISTRY_STATUS), help("{help}"))]
    StatusNotOk { url: String, status: u16, help: String },

    #[display("Could not parse the releases from {url}: {error}")]
    #[diagnostic(code(ERR_PNPM_TOOL_RELEASES_PARSE))]
    Parse {
        url: String,
        #[error(source)]
        error: Arc<serde_json::Error>,
    },
}

/// One release of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    #[serde(rename = "tag_name")]
    pub tag: String,
    /// When the release was published, as the API writes it.
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

impl Release {
    /// When the release was published. `None` when the API gave no time it
    /// could be read from.
    #[must_use]
    pub fn published_time(&self) -> Option<Timestamp> {
        self.published_at
            .as_deref()?
            .parse()
            .ok()
    }
}

/// One file of a release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
    /// `sha256:<hex>`, for an asset uploaded since GitHub reports digests.
    #[serde(default)]
    pub digest: Option<String>,
}

/// Where releases are read from, and with which credential.
#[derive(Debug, Clone)]
pub struct GithubApi {
    pub url: String,
    token: Option<String>,
}

impl GithubApi {
    /// The API at `url`. A token from `GH_TOKEN`, or else `GITHUB_TOKEN`, is
    /// sent only when `authenticate` is set and `url` is GitHub's own.
    #[must_use]
    pub fn new(url: &str, authenticate: bool) -> Self {
        let from_environment = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|token| token.trim().to_string())
        };
        let token = ["GH_TOKEN", "GITHUB_TOKEN"]
            .into_iter()
            .filter(|_| authenticate && url == GITHUB_API_URL)
            .filter_map(from_environment)
            .find(|token| !token.is_empty());
        Self { url: url.trim_end_matches('/').to_string(), token }
    }

    /// One page of the releases of `repository`, newest first. Pages are
    /// numbered from 1.
    pub async fn releases(
        &self,
        http_client: &ThrottledClient,
        repository: &str,
        page: usize,
    ) -> Result<Vec<Release>, ReleaseError> {
        let url =
            format!("{}/repos/{repository}/releases?per_page={PAGE_SIZE}&page={page}", self.url);
        let body = self.get(http_client, &url).await?;
        serde_json::from_str(&body)
            .map_err(|error| ReleaseError::Parse { url, error: Arc::new(error) })
    }

    /// The release of `repository` with the tag `tag`, or `None` when the
    /// repository has none.
    pub async fn release_by_tag(
        &self,
        http_client: &ThrottledClient,
        repository: &str,
        tag: &str,
    ) -> Result<Option<Release>, ReleaseError> {
        let url = format!("{}/repos/{repository}/releases/tags/{tag}", self.url);
        match self.get(http_client, &url).await {
            Ok(body) => serde_json::from_str(&body)
                .map(Some)
                .map_err(|error| ReleaseError::Parse { url, error: Arc::new(error) }),
            Err(ReleaseError::StatusNotOk { status: 404, .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The body of `url`, which is on the API or a file of a repository.
    pub async fn get(
        &self,
        http_client: &ThrottledClient,
        url: &str,
    ) -> Result<String, ReleaseError> {
        let network =
            |error| ReleaseError::Network { url: url.to_string(), error: Arc::new(error) };
        let client = http_client.acquire_for_url(url).await.map_err(network)?;
        let mut request = client.get(url);
        if url.starts_with(&self.url) {
            request = request.header("accept", "application/vnd.github+json");
            if let Some(token) = &self.token {
                request = request.header("authorization", format!("Bearer {token}"));
            }
        }
        let response = request.send().await.map_err(network)?;
        if !response.status().is_success() {
            return Err(self.status_error(url.to_string(), &response));
        }
        response.text().await.map_err(network)
    }

    fn status_error(&self, url: String, response: &reqwest::Response) -> ReleaseError {
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .map(reqwest::header::HeaderValue::to_str)
                .and_then(Result::ok)
        };
        let reset = header("x-ratelimit-reset")
            .filter(|_| header("x-ratelimit-remaining") == Some("0"))
            .and_then(|seconds| Timestamp::from_second(seconds.parse().ok()?).ok());
        let help = status_help(status, self.token.is_some(), reset);
        ReleaseError::StatusNotOk { url, status, help }
    }
}

/// What to suggest when the request is turned down. A credential gives the
/// same status another cause, so the advice follows which request was made.
fn status_help(status: u16, authenticated: bool, reset: Option<Timestamp>) -> String {
    let limit = reset
        .map(|reset| format!(" The rate limit of this address resets at {reset}."))
        .unwrap_or_default();
    match (status, authenticated) {
        (404, _) => "The aqua registry or the repository has no such file or release.".to_string(),
        (401, _) => {
            "GitHub rejected the credential in GH_TOKEN or GITHUB_TOKEN. Check that it is valid, or unset it to ask anonymously.".to_string()
        }
        (_, true) => {
            format!("GitHub refused the authenticated request. The token may lack access, or its rate limit may be spent.{limit}")
        }
        (_, false) => {
            format!("GitHub limits requests without a credential to 60 an hour for one address.{limit} Set GH_TOKEN or GITHUB_TOKEN to authenticate.")
        }
    }
}

#[cfg(test)]
mod tests;
