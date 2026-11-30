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
use pnpm_config_parse_overrides::parse_overrides_iter;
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
            .keys()
            .all(|key| current.is_some_and(|map| map.contains_key(key)))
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
        let parse_rules = |map: Option<&IndexMap<String, String>>| {
            parse_overrides_iter(map.into_iter().flatten(), &self.workspace.catalogs)
                .map(|parsed| VersionsOverrider::new(&parsed, &self.workspace.dirs.workspace_root))
                .map_err(InstallError::InvalidOverrides)
        };
        let old_rules = parse_rules(Some(previous))?;
        let new_rules = parse_rules(current)?;
        let old = old_rules.dependency_matcher(&serde_json::Value::Null);
        let new = new_rules.dependency_matcher(&serde_json::Value::Null);
        for (id, importer) in missing {
            if let Some(dependency) = unrecoverable_dependency(importer, (&old, &new), current) {
                return Err(InstallError::MissingProjectOverride {
                    project: id.clone(),
                    dependency,
                });
            }
        }
        Ok(())
    }
}

/// A stand-in can establish that a name-wide override governed an edge even
/// after the override replaced its declared range.
fn unrecoverable_dependency(
    importer: &ProjectSnapshot,
    (old, new): (&OverriddenDependencyMatcher<'_>, &OverriddenDependencyMatcher<'_>),
    current: Option<&IndexMap<String, String>>,
) -> Option<String> {
    for group in [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional] {
        let mut dependencies = importer
            .get_map_by_group(group)
            .into_iter()
            .flatten();
        if let Some(name) = dependencies.find_map(|(alias, dep)| {
            let name = alias.to_string();
            let rule = old.governing_override(group, &name, &dep.specifier)?;
            let removed = rule.target_pkg.bare_specifier.is_none()
                && !current.is_some_and(|map| map.contains_key(&rule.selector));
            (removed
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
