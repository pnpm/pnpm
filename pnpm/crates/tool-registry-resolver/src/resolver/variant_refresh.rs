//! Which locked tools get their downloads resolved again.

use std::{
    collections::BTreeSet,
    sync::Arc,
};

use pnpm_tool_protocol::ToolSource;

use crate::spec::ToolSpec;

#[derive(Default, Clone)]
pub(super) struct VariantRefresh {
    /// Every tool, after lockfile coverage changes.
    pub(super) every_tool: bool,
    /// The `gh-release:` tools of these repositories, which were locked with
    /// another `ghReleaseTools` entry than the resolver reads.
    pub(super) release_tools: Arc<BTreeSet<String>>,
}

impl VariantRefresh {
    pub(super) fn covers(&self, spec: &ToolSpec<'_>) -> bool {
        self.every_tool
            || (spec.source == ToolSource::GitHubRelease && self.release_tools.contains(spec.name))
    }
}
