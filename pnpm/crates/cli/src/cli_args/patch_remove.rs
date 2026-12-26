#[cfg(target_family = "wasm")]
use crate::dialoguer_wasm::MultiSelect;
use crate::{
    cli_args::patch_state::{
        StateFileError,
        clean_patch_state_and_edit_dirs,
        read_all_edit_dir_states,
    },
    state::State,
};
use clap::Args;
use derive_more::{
    Display,
    Error,
};
#[cfg(not(target_family = "wasm"))]
use dialoguer::MultiSelect;
use indexmap::IndexMap;
use miette::Diagnostic;
use pnpm_patching::{
    PatchFileRemoval,
    PatchFileRemovalError,
};
use pnpm_workspace_manifest_writer::UpdateWorkspaceManifestError;
use std::path::Path;

#[derive(Debug, Args)]
pub struct PatchRemoveArgs {
    /// Patches to remove.
    #[clap(value_name = "pkg")]
    pub patches: Vec<String>,
}

#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub(crate) enum PatchRemoveError {
    #[display("There are no patches that need to be removed")]
    #[diagnostic(code(ERR_PNPM_NO_PATCHES_TO_REMOVE))]
    NoPatchesToRemove,

    #[display("Canceled")]
    #[diagnostic(code(ERR_PNPM_PATCH_REMOVE_CANCELED))]
    Canceled,

    #[display("Patch \"{patch}\" not found in patched dependencies")]
    #[diagnostic(code(ERR_PNPM_PATCH_NOT_FOUND))]
    PatchNotFound { patch: String },

    #[diagnostic(transparent)]
    RemovePatchFiles(#[error(source)] PatchFileRemovalError),

    #[diagnostic(transparent)]
    StateFile(#[error(source)] StateFileError),

    #[diagnostic(transparent)]
    UpdateWorkspaceManifest(#[error(source)] UpdateWorkspaceManifestError),
}

impl PatchRemoveArgs {
    /// Remove the patches and return the `patchedDependencies` now
    /// recorded in the workspace, for the install that follows to run with.
    pub(crate) fn run(
        self,
        dir: &Path,
        state: &State,
    ) -> Result<IndexMap<String, String>, PatchRemoveError> {
        let mut patched_dependencies =
            state.config.patched_dependencies.clone().unwrap_or_default();
        let patches_to_remove =
            patches_to_remove(self.patches, &patched_dependencies, &DialoguerPatchRemovePrompt)?;
        validate_patches_exist(&patches_to_remove, &patched_dependencies)?;

        let lockfile_dir = state.config.workspace_dir.clone().unwrap_or_else(|| dir.to_path_buf());
        let declared =
            pnpm_workspace_manifest_writer::removable_patched_dependencies(&lockfile_dir)
                .map_err(PatchRemoveError::UpdateWorkspaceManifest)?;
        let patch_files = PatchFileRemoval::plan(
            &lockfile_dir,
            state.config.patches_dir_or_default(),
            &patched_dependencies,
            &patches_to_remove,
        )
        .map_err(PatchRemoveError::RemovePatchFiles)?
        .keeping(pnpm_package_manager::retained_patch_declarations(declared, &patches_to_remove));

        read_all_edit_dir_states(&state.config.modules_dir).map_err(PatchRemoveError::StateFile)?;

        for patch in &patches_to_remove {
            patched_dependencies.shift_remove(patch);
        }
        pnpm_workspace_manifest_writer::remove_patched_dependencies(
            &lockfile_dir,
            &patches_to_remove,
        )
        .map_err(PatchRemoveError::UpdateWorkspaceManifest)?;
        let unlink_result = patch_files.run().map_err(PatchRemoveError::RemovePatchFiles);
        let state_result =
            clean_patch_state_and_edit_dirs(&state.config.modules_dir, &patches_to_remove)
                .map_err(PatchRemoveError::StateFile);
        unlink_result?;
        state_result?;

        Ok(patched_dependencies)
    }
}

fn validate_patches_exist(
    patches: &[String],
    patched_dependencies: &IndexMap<String, String>,
) -> Result<(), PatchRemoveError> {
    for patch in patches {
        if !patched_dependencies.contains_key(patch) {
            return Err(PatchRemoveError::PatchNotFound { patch: patch.clone() });
        }
    }
    Ok(())
}

fn patches_to_remove(
    patches: Vec<String>,
    patched_dependencies: &IndexMap<String, String>,
    prompt: &impl PatchRemovePrompt,
) -> Result<Vec<String>, PatchRemoveError> {
    if !patches.is_empty() {
        return Ok(patches);
    }
    if patched_dependencies.is_empty() {
        return Err(PatchRemoveError::NoPatchesToRemove);
    }
    let all_patches: Vec<String> = patched_dependencies
        .keys()
        .cloned()
        .collect();
    prompt
        .select_patches(&all_patches)
        .and_then(|selected| {
            if selected.is_empty() {
                Err(PatchRemoveError::NoPatchesToRemove)
            } else {
                Ok(selected)
            }
        })
}

trait PatchRemovePrompt {
    fn select_patches(&self, patches: &[String]) -> Result<Vec<String>, PatchRemoveError>;
}

struct DialoguerPatchRemovePrompt;

impl PatchRemovePrompt for DialoguerPatchRemovePrompt {
    fn select_patches(&self, patches: &[String]) -> Result<Vec<String>, PatchRemoveError> {
        select_patches_from_indices(patches, dialoguer_select_patch_indices)
    }
}

fn dialoguer_select_patch_indices(patches: &[String]) -> Result<Vec<usize>, PatchRemoveError> {
    MultiSelect::new()
        .with_prompt("Select the patch to be removed")
        .items(patches)
        .interact()
        .map_err(|_| PatchRemoveError::Canceled)
}

fn select_patches_from_indices(
    patches: &[String],
    select_indices: impl FnOnce(&[String]) -> Result<Vec<usize>, PatchRemoveError>,
) -> Result<Vec<String>, PatchRemoveError> {
    select_indices(patches)
        .map(|selected_indices| patches_from_selected_indices(patches, selected_indices))
}

fn patches_from_selected_indices(patches: &[String], selected_indices: Vec<usize>) -> Vec<String> {
    selected_indices
        .into_iter()
        .map(|index| patches[index].clone())
        .collect()
}

#[cfg(test)]
mod tests;
