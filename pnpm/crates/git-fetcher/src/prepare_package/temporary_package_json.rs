use crate::PreparePackageError;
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
    path: Option<PathBuf>,
}

impl TemporaryPackageJson {
    pub(super) fn create_if_missing(
        pkg_dir: &Path,
        manifest: &Value,
    ) -> Result<Self, PreparePackageError> {
        let path = pkg_dir.join("package.json");
        match fs::symlink_metadata(&path) {
            Ok(_) => return Ok(Self { path: None }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(PreparePackageError::Io(error)),
        }

        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(PreparePackageError::Io)?;
        let package_json = Self { path: Some(path) };
        serde_json::to_writer(&mut file, manifest)
            .map_err(io::Error::other)
            .map_err(PreparePackageError::Io)?;
        file.flush().map_err(PreparePackageError::Io)?;
        Ok(package_json)
    }

    pub(super) fn cleanup(mut self) -> Result<(), PreparePackageError> {
        let Some(path) = self.path.take() else {
            return Ok(());
        };
        fs::remove_file(path).map_err(PreparePackageError::Io)
    }
}

impl Drop for TemporaryPackageJson {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}
