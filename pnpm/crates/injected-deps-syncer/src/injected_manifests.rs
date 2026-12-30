//! Carry a manifest that a command saves after its install to the injected
//! copies the install made.

use crate::{
    PatchError,
    SyncInjectedDepsError,
    injection_records::{
        injected_dep_key,
        is_injected_copy,
    },
    read_workspace_modules,
};
use std::{
    ffi::OsStr,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Project manifests as they are before a save, with the copies that hold the
/// same text.
///
/// A copy with another text, such as a patched one, is not listed. Neither is
/// a recorded path that is a link.
#[derive(Debug, Default)]
pub struct InjectedManifests(Vec<InjectedManifest>);

#[derive(Debug)]
struct InjectedManifest {
    path: PathBuf,
    text: Vec<u8>,
    copies: Vec<PathBuf>,
}

impl InjectedManifests {
    /// Read the manifests at `manifest_paths` and their copies listed in the
    /// `.modules.yaml` of `modules_dir`, whose paths are relative to
    /// `lockfile_dir`.
    pub fn before_save<'a>(
        lockfile_dir: &Path,
        modules_dir: &Path,
        manifest_paths: impl IntoIterator<Item = &'a Path>,
    ) -> Result<Self, SyncInjectedDepsError> {
        let modules = read_workspace_modules(modules_dir)?;
        let Some(injected_deps) = modules.and_then(|modules| modules.injected_deps) else {
            return Ok(Self::default());
        };
        let mut manifests = Vec::new();
        for path in manifest_paths {
            let (Some(project_dir), Some(file_name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            let Some(copy_dirs) = injected_deps.get(&injected_dep_key(lockfile_dir, project_dir))
            else {
                continue;
            };
            let Some(text) = read_if_exists(path)? else { continue };
            let copies = copies_holding(&text, file_name, lockfile_dir, copy_dirs)?;
            manifests.push(InjectedManifest { path: path.to_path_buf(), text, copies });
        }
        Ok(Self(manifests))
    }

    /// Give the copies the manifests that changed since [`Self::before_save`].
    pub fn refresh(&self) -> Result<(), SyncInjectedDepsError> {
        for manifest in &self.0 {
            if manifest.copies.is_empty()
                || read_if_exists(&manifest.path)?.is_none_or(|text| text == manifest.text)
            {
                continue;
            }
            for copy in &manifest.copies {
                pnpm_fs::copy_file_atomic(&manifest.path, copy)
                    .map_err(|error| {
                        SyncInjectedDepsError::Patch(PatchError::Link {
                            source: manifest.path.clone(),
                            target: copy.clone(),
                            error,
                        })
                    })?;
            }
        }
        Ok(())
    }
}

/// The files named `file_name` in the injected copies at `copy_dirs` that hold
/// `text`.
fn copies_holding(
    text: &[u8],
    file_name: &OsStr,
    lockfile_dir: &Path,
    copy_dirs: &[String],
) -> Result<Vec<PathBuf>, SyncInjectedDepsError> {
    let mut copies = Vec::new();
    for copy_dir in copy_dirs
        .iter()
        .map(|copy_dir| lockfile_dir.join(copy_dir))
        .filter(|copy_dir| is_injected_copy(copy_dir))
    {
        let copy = copy_dir.join(file_name);
        if read_if_exists(&copy)?.as_deref() == Some(text) {
            copies.push(copy);
        }
    }
    Ok(copies)
}

fn read_if_exists(path: &Path) -> Result<Option<Vec<u8>>, SyncInjectedDepsError> {
    match fs::read(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            Err(SyncInjectedDepsError::ReadManifestFile { path: path.to_path_buf(), error })
        }
    }
}
