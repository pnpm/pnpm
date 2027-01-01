use super::{
    Add,
    AddError,
    AddResolution,
    begin,
    install::{
        add_install,
        selected_add_seed,
        single_add_seed,
    },
    manifest::{
        prepare_selected_manifests,
        prepare_single_manifest,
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

#[derive(Default)]
pub struct AddPreview {
    pub install: InstallPreviewDiff,
    pub catalogs: Catalogs,
}

impl<DependencyGroupList> Add<'_, DependencyGroupList>
where
    DependencyGroupList: IntoIterator<Item = DependencyGroup>,
{
    /// Apply the requested edits to the in-memory manifests and resolve their lockfile.
    pub async fn preview<Reporter: self::Reporter + 'static>(
        self,
        mut selected: Option<SelectedProjects<'_>>,
    ) -> Result<AddPreview, AddError> {
        let (add, owned, manifest) = self.split();
        begin::<Reporter>(add, &owned);
        let resolution = AddResolution { dry_run: true, ..AddResolution::new(add.config) };
        let (seed, catalogs) = if let Some(selected) = &mut selected {
            let indices = selected_project_indices(
                selected.projects,
                selected.ordered_dirs,
                selected.selected_dirs,
            );
            if indices.is_empty() {
                return Ok(AddPreview::default());
            }
            let prepared = prepare_selected_manifests::<Reporter>(
                selected.projects,
                &indices,
                add,
                &owned,
                resolution,
            )
            .await?;
            let catalogs = prepared.updated_catalogs.clone();
            let (seed, _) =
                selected_add_seed(add, &owned, manifest, (selected.projects, &indices), prepared);
            (seed, catalogs)
        } else {
            let prepared =
                prepare_single_manifest::<Reporter>(add, &owned, manifest, resolution).await?;
            let catalogs = prepared.prepared.updated_catalogs.clone();
            let (seed, _) = single_add_seed(add, &owned, manifest, prepared);
            (seed, catalogs)
        };
        let (install, tools) = add_install(add, owned, manifest, seed);
        let install = Box::pin(install.preview_with_tool_resolver::<Reporter>(
            selected.as_ref().map(SelectedProjects::selection),
            tools,
        ))
        .await
        .map_err(AddError::Install)?;
        Ok(AddPreview { install, catalogs })
    }
}
