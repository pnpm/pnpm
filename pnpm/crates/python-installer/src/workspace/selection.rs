use super::{
    super::manifest::Manifest,
    Workspace,
};
use miette::{
    Result,
    bail,
};
use pep508_rs::{
    ExtraName,
    PackageName,
    Requirement,
};
use pnpm_python_resolver::parse_requirement;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

impl Workspace {
    pub(crate) fn resolution_manifest(
        &self,
        root: &Path,
        manifest: &Arc<Manifest>,
    ) -> Arc<Manifest> {
        Arc::clone(self.inherited.get(root).map_or(manifest, |(_, manifest)| manifest))
    }

    pub(super) fn member_distributions(
        &self,
        manifest: &Manifest,
    ) -> Result<BTreeMap<PackageName, BTreeSet<ExtraName>>> {
        let Some(selection) = &self.selection else { return unselected_distributions(manifest) };
        let requirements =
            manifest.requirements(selection.config, crate::manifest::DependencySelection::ALL)?;
        Ok(selection.applicable_distributions(requirements, &[]))
    }

    pub(super) fn dependency_distributions(
        &self,
        manifest: &Manifest,
        extras: &BTreeSet<ExtraName>,
    ) -> Result<BTreeMap<PackageName, BTreeSet<ExtraName>>> {
        let Some(selection) = &self.selection else { return unselected_distributions(manifest) };
        let requirements = manifest
            .distribution_requirements()?
            .iter()
            .map(|requirement| parse_requirement(requirement))
            .collect::<Result<Vec<_>>>()?;
        let extras = extras
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        Ok(selection.applicable_distributions(requirements, &extras))
    }
}

fn unselected_distributions(
    manifest: &Manifest,
) -> Result<BTreeMap<PackageName, BTreeSet<ExtraName>>> {
    Ok(manifest
        .declared_distributions()?
        .into_iter()
        .map(|name| (name, BTreeSet::new()))
        .collect())
}

impl super::Selection {
    fn applicable_distributions(
        &self,
        requirements: Vec<Requirement>,
        extras: &[ExtraName],
    ) -> BTreeMap<PackageName, BTreeSet<ExtraName>> {
        let mut names = BTreeMap::<PackageName, BTreeSet<ExtraName>>::new();
        for requirement in requirements {
            if self.environments
                .iter()
                .any(|environment| requirement.marker.evaluate(environment, extras))
            {
                names
                    .entry(requirement.name)
                    .or_default()
                    .extend(requirement.extras);
            }
        }
        names
    }
}

pub(super) struct Target {
    pub(super) root: PathBuf,
    pub(super) editable: bool,
    pub(super) extras: BTreeSet<ExtraName>,
}

impl Target {
    pub(super) fn merge(&mut self, target: &Self, name: &PackageName, root: &Path) -> Result<bool> {
        if self.root != target.root {
            bail!(
                "two Python sources reachable from {} give `{name}`: {} and {}",
                root.display(),
                self.root.display(),
                target.root.display(),
            );
        }
        if self.editable != target.editable {
            bail!(
                "two Python sources reachable from {} install `{name}` from {} differently: one editable, one not",
                root.display(),
                target.root.display(),
            );
        }
        let changed = !target.extras.is_subset(&self.extras);
        self.extras.extend(target.extras.iter().cloned());
        Ok(changed)
    }
}
