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
    initialized: bool,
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
        let identity = create_file_identity(&file, &path)?;
        let mut package_json = Self {
            created_file: Some(CreatedFile {
                path,
                #[cfg(any(unix, windows))]
                identity,
                contents: contents.clone(),
                initialized: false,
            }),
        };
        file.write_all(&contents).map_err(PreparePackageError::Io)?;
        file.flush().map_err(PreparePackageError::Io)?;
        if let Some(created_file) = package_json.created_file.as_mut() {
            created_file.initialized = true;
        }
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
    if created_file.initialized && contents != created_file.contents {
        return Ok(());
    }
    match fs::remove_file(&created_file.path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(PreparePackageError::Io(error)),
        Ok(()) => Ok(()),
    }
}

#[cfg(any(unix, windows))]
fn create_file_identity(file: &fs::File, path: &Path) -> Result<Handle, PreparePackageError> {
    let file = match file.try_clone() {
        Ok(file) => file,
        Err(error) => {
            remove_new_file(path)?;
            return Err(PreparePackageError::Io(error));
        }
    };
    match Handle::from_file(file) {
        Ok(identity) => Ok(identity),
        Err(error) => {
            remove_new_file(path)?;
            Err(PreparePackageError::Io(error))
        }
    }
}

fn remove_new_file(path: &Path) -> Result<(), PreparePackageError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(PreparePackageError::Io(error)),
        Ok(()) => Ok(()),
    }
}
