use crate::{
    UpdateWorkspaceManifestError,
    WORKSPACE_MANIFEST_FILENAME,
};
use std::{
    fs::File,
    io,
    path::Path,
};

/// Wait for the exclusive lock on the workspace manifest of `dir` and the
/// files it includes, held until the returned handle drops. A writer takes it
/// before it reads the manifest, so that it cannot overwrite an entry that
/// another writer adds in between.
///
/// The lock is not reentrant: a function that holds it must not call one that
/// takes it.
pub(crate) fn lock_workspace_manifest(dir: &Path) -> Result<File, UpdateWorkspaceManifestError> {
    acquire(dir)
        .map_err(|source| UpdateWorkspaceManifestError::Lock {
            path: dir.join(WORKSPACE_MANIFEST_FILENAME),
            source,
        })
}

/// The lock stands for the directory rather than for the manifest file: a
/// write replaces a symlinked manifest, which would change the file's identity
/// while other writers wait.
fn acquire(dir: &Path) -> io::Result<File> {
    let resolved = pnpm_fs::resolve_path_with_symlinks(dir)?;
    let lock_path =
        pnpm_fs::secure_user_lock_file_path("pnpm-workspace-manifests", &resolved, "lock")?;
    let lock = pnpm_fs::open_secure_lock_file(&lock_path)?;
    pnpm_fs::lock_file(&lock, pnpm_fs::LockMode::Exclusive)?;
    Ok(lock)
}

#[cfg(test)]
mod tests;
