use super::{
    DependencyGroup,
    InstallError,
    InstallScope,
    Lockfile,
    RunExecution,
};
use crate::{
    OverriddenDependencyMatcher,
    VersionsOverrider,
};
use indexmap::IndexMap;
use pnpm_config_parse_overrides::{
    create_overrides_map_from_parsed,
    parse_overrides_iter,
};
use pnpm_lockfile::ProjectSnapshot;

impl RunExecution<'_> {
    pub(super) fn prepare_missing_importers(
        &self,
        scope: &mut InstallScope<'_>,
        wanted: Option<&Lockfile>,
    ) -> Result<(), InstallError> {
        self.retain_missing_mutation_importers(scope, wanted);
        if scope.importers.requested_importer_ids.is_none() {
            return Ok(());
        }
        let Some(wanted) = wanted else { return Ok(()) };
        let Some(previous) = wanted.overrides.as_ref() else { return Ok(()) };
        let current = self.install.context.config.overrides.as_ref();
        if previous
            .iter()
            .all(|(key, value)| current.and_then(|map| map.get(key)) == Some(value))
        {
            return Ok(());
        }
        let mut missing = pnpm_deps_restorer::missing_project_importers(
            wanted,
            &scope.importers.real_importer_ids,
        )
        .peekable();
        if missing.peek().is_none() {
            return Ok(());
        }
        self.validate_missing_importer_overrides(missing, previous, current)
    }

    fn validate_missing_importer_overrides<'a>(
        &self,
        missing: impl Iterator<Item = (&'a String, &'a ProjectSnapshot)>,
        previous: &IndexMap<String, String>,
        current: Option<&IndexMap<String, String>>,
    ) -> Result<(), InstallError> {
        let (old_rules, new_rules) = self.changed_override_rules(previous, current)?;
        let new = new_rules.dependency_matcher(&serde_json::Value::Null);
        for (id, importer) in missing {
            if let Some(dependency) = unrecoverable_dependency(
                importer,
                (&old_rules, &new),
                &self.workspace.dirs.workspace_root.join(id),
            ) {
                return Err(InstallError::MissingProjectOverride {
                    project: id.clone(),
                    dependency,
                });
            }
        }
        Ok(())
    }

    fn changed_override_rules(
        &self,
        previous: &IndexMap<String, String>,
        current: Option<&IndexMap<String, String>>,
    ) -> Result<(VersionsOverrider, VersionsOverrider), InstallError> {
        let current = parse_overrides_iter(current.into_iter().flatten(), &self.workspace.catalogs)
            .map_err(InstallError::InvalidOverrides)?;
        let effective = create_overrides_map_from_parsed(&current);
        let changed = previous
            .iter()
            .filter(|(key, value)| effective.get(*key) != Some(*value));
        let parsed = parse_overrides_iter(changed, &self.workspace.catalogs)
            .map_err(InstallError::InvalidOverrides)?;
        let root = self.install.context.config.root_project_manifest_dir(
            &self.workspace.dirs.workspace_root,
        );
        let old_rules = VersionsOverrider::new(&parsed, root);
        let new_rules =
            VersionsOverrider::new(&current, root).with_catalogs(&self.workspace.catalogs);
        Ok((old_rules, new_rules))
    }
}

fn unrecoverable_dependency(
    importer: &ProjectSnapshot,
    (removed, new): (&VersionsOverrider, &OverriddenDependencyMatcher<'_>),
    project_dir: &std::path::Path,
) -> Option<String> {
    for group in [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional] {
        let mut dependencies = importer
            .get_map_by_group(group)
            .into_iter()
            .flatten();
        if let Some(name) = dependencies.find_map(|(alias, dep)| {
            let name = alias.to_string();
            (removed.could_have_written(group, &name, &dep.specifier, project_dir)
                && new
                    .governing_override(group, &name, &dep.specifier)
                    .is_none_or(|rule| rule.target_pkg.bare_specifier.is_some()))
            .then_some(name)
        }) {
            return Some(name);
        }
    }
    None
}
