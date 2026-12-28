use super::{
    AddError,
    catalog_reference::{
        CatalogPlan,
        CatalogReference,
        validate_catalog_references,
    },
    manifest::merge_catalogs,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use std::{
    collections::BTreeSet,
    path::PathBuf,
};

/// What [`super::manifest::prepare_manifest`] decided beyond the manifest it rewrote.
pub(super) struct PreparedManifest {
    pub(super) updated_catalogs: Catalogs,
    pub(super) picked_versions: Vec<PickedVersion>,
    pub(super) requested_aliases: BTreeSet<String>,
    pub(super) catalog_references: Vec<CatalogReference>,
}
/// The version an explicit registry specifier for `alias` resolved to, and
/// the specifier the manifest saves for it.
pub(super) struct PickedVersion {
    pub(super) alias: String,
    /// The registry name the version belongs to.
    pub(super) name: String,
    pub(super) version: String,
    pub(super) specifier: String,
}
impl PreparedManifest {
    /// An exact saved specifier already names the picked version, so it needs
    /// no seed.
    pub(super) fn collect(
        dependencies: impl IntoIterator<Item = super::specifier::ResolvedAddedDependency>,
        catalog_references: Vec<CatalogReference>,
    ) -> Self {
        let mut updated_catalogs = Catalogs::new();
        let mut picked_versions = Vec::new();
        let mut requested_aliases = BTreeSet::new();
        for dependency in dependencies {
            requested_aliases.insert(dependency.package_name.clone());
            merge_catalogs(&mut updated_catalogs, &dependency.updated_catalogs);
            if let Some(picked) = dependency.picked
                && dependency.manifest_specifier != picked.version
            {
                picked_versions.push(PickedVersion {
                    alias: dependency.package_name,
                    name: picked.name,
                    version: picked.version,
                    specifier: dependency.manifest_specifier,
                });
            }
        }
        Self { updated_catalogs, picked_versions, requested_aliases, catalog_references }
    }
}
pub(super) struct SelectedAddPreparation {
    pub(super) catalogs: Catalogs,
    pub(super) updated_catalogs: Catalogs,
    /// One list per selected project, in selection order.
    pub(super) picked_versions: Vec<Vec<PickedVersion>>,
    pub(super) requested_aliases: Vec<BTreeSet<String>>,
    catalog_references: Vec<Vec<CatalogReference>>,
    pub(super) workspace_dir: PathBuf,
    pub(super) tool_resolver: Option<crate::SharedToolResolver>,
}
impl SelectedAddPreparation {
    pub(super) fn new(catalogs: Catalogs, workspace_dir: PathBuf) -> Self {
        Self {
            catalogs,
            updated_catalogs: Catalogs::new(),
            picked_versions: Vec::new(),
            requested_aliases: Vec::new(),
            catalog_references: Vec::new(),
            workspace_dir,
            tool_resolver: None,
        }
    }

    /// Record what the add decided for the next selected project.
    pub(super) fn push(&mut self, prepared: PreparedManifest) {
        merge_catalogs(&mut self.catalogs, &prepared.updated_catalogs);
        merge_catalogs(&mut self.updated_catalogs, &prepared.updated_catalogs);
        self.picked_versions.push(prepared.picked_versions);
        self.requested_aliases.push(prepared.requested_aliases);
        self.catalog_references.push(prepared.catalog_references);
    }

    /// The catalogs the install has to read, when the add edits them.
    pub(super) fn catalogs_override(&self) -> Option<Catalogs> {
        (!self.updated_catalogs.is_empty()).then(|| self.catalogs.clone())
    }

    pub(super) fn validate_catalog_references(
        &self,
        projects: &[pnpm_workspace::Project],
        selected_indices: &[usize],
        config: &Config,
    ) -> Result<(), AddError> {
        let has_edits = !self.updated_catalogs.is_empty();
        let plan = CatalogPlan { config, catalogs: &self.catalogs, has_edits };
        for (&index, references) in selected_indices.iter().zip(&self.catalog_references) {
            validate_catalog_references(&projects[index].manifest, references, plan)?;
        }
        Ok(())
    }
}
