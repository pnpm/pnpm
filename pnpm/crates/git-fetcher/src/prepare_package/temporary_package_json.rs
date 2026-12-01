use crate::PreparePackageError;
#[cfg(any(unix, windows))]
use same_file::Handle;
use serde_json::Value;
use std::{
    fs,
    io::{
        self,
        Write,
    },
    path::{
        Path,
        PathBuf,
    },
};

pub(super) struct TemporaryPackageJson {
    created_file: Option<CreatedFile>,
}

struct CreatedFile {
    path: PathBuf,
    #[cfg(any(unix, windows))]
    identity: Handle,
    contents: Vec<u8>,
}

impl TemporaryPackageJson {
    pub(super) fn create_if_missing(
        pkg_dir: &Path,
        manifest: &Value,
    ) -> Result<Self, PreparePackageError> {
        let path = pkg_dir.join("package.json");
        match fs::symlink_metadata(&path) {
            Ok(_) => return Ok(Self { created_file: None }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(PreparePackageError::Io(error)),
        }

        let contents = serde_json::to_vec(manifest)
            .map_err(io::Error::other)
            .map_err(PreparePackageError::Io)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(PreparePackageError::Io)?;
        #[cfg(any(unix, windows))]
        let identity = Handle::from_file(file.try_clone().map_err(PreparePackageError::Io)?)
            .map_err(PreparePackageError::Io)?;
        let package_json = Self {
            created_file: Some(CreatedFile {
                path,
                #[cfg(any(unix, windows))]
                identity,
                contents: contents.clone(),
            }),
        };
        file.write_all(&contents).map_err(PreparePackageError::Io)?;
        file.flush().map_err(PreparePackageError::Io)?;
        Ok(package_json)
    }

    pub(super) fn cleanup(mut self) -> Result<(), PreparePackageError> {
        let Some(created_file) = self.created_file.take() else {
            return Ok(());
        };
        remove_if_unchanged(&created_file)
    }
}

impl Drop for TemporaryPackageJson {
    fn drop(&mut self) {
        if let Some(created_file) = self.created_file.take() {
            let _ = remove_if_unchanged(&created_file);
        }
    }
}

fn remove_if_unchanged(created_file: &CreatedFile) -> Result<(), PreparePackageError> {
    #[cfg(any(unix, windows))]
    let path_identity = match Handle::from_path(&created_file.path) {
        Ok(identity) => identity,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(PreparePackageError::Io(error)),
    };
    #[cfg(any(unix, windows))]
    if path_identity != created_file.identity {
        return Ok(());
    }
    let contents = match fs::read(&created_file.path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(PreparePackageError::Io(error)),
    };
    if contents != created_file.contents {
        return Ok(());
    }
    match fs::remove_file(&created_file.path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(PreparePackageError::Io(error)),
        Ok(()) => Ok(()),
    }
}
