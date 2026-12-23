//! Stand-in manifests for the projects a filtered install cannot read, such as
//! projects a sparse checkout leaves off disk.

use super::super::InstallError;
use pnpm_lockfile::ProjectSnapshot;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use serde_json::{
    Map,
    Value,
};

impl super::MaterializationInputs<'_, '_> {
    /// Resolve missing projects alongside projects on disk so their dependencies
    /// participate in peer resolution and determine the lockfile's optional flags.
    pub(super) fn missing_project_manifests(
        &self,
    ) -> Result<Vec<(String, PackageManifest)>, InstallError> {
        let (Some(_), Some(lockfile)) =
            (self.workspace.importers.requested_ids, self.lockfiles.merge_wanted)
        else {
            return Ok(Vec::new());
        };
        let mut missing = pnpm_deps_restorer::missing_project_importers(
            lockfile,
            self.workspace.importers.real_ids,
        )
        .peekable();
        if missing.peek().is_none() {
            return Ok(Vec::new());
        }
        let root = self.workspace.workspace_root;
        let overrides = crate::overrides_dependency_rewriter(
            self.install.context.config,
            self.workspace.catalogs,
            root,
        )
        .map_err(InstallError::InvalidOverrides)?;
        let matcher = overrides
            .as_ref()
            .map(|rules| rules.dependency_matcher(&Value::Null));
        Ok(missing
            .map(|(id, importer)| {
                let manifest = PackageManifest::from_value(
                    root.join(id).join("package.json"),
                    Value::Object(declared_dependencies(importer, matcher.as_ref())),
                );
                (id.clone(), manifest)
            })
            .collect())
    }
}

/// A local target can be relative to a missing directory. Include the edge
/// only when the resolver can follow an override to a non-local target.
fn declared_dependencies(
    importer: &ProjectSnapshot,
    matcher: Option<&crate::OverriddenDependencyMatcher<'_>>,
) -> Map<String, Value> {
    [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional]
        .into_iter()
        .filter_map(|group| {
            let specifiers: Map<String, Value> = importer
                .get_map_by_group(group)?
                .iter()
                .filter(|(alias, dependency)| {
                    !dependency.version.is_local_to_importer()
                        || matcher.is_some_and(|matcher| {
                            matcher.replaces_local_dependency(
                                group,
                                &alias.to_string(),
                                &dependency.specifier,
                            )
                        })
                })
                .map(|(alias, dependency)| {
                    (alias.to_string(), Value::String(dependency.specifier.clone()))
                })
                .collect();
            let field: &'static str = group.into();
            (!specifiers.is_empty()).then(|| (field.to_string(), Value::Object(specifiers)))
        })
        .collect()
}
