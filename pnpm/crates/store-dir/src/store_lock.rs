use crate::StoreDir;
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_fs::LockMode;
use std::{
    fs::File,
    io,
    path::PathBuf,
};

#[derive(Debug, Display, Error, Diagnostic)]
pub enum StoreLockError {
    #[display("Failed to resolve the store operation lock identity for {path:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_STORE_DIR_RESOLVE_OPERATION_LOCK))]
    Resolve {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to open the store operation lock at {path:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_STORE_DIR_OPEN_OPERATION_LOCK))]
    Open {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to acquire the store operation lock at {path:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_STORE_DIR_ACQUIRE_OPERATION_LOCK))]
    Acquire {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },
}

/// A cross-process lock that keeps destructive store maintenance from
/// overlapping an operation that may still consume store files.
#[derive(Debug)]
pub struct StoreOperationLock {
    _files: Vec<File>,
}

impl StoreDir {
    /// Keep the store stable while an install, fetch, or engine setup may
    /// create or consume files in it. Multiple consumers may run together.
    /// `warn` receives a message when a prune keeps the caller waiting.
    pub fn lock_for_use(&self, warn: fn(&str)) -> Result<StoreOperationLock, StoreLockError> {
        lock_files(&operation_lock_paths(self)?, LockMode::Shared, || warn(WAITING_FOR_PRUNE))
    }

    /// Keep an immutable store stable without creating a lock file inside it.
    /// `warn` is that of [`Self::lock_for_use`].
    pub fn lock_for_frozen_use(
        &self,
        warn: fn(&str),
    ) -> Result<StoreOperationLock, StoreLockError> {
        self.lock_for_use(warn)
    }

    /// Keep the slots of this store in place while one is looked up and
    /// marked with [`crate::use_slot`]. Unlike [`Self::lock_for_use`], it does
    /// not wait for the prune of another store. It gives up the protection
    /// against a path alias that changes its target meanwhile, so a caller
    /// that creates files in the store takes [`Self::lock_for_use`], after
    /// it drops this lock.
    pub fn lock_for_slot_lookup(
        &self,
        warn: fn(&str),
    ) -> Result<StoreOperationLock, StoreLockError> {
        lock_files(&[operation_lock_path(self)?], LockMode::Shared, || warn(WAITING_FOR_PRUNE))
    }

    /// Keep consumers out of the store while destructive maintenance runs.
    pub fn lock_for_prune(&self) -> Result<StoreOperationLock, StoreLockError> {
        lock_files(&operation_lock_paths(self)?, LockMode::Exclusive, || {})
    }
}

const WAITING_FOR_PRUNE: &str =
    r#"Waiting for "pnpm store prune" to finish in another pnpm process"#;

/// The locks of `store_dir`, in the order every process takes them.
fn operation_lock_paths(store_dir: &StoreDir) -> Result<[PathBuf; 2], StoreLockError> {
    // The shared global barrier keeps path aliases safe even if a symlink or
    // junction changes target after its per-store identity is resolved.
    // Consumers of every store still overlap; only destructive maintenance
    // takes this barrier exclusively.
    Ok([global_operation_lock_path()?, operation_lock_path(store_dir)?])
}

fn lock_files(
    paths: &[PathBuf],
    mode: LockMode,
    on_wait: impl Fn(),
) -> Result<StoreOperationLock, StoreLockError> {
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let file = pnpm_fs::open_secure_lock_file(path)
            .map_err(|error| StoreLockError::Open { path: path.clone(), error })?;
        pnpm_fs::lock_file_announcing_wait(&file, mode, &on_wait)
            .map_err(|error| StoreLockError::Acquire { path: path.clone(), error })?;
        files.push(file);
    }
    Ok(StoreOperationLock { _files: files })
}

fn global_operation_lock_path() -> Result<PathBuf, StoreLockError> {
    operation_lock_directory().map(|directory| directory.join("all-stores.lock"))
}

const OPERATION_LOCK_DIRECTORY: &str = "pnpm-store-operation-locks";

fn operation_lock_directory() -> Result<PathBuf, StoreLockError> {
    pnpm_fs::secure_user_lock_dir(OPERATION_LOCK_DIRECTORY)
        .map_err(|error| StoreLockError::Open {
            path: PathBuf::from(OPERATION_LOCK_DIRECTORY),
            error,
        })
}

fn operation_lock_path(store_dir: &StoreDir) -> Result<PathBuf, StoreLockError> {
    let normalized_root = pnpm_fs::lexical_normalize(store_dir.root());
    let normalized_root = if normalized_root.is_absolute() {
        normalized_root
    } else {
        let current_dir = std::env::current_dir()
            .map_err(|error| StoreLockError::Resolve {
                path: store_dir.root().to_path_buf(),
                error,
            })?;
        pnpm_fs::lexical_normalize(&current_dir.join(normalized_root))
    };
    let root = pnpm_fs::realpath_missing(&normalized_root)
        .map_err(|error| StoreLockError::Resolve { path: store_dir.root().to_path_buf(), error })?;
    pnpm_fs::secure_user_lock_file_path(OPERATION_LOCK_DIRECTORY, &root, "lock")
        .map_err(|error| StoreLockError::Open {
            path: PathBuf::from(OPERATION_LOCK_DIRECTORY),
            error,
        })
}

#[cfg(test)]
mod tests;
