//! Where a resolver reads releases from: GitHub, or a mirror of it.

use pnpm_github_releases::{
    GithubApi,
    GithubMirror,
};

use super::{
    REGISTRY_REPOSITORY,
    ToolRegistryResolver,
    hashing,
};

#[derive(Clone)]
pub(super) struct GithubSource {
    pub(super) api: GithubApi,
    /// Release downloads are read from here instead of github.com.
    pub(super) mirror: Option<GithubMirror>,
}

impl ToolRegistryResolver {
    pub(super) fn downloader(&self) -> hashing::Downloader<'_> {
        hashing::Downloader { client: &self.http_client, mirror: self.github.mirror.as_ref() }
    }

    /// Read releases, the registry, and release downloads from `mirror`,
    /// when there is one. The lockfile still records each download's
    /// github.com URL.
    #[must_use]
    pub fn with_github_mirror(mut self, mirror: Option<GithubMirror>) -> Self {
        let Some(mirror) = mirror else { return self };
        self.github.api = mirror.api();
        self.entry_sources.registry_url = mirror.raw_url(REGISTRY_REPOSITORY);
        self.github.mirror = Some(mirror);
        self
    }
}
