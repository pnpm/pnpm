//! Reading a repository's releases from the GitHub API.

#[cfg(target_family = "wasm")]
extern crate pnpm_http as reqwest;

pub use mirror::{
    GithubMirror,
    mirrored_download_url,
};
pub use pnpm_env_replace::{
    EnvVar,
    SystemEnv,
};
pub use release_download::{
    GITHUB_DOWNLOAD_URL,
    ReleaseDownload,
    ReleaseDownloadFallback,
};

use std::sync::Arc;

use derive_more::{
    Display,
    Error,
};
use jiff::Timestamp;
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use serde::Deserialize;

mod mirror;
mod release_download;

/// The API's own address. A credential is sent nowhere else.
pub const GITHUB_API_URL: &str = "https://api.github.com";

/// How many releases one request asks for, the most the API returns.
pub const PAGE_SIZE: usize = 100;

/// Whether a GitHub credential from the environment may be sent with API requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubAuth {
    /// Send a token from `GH_TOKEN`, or else `GITHUB_TOKEN`, when talking to GitHub's API.
    FromEnv,
    /// Send no credential, e.g. when certificate verification is relaxed or talking to a mirror.
    Anonymous,
}

impl GitHubAuth {
    /// Derive the credential policy from `strict-ssl`: when certificate verification is relaxed,
    /// no GitHub credential is sent over that client.
    #[must_use]
    pub fn from_strict_ssl(strict_ssl: Option<bool>) -> Self {
        match strict_ssl {
            Some(false) => Self::Anonymous,
            Some(true) | None => Self::FromEnv,
        }
    }
}

#[derive(Debug, Display, Error)]
pub enum GithubApiError {
    #[display("Failed to fetch {url}: {error}")]
    Network {
        url: String,
        #[error(source)]
        error: Arc<reqwest::Error>,
    },

    #[display("Fetching {url} responded with status {status}")]
    StatusNotOk {
        url: String,
        status: u16,
        authenticated: bool,
        rate_limit_reset: Option<Timestamp>,
        /// The request went to a [`GithubMirror`], which no GitHub token
        /// reaches.
        from_mirror: bool,
    },

    #[display("Could not parse the releases from {url}: {error}")]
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
    /// A tag with no release metadata, as read from a repository's tags.
    fn from_tag(tag: String) -> Self {
        Self { tag, published_at: None, prerelease: false, draft: false, assets: Vec::new() }
    }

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

#[derive(Deserialize)]
struct RepositoryTag {
    name: String,
}

#[derive(Deserialize)]
struct GitRef {
    #[serde(rename = "ref")]
    name: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum GitRefResponse {
    Single(GitRef),
    Multiple(Vec<GitRef>),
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
    /// The credentials for a [`GithubMirror`]'s API, looked up by URL.
    mirror_auth: Option<AuthHeaders>,
}

impl GithubApi {
    /// The API at `url`. A token from `GH_TOKEN`, or else `GITHUB_TOKEN`, is
    /// read through `Sys` and sent only when `auth` is [`GitHubAuth::FromEnv`]
    /// and `url` is GitHub's own.
    #[must_use]
    pub fn new<Sys: EnvVar>(url: &str, auth: GitHubAuth) -> Self {
        let url = url.trim_end_matches('/');
        let token = match auth {
            GitHubAuth::FromEnv if url == GITHUB_API_URL => ["GH_TOKEN", "GITHUB_TOKEN"]
                .into_iter()
                .filter_map(Sys::var)
                .map(|token| token.trim().to_string())
                .find(|token| !token.is_empty()),
            GitHubAuth::FromEnv | GitHubAuth::Anonymous => None,
        };
        Self { url: url.to_string(), token, mirror_auth: None }
    }

    /// A mirror's API at `url`, sent the credential `auth` has for each
    /// request's URL. No GitHub token is sent to it.
    #[must_use]
    fn with_mirror_auth(url: &str, auth: AuthHeaders) -> Self {
        Self { url: url.trim_end_matches('/').to_string(), token: None, mirror_auth: Some(auth) }
    }

    /// The credential for a request to `url`: a mirror's, which the
    /// configuration scopes by URL, or the GitHub token, for the API only.
    fn authorization(&self, url: &str) -> Option<String> {
        if let Some(auth) = &self.mirror_auth {
            return auth.for_secure_url(url);
        }
        self.token
            .as_ref()
            .filter(|_| self.is_own_url(url))
            .map(|token| format!("Bearer {token}"))
    }

    /// Parse a JSON array of releases from `body`.
    pub fn parse_releases(url: &str, body: &str) -> Result<Vec<Release>, GithubApiError> {
        serde_json::from_str(body)
            .map_err(|error| GithubApiError::Parse { url: url.to_string(), error: Arc::new(error) })
    }

    /// Parse a JSON array of repository tags from `body`.
    pub fn parse_tags(url: &str, body: &str) -> Result<Vec<Release>, GithubApiError> {
        serde_json::from_str::<Vec<RepositoryTag>>(body)
            .map(|tags| {
                tags.into_iter()
                    .map(|tag| Release::from_tag(tag.name))
                    .collect()
            })
            .map_err(|error| GithubApiError::Parse { url: url.to_string(), error: Arc::new(error) })
    }

    /// Parse a git reference response from `body`, returning a tag release only
    /// when it holds the exact tag `refs/tags/{tag}`.
    pub fn parse_tag_ref(
        url: &str,
        body: &str,
        tag: &str,
    ) -> Result<Option<Release>, GithubApiError> {
        let parsed: GitRefResponse = serde_json::from_str(body)
            .map_err(|error| GithubApiError::Parse {
                url: url.to_string(),
                error: Arc::new(error),
            })?;
        let matches = |git_ref: &GitRef| git_ref.name.strip_prefix("refs/tags/") == Some(tag);
        let found = match parsed {
            GitRefResponse::Single(git_ref) => matches(&git_ref),
            GitRefResponse::Multiple(refs) => refs.iter().any(matches),
        };
        Ok(found.then(|| Release::from_tag(tag.to_string())))
    }

    /// One page of the releases of `repository`, newest first. Pages are
    /// numbered from 1.
    pub async fn releases(
        &self,
        http_client: &ThrottledClient,
        repository: &str,
        page: usize,
    ) -> Result<Vec<Release>, GithubApiError> {
        let url =
            format!("{}/repos/{repository}/releases?per_page={PAGE_SIZE}&page={page}", self.url);
        let body = self.get(http_client, &url).await?;
        Self::parse_releases(&url, &body)
    }

    /// The release of `repository` with the tag `tag`, or `None` when the
    /// repository has none.
    pub async fn release_by_tag(
        &self,
        http_client: &ThrottledClient,
        repository: &str,
        tag: &str,
    ) -> Result<Option<Release>, GithubApiError> {
        let url = format!("{}/repos/{repository}/releases/tags/{tag}", self.url);
        match self.get(http_client, &url).await {
            Ok(body) => serde_json::from_str(&body)
                .map(Some)
                .map_err(|error| GithubApiError::Parse { url, error: Arc::new(error) }),
            Err(GithubApiError::StatusNotOk { status: 404, .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// One page of the tags of `repository`. Pages are numbered from 1.
    pub async fn tags(
        &self,
        http_client: &ThrottledClient,
        repository: &str,
        page: usize,
    ) -> Result<Vec<Release>, GithubApiError> {
        let url = format!("{}/repos/{repository}/tags?per_page={PAGE_SIZE}&page={page}", self.url);
        let body = self.get(http_client, &url).await?;
        Self::parse_tags(&url, &body)
    }

    /// The tag `tag` of `repository`, or `None` when the repository has none.
    pub async fn tag_by_name(
        &self,
        http_client: &ThrottledClient,
        repository: &str,
        tag: &str,
    ) -> Result<Option<Release>, GithubApiError> {
        let url = format!("{}/repos/{repository}/git/ref/tags/{tag}", self.url);
        match self.get(http_client, &url).await {
            Ok(body) => Self::parse_tag_ref(&url, &body, tag),
            Err(GithubApiError::StatusNotOk { status: 404, .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The body of `url`, which is on the API or a file of a repository.
    pub async fn get(
        &self,
        http_client: &ThrottledClient,
        url: &str,
    ) -> Result<String, GithubApiError> {
        let network =
            |error| GithubApiError::Network { url: url.to_string(), error: Arc::new(error) };
        let client = http_client.acquire_for_url(url).await.map_err(network)?;
        let mut request = client.get(url);
        if self.is_own_url(url) {
            request = request.header("accept", "application/vnd.github+json");
        }
        if let Some(authorization) = self.authorization(url) {
            request = request.header("authorization", authorization);
        }
        let response = request.send().await.map_err(network)?;
        if !response.status().is_success() {
            return Err(self.status_error(url.to_string(), &response));
        }
        response.text().await.map_err(network)
    }

    /// Whether `url` is on this API. Its address must end at `/`, `?`, or
    /// `#`, so a host that merely starts with it does not match.
    fn is_own_url(&self, url: &str) -> bool {
        url.strip_prefix(&self.url)
            .is_some_and(|rest| matches!(rest.chars().next(), None | Some('/' | '?' | '#')))
    }

    fn status_error(&self, url: String, response: &reqwest::Response) -> GithubApiError {
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .map(reqwest::header::HeaderValue::to_str)
                .and_then(Result::ok)
        };
        let rate_limit_reset = header("x-ratelimit-reset")
            .filter(|_| header("x-ratelimit-remaining") == Some("0"))
            .and_then(|seconds| Timestamp::from_second(seconds.parse().ok()?).ok());
        GithubApiError::StatusNotOk {
            url,
            status,
            authenticated: self.token.is_some(),
            rate_limit_reset,
            from_mirror: self.mirror_auth.is_some(),
        }
    }
}

/// What to suggest when a [`GithubMirror`] turns the request down.
#[must_use]
pub fn mirror_status_help(status: u16) -> String {
    match status {
        401 | 403 => "The GitHub release mirror in tools.github.mirror refused the request. Check the credential configured for its URL.".to_string(),
        _ => "The GitHub release mirror in tools.github.mirror could not answer the request.".to_string(),
    }
}

/// What to suggest when the request is turned down. A credential gives the
/// same status another cause, so the advice follows which request was made.
#[must_use]
pub fn status_help(status: u16, authenticated: bool, reset: Option<Timestamp>) -> String {
    let limit = reset
        .map(|reset| format!(" The rate limit of this address resets at {reset}."))
        .unwrap_or_default();
    match (status, authenticated) {
        (404, _) => "The repository has no such file or release.".to_string(),
        (401, _) => {
            "GitHub rejected the credential in GH_TOKEN or GITHUB_TOKEN. Check that it is valid and unexpired, or unset it to ask anonymously.".to_string()
        }
        (_, true) => {
            format!("GitHub refused the authenticated request. The token may lack access, or its rate limit may be spent.{limit}")
        }
        (_, false) => {
            format!("GitHub rate-limits anonymous requests to 60 an hour for one address.{limit} Set GH_TOKEN or GITHUB_TOKEN to authenticate.")
        }
    }
}

#[cfg(test)]
mod tests;
