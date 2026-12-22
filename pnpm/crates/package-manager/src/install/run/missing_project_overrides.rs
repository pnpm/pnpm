use super::{
    super::InstallError,
    RunExecution,
    workspace::InstallScope,
};
use crate::VersionsOverrider;
use indexmap::IndexMap;
use pnpm_config_parse_overrides::{
    create_overrides_map_from_parsed,
    parse_overrides_iter,
};
use pnpm_lockfile::{
    Lockfile,
    ProjectSnapshot,
};
use pnpm_package_manifest::DependencyGroup;

impl RunExecution<'_> {
    pub(super) fn prepare_missing_importers(
        &self,
        scope: &mut InstallScope<'_>,
        wanted: Option<&Lockfile>,
    ) -> Result<(), InstallError> {
        self.retain_missing_mutation_importers(scope, wanted);
        if scope.importers.requested_importer_ids.is_none()
            || wanted.is_none_or(|lockfile| {
                lockfile.overrides == self.install.context.config.overrides
            })
        {
            return Ok(());
        }
        MissingProjectOverrides {
            config: self.install.context.config,
            catalogs: &self.workspace.catalogs,
            lockfile_dir: &self.workspace.dirs.workspace_root,
        }
        .validated_rules(wanted, &scope.importers.real_importer_ids)
        .map(|_| ())
    }
}

/// Override inputs used to validate lockfile entries without the project's manifest.
pub struct MissingProjectOverrides<'a> {
    pub config: &'a pnpm_config::Config,
    pub catalogs: &'a pnpm_catalogs_types::Catalogs,
    pub lockfile_dir: &'a std::path::Path,
}

impl MissingProjectOverrides<'_> {
    /// Return the current rules after verifying that missing projects can be merged with them.
    pub fn validated_rules(
        &self,
        wanted: Option<&Lockfile>,
        real_importer_ids: &std::collections::HashSet<String>,
    ) -> Result<Option<VersionsOverrider>, InstallError> {
        let Some(wanted) = wanted else { return Ok(None) };
        let mut missing =
            pnpm_deps_restorer::missing_project_importers(wanted, real_importer_ids).peekable();
        let Some(&(first_missing, _)) = missing.peek() else { return Ok(None) };
        let current = parse_overrides_iter(self.config.overrides.iter().flatten(), self.catalogs)
            .map_err(InstallError::InvalidOverrides)?;
        let effective = create_overrides_map_from_parsed(&current);
        let root = self.config.root_project_manifest_dir(self.lockfile_dir);
        let new_rules = VersionsOverrider::new(&current, root).with_catalogs(self.catalogs);
        if !same_rules(wanted.overrides.as_ref(), &effective) {
            let old_rules =
                self.changed_rules(wanted.overrides.as_ref(), &effective, first_missing)?;
            self.validate_importers(missing, &old_rules, &new_rules)?;
        }
        Ok(Some(new_rules))
    }

    fn changed_rules(
        &self,
        previous: Option<&IndexMap<String, String>>,
        effective: &std::collections::HashMap<String, String>,
        first_missing: &str,
    ) -> Result<VersionsOverrider, InstallError> {
        let changed = previous
            .into_iter()
            .flatten()
            .filter(|(key, value)| effective.get(*key) != Some(*value));
        let parsed =
            parse_overrides_iter(changed, self.catalogs).map_err(InstallError::InvalidOverrides)?;
        if let Some(rule) = parsed
            .iter()
            .find(|rule| rule.new_bare_specifier == "-")
        {
            // A deleted declaration leaves no entry to check in the missing project's snapshot.
            return Err(InstallError::MissingProjectOverride {
                project: first_missing.to_owned(),
                dependency: rule.target_pkg.name.clone(),
            });
        }
        Ok(VersionsOverrider::new(
            &parsed,
            self.config.root_project_manifest_dir(self.lockfile_dir),
        ))
    }

    fn validate_importers<'a>(
        &self,
        missing: impl Iterator<Item = (&'a String, &'a ProjectSnapshot)>,
        old: &VersionsOverrider,
        new: &VersionsOverrider,
    ) -> Result<(), InstallError> {
        for (id, importer) in missing {
            if let Some(dependency) =
                unrecoverable_dependency(importer, (old, new), &self.lockfile_dir.join(id))
            {
                return Err(InstallError::MissingProjectOverride {
                    project: id.clone(),
                    dependency,
                });
            }
        }
        Ok(())
    }
}

fn same_rules(
    previous: Option<&IndexMap<String, String>>,
    current: &std::collections::HashMap<String, String>,
) -> bool {
    previous.map_or(0, IndexMap::len) == current.len()
        && previous
            .into_iter()
            .flatten()
            .all(|(key, value)| current.get(key) == Some(value))
}

fn unrecoverable_dependency(
    importer: &ProjectSnapshot,
    (removed, current): (&VersionsOverrider, &VersionsOverrider),
    project_dir: &std::path::Path,
) -> Option<String> {
    for group in [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional] {
        let mut dependencies = importer
            .get_map_by_group(group)
            .into_iter()
            .flatten();
        if let Some(name) = dependencies.find_map(|(alias, dep)| {
            let name = alias.to_string();
            let rewritten = removed.could_have_written(group, &name, &dep.specifier, project_dir);
            current
                .missing_dependency_requires_manifest(
                    group,
                    &name,
                    &dep.specifier,
                    project_dir,
                    rewritten,
                )
                .then_some(name)
        }) {
            return Some(name);
        }
    }
    None
}
