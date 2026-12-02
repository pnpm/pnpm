//! Where the resolver reads a tool's entry from.

use std::{
    collections::BTreeMap,
    sync::Arc,
};

use pnpm_resolving_resolver_base::ReleaseToolEntry;

use crate::entry::Entry;

#[derive(Clone)]
pub(super) struct EntrySources {
    /// The registry's files are at `<url>/<revision>/pkgs/...`.
    pub(super) registry_url: String,
    /// What the `ghReleaseTools` setting says about each repository.
    pub(super) release_tools: Arc<BTreeMap<String, ReleaseToolEntry>>,
}

impl EntrySources {
    /// The address of the registry's entry of the tool `name` at `revision`.
    pub(super) fn registry_file(&self, revision: &str, name: &str) -> String {
        format!("{}/{revision}/pkgs/{name}/registry.yaml", self.registry_url)
    }

    /// The entry of the `gh-release:` tool of `repository`, which no
    /// registry lists.
    pub(super) fn of_repository(&self, repository: &str) -> Entry {
        Entry::for_repository(repository, self.release_tools.get(repository))
    }
}
