use super::{
    Add,
    AddError,
    AddOptions,
    AddOwned,
    AddResolution,
    begin,
    install::{
        AddSeed,
        add_install,
        selected_add_seed,
        single_add_seed,
    },
    manifest::{
        merge_catalogs,
        prepare_selected_manifests,
        prepare_single_manifest,
        read_catalog_ctx,
    },
};
use crate::{
    InstallPreviewDiff,
    SelectedProjects,
    selected_project_indices,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_package_manifest::DependencyGroup;
use pnpm_reporter::Reporter;
use pnpm_resolving_npm_resolver::InMemoryPackageMetaCache;

#[derive(Default)]
pub struct AddPreview {
    pub install: InstallPreviewDiff,
    pub catalogs: Catalogs,
    pub removed_catalog_entries: Vec<(String, String)>,
}

impl<DependencyGroupList> Add<'_, DependencyGroupList>
where
    DependencyGroupList: IntoIterator<Item = DependencyGroup>,
{
    /// Apply the requested edits to the in-memory manifests and resolve their lockfile.
    pub async fn preview<Reporter: self::Reporter + 'static>(
        self,
        mut selected: Option<SelectedProjects<'_>>,
        prior_catalogs: Catalogs,
    ) -> Result<AddPreview, AddError> {
        let (add, owned, manifest) = self.split();
        begin::<Reporter>(add, &owned);
        let mut result = AddPreview { catalogs: prior_catalogs, ..Default::default() };
        let Some((seed, workspace_dir)) =
            result.prepare::<Reporter>(add, &owned, manifest, selected.as_mut()).await?
        else {
            return Ok(result);
        };
        result.removed_catalog_entries = catalog_removals(
            add.config,
            &workspace_dir,
            &result.catalogs,
            manifest,
            selected.as_ref(),
        )?;
        let (install, tools) = add_install(add, owned, manifest, seed);
        result.install = Box::pin(install.preview_with_tool_resolver::<Reporter>(
            selected.as_ref().map(SelectedProjects::selection),
            tools,
        ))
        .await
        .map_err(AddError::Install)?;
        Ok(result)
    }
}

impl AddPreview {
    async fn prepare<Reporter: self::Reporter>(
        &mut self,
        add: AddOptions<'_>,
        owned: &AddOwned,
        manifest: &mut pnpm_package_manifest::PackageManifest,
        selected: Option<&mut SelectedProjects<'_>>,
    ) -> Result<Option<(AddSeed, std::path::PathBuf)>, AddError> {
        let resolution = AddResolution {
            preview_store: Some(
                crate::preview_store::PreviewStore::new().map_err(AddError::PreviewStore)?,
            ),
            ..AddResolution::with_cache(add.config, InMemoryPackageMetaCache::for_preview())
        };
        let seed = if let Some(selected) = selected {
            let indices = selected_project_indices(
                selected.projects,
                selected.ordered_dirs,
                selected.selected_dirs,
            );
            if indices.is_empty() {
                return Ok(None);
            }
            let prepared = prepare_selected_manifests::<Reporter>(
                selected.projects,
                &indices,
                add,
                owned,
                resolution,
            )
            .await?;
            self.catalogs = prepared.updated_catalogs.clone();
            selected_add_seed(add, owned, manifest, (selected.projects, &indices), prepared)
        } else {
            let mut context = read_catalog_ctx(manifest, add.config)?;
            merge_catalogs(&mut context.catalogs, &self.catalogs);
            let mut prepared =
                prepare_single_manifest::<Reporter>(add, owned, manifest, resolution, context)
                    .await?;
            merge_catalogs(&mut self.catalogs, &prepared.prepared.updated_catalogs);
            prepared.prepared.updated_catalogs.clone_from(&self.catalogs);
            single_add_seed(add, owned, manifest, prepared)
        };
        Ok(Some(seed))
    }
}

fn catalog_removals(
    config: &pnpm_config::Config,
    workspace_dir: &std::path::Path,
    catalogs: &Catalogs,
    manifest: &pnpm_package_manifest::PackageManifest,
    selected: Option<&SelectedProjects<'_>>,
) -> Result<Vec<(String, String)>, AddError> {
    if !config.catalog_prune {
        return Ok(Vec::new());
    }
    let projects;
    let all_projects = if let Some(selected) = selected {
        selected.projects
            .iter()
            .map(|project| &project.manifest)
            .collect()
    } else {
        projects = crate::catalog_cleanup::load_cleanup_projects(
            workspace_dir,
            config.managed_directories(),
        )
        .map_err(AddError::WriteWorkspaceManifest)?;
        crate::catalog_cleanup::manifest_refs_with_current(&projects, manifest)
    };
    pnpm_workspace_manifest_writer::preview_catalog_removals(
        workspace_dir,
        &pnpm_workspace_manifest_writer::UpdateWorkspaceManifestOptions {
            updated_catalogs: Some(catalogs),
            catalog_prune: true,
            catalog_references: pnpm_workspace_manifest_writer::CatalogReferenceSources {
                all_projects: &all_projects,
                kept_catalogs: None,
            },
            ..Default::default()
        },
    )
    .map_err(crate::catalog_cleanup::WriteWorkspaceCatalogsError::Write)
    .map_err(AddError::WriteWorkspaceManifest)
}
