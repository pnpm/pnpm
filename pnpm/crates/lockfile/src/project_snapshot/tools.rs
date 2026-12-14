//! The direct dependencies of an importer that are tools.

use super::ProjectSnapshot;
use crate::{
    PkgName,
    ResolvedDependencySpec,
};
use pnpm_package_manifest::DependencyGroup;

impl ProjectSnapshot {
    /// The entries of `devDependencies` that are tools: those
    /// [`Self::dependencies_meta`] marks `tool`, and every `crate:`,
    /// `aqua:`, or `gh-release:` tool. An install links only a tool's
    /// commands into the project.
    pub fn tools(&self) -> impl Iterator<Item = (&PkgName, &ResolvedDependencySpec)> {
        self.dependencies_by_groups([DependencyGroup::Dev])
            .filter(|(alias, spec)| self.is_tool(DependencyGroup::Dev, alias, spec))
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
        if group != DependencyGroup::Dev {
            return false;
        }
        let by_protocol = spec.version
            .ver_peer()
            .map(crate::PkgVerPeer::prefix)
            .is_some_and(crate::Prefix::is_project_tool);
        by_protocol || self.marks_tool(alias)
    }

    fn marks_tool(&self, alias: &PkgName) -> bool {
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
