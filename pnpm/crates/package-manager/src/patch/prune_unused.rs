use derive_more::{
    Display,
    Error,
};
use indexmap::IndexMap;
use miette::Diagnostic;
use pnpm_config::Config;
use pnpm_patching::{
    PatchFileRemoval,
    PatchFileRemovalError,
};
use pnpm_reporter::Reporter;
use pnpm_workspace_manifest_writer::{
    UpdateWorkspaceManifestError,
    removable_patched_dependencies,
    remove_patched_dependencies,
};
use std::path::PathBuf;

#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum PruneUnusedPatchesError {
    #[diagnostic(transparent)]
    UpdateWorkspaceManifest(#[error(source)] UpdateWorkspaceManifestError),

    #[diagnostic(transparent)]
    RemovePatchFiles(#[error(source)] PatchFileRemovalError),
}

/// The `patchedDependencies` entries that `unused: prune` removes, with their
/// patch files.
///
/// Planned once the resolution knows which patches are unused, and run only
/// after the lockfile that omits them is saved, so a failed install keeps the
/// patches its lockfile still names.
#[derive(Debug)]
pub(crate) struct UnusedPatchPrune {
    workspace_dir: PathBuf,
    patches: Vec<String>,
    files: PatchFileRemoval,
}

impl UnusedPatchPrune {
    /// Narrow `unused` to the entries a workspace file declares and check
    /// that their patch files can be deleted. `None` when none is left.
    ///
    /// An entry a config dependency or a hook supplies has no declaration to
    /// remove, so it stays configured. So does a declared entry that a hook
    /// points at another patch file, which the declaration does not name.
    pub(crate) fn plan(
        config: &Config,
        unused: Vec<String>,
    ) -> Result<Option<Self>, PruneUnusedPatchesError> {
        let (false, Some(workspace_dir), Some(patched_dependencies)) =
            (unused.is_empty(), &config.workspace_dir, &config.patched_dependencies)
        else {
            return Ok(None);
        };
        let removable = removable_patched_dependencies(workspace_dir)
            .map_err(PruneUnusedPatchesError::UpdateWorkspaceManifest)?;
        let config_dependency_patches = config.config_dependency_patch_keys();
        let patches: Vec<String> = unused
            .into_iter()
            .filter(|key| {
                let configured = patched_dependencies
                    .get(key)
                    .map(|patch_file| pnpm_fs::lexical_normalize(&workspace_dir.join(patch_file)));
                let declared =
                    removable.get(key).map(|patch_file| pnpm_fs::lexical_normalize(patch_file));
                configured.is_some() && configured == declared
            })
            .filter(|key| !config_dependency_patches.contains(key))
            .collect();
        if patches.is_empty() {
            return Ok(None);
        }
        let files = PatchFileRemoval::plan(
            workspace_dir,
            config.patches_dir_or_default(),
            patched_dependencies,
            &patches,
        )
        .map_err(PruneUnusedPatchesError::RemovePatchFiles)?
        .keeping(retained_patch_declarations(removable, &patches));
        Ok(Some(Self { workspace_dir: workspace_dir.clone(), patches, files }))
    }

    pub(crate) fn patches(&self) -> &[String] {
        &self.patches
    }

    pub(crate) fn run<Reporter: self::Reporter>(self) -> Result<(), PruneUnusedPatchesError> {
        remove_patched_dependencies(&self.workspace_dir, &self.patches)
            .map_err(PruneUnusedPatchesError::UpdateWorkspaceManifest)?;
        self.files.run().map_err(PruneUnusedPatchesError::RemovePatchFiles)?;
        Reporter::emit(&pnpm_reporter::LogEvent::Global(pnpm_reporter::GlobalLog {
            level: pnpm_reporter::LogLevel::Info,
            message: format!("Removed the unused patches: {}", self.patches.join(", ")),
        }));
        Ok(())
    }
}

/// The patch files that the declarations other than `removed` name. A hook
/// can configure another file for such an entry, and its declaration stays.
pub fn retained_patch_declarations(
    declared: IndexMap<String, PathBuf>,
    removed: &[String],
) -> impl Iterator<Item = PathBuf> {
    declared
        .into_iter()
        .filter(|(key, _)| !removed.contains(key))
        .map(|(_, patch_file)| patch_file)
}

#[cfg(test)]
mod tests;
