//! A mirror of GitHub's releases, as `tools.github.mirror` names one.

use std::borrow::Cow;

use pnpm_network::{
    AuthHeaders,
    strip_insecure_url_credentials,
};

use crate::{
    GITHUB_DOWNLOAD_URL,
    GithubApi,
    ReleaseDownload,
};

/// A server that serves GitHub's release layout below one base URL, such as
/// a pnpr `files` registry with `api: github`:
///
/// - `<base>/<owner>/<repository>/releases/download/<tag>/<name>`: a release file.
/// - `<base>/<owner>/<repository>/raw/<ref>/<path>`: a repository file.
/// - `<base>/-/api/...`: the release reads of [`GithubApi`].
///
/// Requests to it carry the credential the configuration has for its URL.
/// Userinfo in `base` is kept only for TLS and loopback, as for a registry.
#[derive(Debug, Clone)]
pub struct GithubMirror {
    base: String,
    auth: AuthHeaders,
}

impl GithubMirror {
    #[must_use]
    pub fn new(mut base: String, auth: AuthHeaders) -> Self {
        strip_insecure_url_credentials(&mut base);
        Self { base: base.trim_end_matches('/').to_string(), auth }
    }

    /// The mirror's API.
    #[must_use]
    pub fn api(&self) -> GithubApi {
        GithubApi::with_mirror_auth(&format!("{}/-/api", self.base), self.auth.clone())
    }

    /// Where the mirror serves the files of `repository`, followed by
    /// `/<ref>/<path>`.
    #[must_use]
    pub fn raw_url(&self, repository: &str) -> String {
        format!("{}/{repository}/raw", self.base)
    }

    /// See [`mirrored_download_url`].
    #[must_use]
    pub fn download_url<'url>(&self, url: &'url str) -> Cow<'url, str> {
        mirrored_download_url(Some(&self.base), url)
    }

    /// The `Authorization` header the configuration has for `url`, when
    /// `url` uses TLS or reaches the local machine.
    #[must_use]
    pub fn authorization(&self, url: &str) -> Option<String> {
        self.auth.for_secure_url(url)
    }
}

/// `url` read from the mirror at `base` when it is a release download from
/// github.com. Any other URL, and any URL without a mirror, is returned as
/// it is. Userinfo in `base` is kept only for TLS and loopback.
#[must_use]
pub fn mirrored_download_url<'url>(base: Option<&str>, url: &'url str) -> Cow<'url, str> {
    let path = url
        .strip_prefix(GITHUB_DOWNLOAD_URL)
        .and_then(|path| path.strip_prefix('/'))
        .filter(|path| ReleaseDownload::from_path(path).is_some());
    let (Some(base), Some(path)) = (base, path) else { return Cow::Borrowed(url) };
    let mut mirrored = format!("{}/{path}", base.trim_end_matches('/'));
    strip_insecure_url_credentials(&mut mirrored);
    Cow::Owned(mirrored)
}

#[cfg(test)]
mod tests;
