//! Error mapping for GitHub API requests in the aqua tool resolver.

use std::sync::Arc;

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_github_releases::{
    GithubApiError,
    mirror_status_help,
    status_help,
};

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

impl From<GithubApiError> for ReleaseError {
    fn from(error: GithubApiError) -> Self {
        match error {
            GithubApiError::Network { url, error } => Self::Network { url, error },
            GithubApiError::StatusNotOk {
                url,
                status,
                authenticated,
                rate_limit_reset,
                from_mirror,
            } => {
                let help = if status == 404 {
                    "The aqua registry or the repository has no such file or release.".to_string()
                } else if from_mirror {
                    mirror_status_help(status)
                } else {
                    status_help(status, authenticated, rate_limit_reset)
                };
                Self::StatusNotOk { url, status, help }
            }
            GithubApiError::Parse { url, error } => Self::Parse { url, error },
        }
    }
}

#[cfg(test)]
mod tests;
