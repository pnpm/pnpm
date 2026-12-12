use crate::{
    State,
    cli_args::patch_state::{
        EditDirState,
        StateFileError,
        read_all_edit_dir_states,
        read_edit_dir_state,
    },
};
use clap::{
    Args,
    ValueHint,
};
use derive_more::{
    Display,
    Error,
};
use indexmap::IndexMap;
use lockfile_update::update_lockfile_snapshots;
use miette::Diagnostic;
use paths::{
    PatchFileWriteContext,
    clean_source_dir,
    cleanup_after_diff,
    normalize_patches_dir_name,
    path_from_forward_slash,
    remove_dir_if_exists,
};
use pnpm_crypto_hash::create_short_hash;
use pnpm_fs::{
    is_subdir,
    lexical_normalize,
};
use pnpm_lockfile::{
    LoadLockfileError,
    Lockfile,
    PackageKey,
    SaveLockfileError,
};
use pnpm_package_manager::{
    PatchCandidate,
    PatchCandidateSet,
    PatchTarget,
    PatchTargetError,
    PkgFilesForDiff,
    WritePackageForPatch,
    WritePackageForPatchError,
    diff_folders,
    patch_candidates_from_lockfile,
    prepare_pkg_files_for_diff,
};
use pnpm_package_manifest::{
    PackageManifest,
    PackageManifestError,
};
use pnpm_reporter::Reporter;
use pnpm_workspace_manifest_writer::UpdateWorkspaceManifestError;
use resolution::{
    format_candidates,
    resolve_patch_dir,
};
use serde_json::Value;
use std::{
    fs,
    io,
    path::{
        Component,
        Path,
        PathBuf,
    },
};

#[derive(Debug, Args)]
pub struct PatchCommitArgs {
    /// Directory created by `pnpm patch` or package name/specifier.
    pub patch_dir: PathBuf,
    /// The generated patch file will be saved to this directory.
    #[clap(long = "patches-dir", value_name = "dir", value_hint = ValueHint::DirPath)]
    pub patches_dir: Option<String>,
}

#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub(crate) enum PatchCommitError {
    #[display("{} is not a valid patch directory", patch_dir.display())]
    #[diagnostic(
        code(ERR_PNPM_INVALID_PATCH_DIR),
        help("A valid patch directory should be created by `pnpm patch`")
    )]
    InvalidPatchDir { patch_dir: PathBuf },

    #[display("Found multiple patch directories for `{query}`:\n{}", format_candidates(candidates))]
    #[diagnostic(
        code(ERR_PNPM_AMBIGUOUS_PATCH_TARGET),
        help("Specify the exact patch directory or version")
    )]
    AmbiguousPatchTarget { query: String, candidates: Vec<PathBuf> },

    #[display("Missing package manifest field `{field}` in {}", path.display())]
    #[diagnostic(code(ERR_PNPM_PATCH_COMMIT_MISSING_MANIFEST_FIELD))]
    MissingManifestField { path: PathBuf, field: &'static str },

    #[display("Failed to read package manifest from {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPM_PATCH_COMMIT_READ_MANIFEST))]
    ReadManifest {
        path: PathBuf,
        #[error(source)]
        source: PackageManifestError,
    },

    #[display("The modules directory is not ready for patching")]
    #[diagnostic(code(ERR_PNPM_PATCH_NO_LOCKFILE), help("Run `pnpm install` first"))]
    PatchNoLockfile,

    #[display("Failed to create patches directory {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPM_PATCH_COMMIT_CREATE_PATCHES_DIR))]
    CreatePatchesDir {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },

    #[display("The configured patches directory is outside the project: {patches_dir}")]
    #[diagnostic(code(ERR_PNPM_PATCHES_DIR_OUTSIDE_PROJECT))]
    PatchesDirOutsideProject { patches_dir: String },

    #[display("Patch file \"{patch_file}\" is outside the configured patches directory")]
    #[diagnostic(code(ERR_PNPM_PATCH_FILE_OUTSIDE_PATCHES_DIR))]
    PatchFileOutsidePatchesDir { patch_file: String },

    #[display("Failed to read patch file metadata for {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPM_PATCH_COMMIT_READ_PATCH_FILE_METADATA))]
    ReadPatchFileMetadata {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },

    #[display("Failed to write patch file {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPM_PATCH_COMMIT_WRITE_PATCH))]
    WritePatch {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },

    #[display("Failed to clean up temporary patch directory {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPM_PATCH_COMMIT_CLEANUP_TEMP_DIR))]
    CleanupTempDir {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },

    #[diagnostic(transparent)]
    StateFile(#[error(source)] StateFileError),

    #[diagnostic(transparent)]
    LoadLockfile(#[error(source)] LoadLockfileError),

    #[diagnostic(transparent)]
    SaveLockfile(#[error(source)] SaveLockfileError),

    #[diagnostic(transparent)]
    PatchTarget(#[error(source)] PatchTargetError),

    #[diagnostic(transparent)]
    WritePackage(#[error(source)] WritePackageForPatchError),

    #[diagnostic(transparent)]
    PatchCommit(#[error(source)] pnpm_package_manager::PatchCommitError),

    #[diagnostic(transparent)]
    UpdateWorkspaceManifest(#[error(source)] UpdateWorkspaceManifestError),
}

impl PatchCommitArgs {
    /// Commit the edits and return the `patchedDependencies` now recorded
    /// in the workspace, for the install that follows to run with. `None`
    /// when the directory holds no changes, so nothing was recorded.
    pub(crate) async fn run<Reporter: self::Reporter + 'static>(
        self,
        dir: &Path,
        state: State,
    ) -> miette::Result<Option<IndexMap<String, String>>> {
        let workspace_projects = super::patch::dedicated_workspace_projects(state.config)?;
        let extra_modules_dirs = workspace_project_modules_dirs(state.config, &workspace_projects);
        let resolved = resolve_patch_dir(
            dir,
            &state.config.modules_dir,
            &extra_modules_dirs,
            &self.patch_dir,
        )?;
        let (name, version, patched_manifest) = patched_identity(&resolved.patch_dir)?;
        let current_lockfile = super::patch::load_current_lockfile_for_patch(
            state.config,
            &workspace_projects,
            &format!("{name}@{version}"),
        )
        .map_err(PatchCommitError::LoadLockfile)?
        .ok_or(PatchCommitError::PatchNoLockfile)?;
        let target =
            patch_target_from_state(&resolved.state_value, &name, &version, &current_lockfile)?;
        let patch_content =
            diff_against_clean::<Reporter>(&state, &resolved.patch_dir, &target, &current_lockfile)
                .await?;
        if patch_content.is_empty() {
            pnpm_diagnostics::println!(
                "No changes were found to the following directory: {}",
                resolved.patch_dir.display(),
            );
            return Ok(None);
        }
        let apply_to_all = resolved.state_value.apply_to_all;
        let patched_dependencies =
            self.record_patch(&state, dir, &name, &version, apply_to_all, &patch_content)?;
        update_lockfile_snapshots(
            &state,
            &workspace_projects,
            &name,
            &version,
            apply_to_all,
            &patched_manifest,
        )?;
        Ok(Some(patched_dependencies))
    }

    /// Write the patch under the patches directory and record it in the
    /// workspace's `patchedDependencies`, returning the recorded map.
    fn record_patch(
        &self,
        state: &State,
        dir: &Path,
        name: &str,
        version: &str,
        apply_to_all: bool,
        patch_content: &str,
    ) -> Result<IndexMap<String, String>, PatchCommitError> {
        let workspace_dir = state.config.workspace_dir.clone().unwrap_or_else(|| dir.to_path_buf());
        let patches_dir_setting = self.patches_dir
            .as_deref()
            .or(state.config.patches_dir.as_deref())
            .unwrap_or("patches");
        let patches_dir_name = normalize_patches_dir_name(patches_dir_setting)
            .ok_or_else(|| PatchCommitError::PatchesDirOutsideProject {
                patches_dir: patches_dir_setting.to_string(),
            })?;
        let patches_dir = workspace_dir.join(path_from_forward_slash(&patches_dir_name));
        fs::create_dir_all(&patches_dir)
            .map_err(|source| PatchCommitError::CreatePatchesDir {
                path: patches_dir.clone(),
                source,
            })?;
        let patch_key = if apply_to_all { name.to_string() } else { format!("{name}@{version}") };
        let previous_configured = state.config.patched_dependencies
            .as_ref()
            .and_then(|deps| deps.get(&patch_key))
            .map(String::as_str);
        let patch_rel = write_and_record_patch(
            &workspace_dir,
            &patches_dir_name,
            &patch_key,
            patch_content.as_bytes(),
            previous_configured,
        )?;
        let mut patched_dependencies =
            state.config.patched_dependencies.clone().unwrap_or_default();
        patched_dependencies.insert(patch_key, patch_rel);
        Ok(patched_dependencies)
    }
}

fn write_and_record_patch(
    workspace_dir: &Path,
    patches_dir_name: &str,
    patch_key: &str,
    patch_bytes: &[u8],
    previous_configured: Option<&str>,
) -> Result<String, PatchCommitError> {
    let patch_file_context = PatchFileWriteContext::new(workspace_dir, patches_dir_name)?;
    let patch_file_name = format!("{}.patch", patch_key.replace('/', "__"));
    let patch_file_path = patch_file_context.patch_file_path(&patch_file_name)?;
    reject_config_dep_patch_dest(workspace_dir, &patch_file_path)?;
    let previous_patch = read_regular_file_if_exists(&patch_file_path)
        .map_err(|source| PatchCommitError::WritePatch { path: patch_file_path.clone(), source })?;
    let fix_mode = compute_fix_claim_mode(
        workspace_dir,
        previous_patch.as_deref(),
        previous_configured,
        patch_bytes,
    );

    pnpm_fs::write_atomic(&patch_file_path, patch_bytes)
        .map_err(|source| PatchCommitError::WritePatch { path: patch_file_path.clone(), source })?;

    let patch_rel = format!("{patches_dir_name}/{patch_file_name}");
    if let Err(err) = pnpm_workspace_manifest_writer::commit_patched_dependency(
        workspace_dir,
        patch_key,
        &patch_rel,
        fix_mode,
    ) {
        if let Some(bytes) = previous_patch {
            let _ = pnpm_fs::write_atomic(&patch_file_path, &bytes);
        } else {
            let _ = fs::remove_file(&patch_file_path);
        }
        return Err(PatchCommitError::UpdateWorkspaceManifest(err));
    }
    Ok(patch_rel)
}

fn compute_fix_claim_mode(
    workspace_dir: &Path,
    previous_patch: Option<&[u8]>,
    previous_configured: Option<&str>,
    patch_bytes: &[u8],
) -> pnpm_workspace_manifest_writer::PatchFixClaimMode {
    let dest_changed = previous_patch != Some(patch_bytes);
    let configured_changed = previous_configured.is_some_and(|prev| {
        !matches!(
            read_regular_file_if_exists(&workspace_dir.join(prev)),
            Ok(Some(ref bytes)) if bytes.as_slice() == patch_bytes,
        )
    });
    if dest_changed || configured_changed {
        pnpm_workspace_manifest_writer::PatchFixClaimMode::Clear
    } else {
        pnpm_workspace_manifest_writer::PatchFixClaimMode::Keep
    }
}

fn reject_config_dep_patch_dest(
    workspace_dir: &Path,
    patch_file_path: &Path,
) -> Result<(), PatchCommitError> {
    let config_deps_dir = workspace_dir.join("node_modules").join(".pnpm-config");
    let Ok(config_deps_canon) = fs::canonicalize(&config_deps_dir) else {
        return Ok(());
    };
    let Some(parent) = patch_file_path.parent() else {
        return Ok(());
    };
    if fs::canonicalize(parent).is_ok_and(|canon| canon.starts_with(&config_deps_canon)) {
        return Err(PatchCommitError::WritePatch {
            path: patch_file_path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "cannot write patch inside node_modules/.pnpm-config; use a local patchesDir",
            ),
        });
    }
    Ok(())
}

fn read_regular_file_if_exists(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "patch path is not a regular file",
        ));
    }
    fs::read(path).map(Some)
}

/// The patched package's name and version, from the manifest `pnpm patch`
/// left in the directory.
fn patched_identity(
    patch_dir: &Path,
) -> Result<(String, String, PackageManifest), PatchCommitError> {
    let manifest_path = patch_dir.join("package.json");
    let patched_manifest = PackageManifest::from_path(manifest_path.clone())
        .map_err(|source| PatchCommitError::ReadManifest { path: manifest_path.clone(), source })?;
    let name = manifest_string(patched_manifest.value(), "name", &manifest_path)?;
    let version = manifest_string(patched_manifest.value(), "version", &manifest_path)?;
    Ok((name, version, patched_manifest))
}

fn workspace_project_modules_dirs(
    config: &pnpm_config::Config,
    projects: &[pnpm_workspace::Project],
) -> Vec<PathBuf> {
    projects
        .iter()
        .map(|project| {
            let project_name = super::pipelines::project_manifest_name(project);
            config.project_modules_dir(&project.root_dir, project_name)
        })
        .collect()
}

/// The diff between the package as installed and the edited copy, with
/// the temporary clean copy removed either way.
async fn diff_against_clean<Reporter: self::Reporter + 'static>(
    state: &State,
    patch_dir: &Path,
    target: &PatchTarget,
    current_lockfile: &Lockfile,
) -> Result<String, PatchCommitError> {
    let clean_dir = clean_source_dir(state, patch_dir);
    remove_dir_if_exists(&clean_dir)
        .map_err(|source| PatchCommitError::CleanupTempDir { path: clean_dir.clone(), source })?;
    WritePackageForPatch {
        tarball_mem_cache: &state.tarball_mem_cache,
        http_client: &state.http_client,
        config: state.config,
        current_lockfile,
        target,
        dest: &clean_dir,
    }
    .run::<Reporter>()
    .await
    .map_err(|source| match remove_dir_if_exists(&clean_dir) {
        Ok(()) => PatchCommitError::WritePackage(source),
        Err(cleanup_source) => {
            PatchCommitError::CleanupTempDir { path: clean_dir.clone(), source: cleanup_source }
        }
    })?;

    let filtered = prepare_diff_files(patch_dir, &clean_dir)?;
    let filtered_path = match &filtered {
        PkgFilesForDiff::Original(path) | PkgFilesForDiff::Temporary(path) => path,
    };
    let patch_content = match diff_folders(&clean_dir, filtered_path) {
        Ok(patch_content) => patch_content,
        Err(source) => {
            cleanup_after_diff(&clean_dir, &filtered)?;
            return Err(PatchCommitError::PatchCommit(source));
        }
    };
    cleanup_after_diff(&clean_dir, &filtered)?;
    Ok(patch_content)
}

fn prepare_diff_files(
    patch_dir: &Path,
    clean_dir: &Path,
) -> Result<PkgFilesForDiff, PatchCommitError> {
    match prepare_pkg_files_for_diff(patch_dir) {
        Ok(filtered) => Ok(filtered),
        Err(source) => {
            remove_dir_if_exists(clean_dir)
                .map_err(|cleanup_source| PatchCommitError::CleanupTempDir {
                    path: clean_dir.to_path_buf(),
                    source: cleanup_source,
                })?;
            Err(PatchCommitError::PatchCommit(source))
        }
    }
}

fn manifest_string(
    manifest: &Value,
    field: &'static str,
    path: &Path,
) -> Result<String, PatchCommitError> {
    manifest
        .get(field)
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| PatchCommitError::MissingManifestField { path: path.to_path_buf(), field })
}

fn patch_target_from_state(
    state_value: &EditDirState,
    name: &str,
    version: &str,
    current_lockfile: &Lockfile,
) -> Result<PatchTarget, PatchCommitError> {
    let fallback = format!("{name}@{version}");
    let set = patch_candidates_from_lockfile(&state_value.patched_pkg, current_lockfile)
        .or_else(|_| patch_candidates_from_lockfile(&fallback, current_lockfile))
        .map_err(PatchCommitError::PatchTarget)?;
    let candidate = matching_candidate(&set, version, state_value.package_key.as_ref())
        .ok_or_else(|| {
            PatchCommitError::PatchTarget(PatchTargetError::VersionNotFound {
                requested: fallback.clone(),
                hint: format!("did you forget to install {fallback}?"),
            })
        })?;
    Ok(PatchTarget {
        alias: name.to_string(),
        version: version.to_string(),
        bare_specifier: candidate.git_tarball_url.clone().unwrap_or_else(|| version.to_string()),
        apply_to_all: state_value.apply_to_all,
        git_tarball_url: candidate.git_tarball_url.clone(),
        package_key: candidate.package_key,
    })
}

fn matching_candidate(
    set: &PatchCandidateSet,
    version: &str,
    package_key: Option<&PackageKey>,
) -> Option<PatchCandidate> {
    set.preferred_versions
        .iter()
        .chain(set.versions.iter())
        .find(|candidate| {
            candidate.version == version
                && package_key.is_none_or(|package_key| candidate.package_key == *package_key)
        })
        .cloned()
}

fn resolve_path(dir: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() { path.to_path_buf() } else { dir.join(path) }
}

#[cfg(test)]
mod tests;

mod lockfile_update;
mod paths;
mod resolution;
