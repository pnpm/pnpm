//! The direct dependencies of an importer that are tools.

use super::ProjectSnapshot;
use crate::{
    PkgName,
    ResolvedDependencySpec,
};
use pnpm_package_manifest::DependencyGroup;

impl ProjectSnapshot {
    /// The direct dependencies that are tools: every runtime, and the
    /// entries of `devDependencies` that [`Self::dependencies_meta`] marks
    /// `tool` or that are `crate:`, `aqua:`, or `gh-release:` tools. An
    /// install links only a tool's commands into the project.
    pub fn tools(&self) -> impl Iterator<Item = (&PkgName, &ResolvedDependencySpec)> {
        [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional]
            .into_iter()
            .flat_map(move |group| {
                self.get_map_by_group(group)
                    .into_iter()
                    .flatten()
                    .filter(move |(alias, spec)| self.is_tool(group, alias, spec))
            })
    }

    /// Whether `alias`, the entry `spec` of this importer's `group`, is one
    /// of [`Self::tools`].
    #[must_use]
    pub fn is_tool(
        &self,
        group: DependencyGroup,
        alias: &PkgName,
        spec: &ResolvedDependencySpec,
    ) -> bool {
        // A tool is a package snapshot. A `link:` dependency has none.
        if matches!(spec.version, crate::ImporterDepVersion::Link(_)) {
            return false;
        }
        let prefix = spec.version.ver_peer().map(crate::PkgVerPeer::prefix);
        if prefix == Some(crate::Prefix::Runtime) {
            return true;
        }
        group == DependencyGroup::Dev
            && (prefix.is_some_and(crate::Prefix::is_project_tool) || self.marks_tool(alias))
    }

    /// Whether [`Self::dependencies_meta`] marks `alias` as a tool.
    #[must_use]
    pub fn marks_tool(&self, alias: &PkgName) -> bool {
        self.dependencies_meta
            .as_ref()
            .and_then(|meta| meta.get(alias.to_string()))
            .and_then(|entry| entry.get("tool"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests;
