use super::super::PatchCommitError;
#[cfg(any(unix, target_family = "wasm"))]
use std::io;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    fs,
    io::Read as _,
    path::{
        Path,
        PathBuf,
    },
};

#[cfg(all(test, not(unix), not(target_family = "wasm")))]
#[path = "windows_test.rs"]
mod windows_test;

pub(super) const MAX_DIFF_ENTRIES: usize = 100_000;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct DiffFile {
    pub(super) contents: Vec<u8>,
    pub(super) is_symlink: bool,
    pub(super) mode: &'static str,
}

#[derive(Debug, Default)]
pub(super) struct DiffSnapshot {
    pub(super) files: BTreeMap<PathBuf, DiffFile>,
    pub(super) directories: BTreeSet<PathBuf>,
    pub(super) total_bytes: u64,
}

pub(super) fn read_diff_files(
    root: &Path,
    max_bytes: u64,
) -> Result<DiffSnapshot, PatchCommitError> {
    let mut walk = DiffWalk {
        root,
        snapshot: DiffSnapshot::default(),
        pending_dirs: vec![root.to_path_buf()],
        max_bytes,
        total_bytes: 0,
        total_entries: 0,
    };
    while let Some(dir) = walk.pending_dirs.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|source| PatchCommitError::ReadDir { dir: dir.clone(), source })?;
        for entry in entries {
            let entry =
                entry.map_err(|source| PatchCommitError::ReadDir { dir: dir.clone(), source })?;
            walk.visit(entry.path())?;
        }
    }
    let mut snapshot = walk.snapshot;
    snapshot.total_bytes = walk.total_bytes;
    Ok(snapshot)
}

/// An iterative walk, so the depth of a package tree never grows the guest stack.
struct DiffWalk<'a> {
    root: &'a Path,
    snapshot: DiffSnapshot,
    pending_dirs: Vec<PathBuf>,
    max_bytes: u64,
    total_bytes: u64,
    total_entries: usize,
}

impl DiffWalk<'_> {
    fn visit(&mut self, path: PathBuf) -> Result<(), PatchCommitError> {
        enforce_entry_limit(&path, &mut self.total_entries)?;
        let metadata = entry_metadata(&path)?;
        let relative = path
            .strip_prefix(self.root)
            .expect("diff entry is below its root")
            .to_path_buf();
        if metadata.is_dir() {
            self.snapshot.directories.insert(relative);
            self.pending_dirs.push(path);
        } else if relative.file_name() != Some(".DS_Store".as_ref()) {
            read_diff_file(
                self.root,
                &path,
                &metadata,
                &mut self.snapshot.files,
                &mut self.total_bytes,
                self.max_bytes,
            )?;
        }
        Ok(())
    }
}

pub(super) fn enforce_entry_limit(
    path: &Path,
    total_entries: &mut usize,
) -> Result<(), PatchCommitError> {
    *total_entries = total_entries.saturating_add(1);
    if *total_entries > MAX_DIFF_ENTRIES {
        return Err(PatchCommitError::UnsupportedFile {
            path: path.to_string_lossy().into_owned(),
            reason: "packages with more than 100000 files and directories cannot be patched in WebContainers",
        });
    }
    Ok(())
}

fn entry_metadata(path: &Path) -> Result<fs::Metadata, PatchCommitError> {
    fs::symlink_metadata(path)
        .map_err(|source| PatchCommitError::ReadDir { dir: path.to_path_buf(), source })
}

fn read_diff_file(
    root: &Path,
    path: &Path,
    metadata: &fs::Metadata,
    files: &mut BTreeMap<PathBuf, DiffFile>,
    total_bytes: &mut u64,
    max_bytes: u64,
) -> Result<(), PatchCommitError> {
    let is_symlink = metadata.file_type().is_symlink();
    if !metadata.is_file() && !is_symlink {
        return Ok(());
    }
    let remaining_bytes = max_bytes.saturating_sub(*total_bytes);
    let contents = diff_file_contents(path, is_symlink, remaining_bytes)?;
    enforce_snapshot_limit(path, contents.len() as u64, total_bytes, max_bytes)?;
    let mode = diff_file_mode(path, metadata, is_symlink)?;
    files.insert(
        path.strip_prefix(root)
            .expect("diff file is below its root")
            .to_path_buf(),
        DiffFile { contents, is_symlink, mode },
    );
    Ok(())
}

fn enforce_snapshot_limit(
    path: &Path,
    file_bytes: u64,
    total_bytes: &mut u64,
    max_bytes: u64,
) -> Result<(), PatchCommitError> {
    *total_bytes = total_bytes.saturating_add(file_bytes);
    if *total_bytes > max_bytes {
        return Err(PatchCommitError::UnsupportedFile {
            path: path.to_string_lossy().into_owned(),
            reason: "both package snapshots cannot contain more than 64 MiB of file contents in WebContainers",
        });
    }
    Ok(())
}

pub(super) fn diff_file_contents(
    path: &Path,
    is_symlink: bool,
    remaining_bytes: u64,
) -> Result<Vec<u8>, PatchCommitError> {
    if is_symlink {
        return fs::read_link(path)
            .map(|target| {
                target
                    .to_string_lossy()
                    .as_bytes()
                    .to_vec()
            })
            .map_err(|source| PatchCommitError::ReadDir { dir: path.to_path_buf(), source });
    }
    let file = fs::File::open(path)
        .map_err(|source| PatchCommitError::ReadDir { dir: path.to_path_buf(), source })?;
    let mut contents = Vec::new();
    file.take(remaining_bytes + 1)
        .read_to_end(&mut contents)
        .map_err(|source| PatchCommitError::ReadDir { dir: path.to_path_buf(), source })?;
    if contents.len() as u64 > remaining_bytes {
        return Err(PatchCommitError::UnsupportedFile {
            path: path.to_string_lossy().into_owned(),
            reason: "both package snapshots cannot contain more than 64 MiB of file contents in WebContainers",
        });
    }
    Ok(contents)
}

fn diff_file_mode(
    path: &Path,
    metadata: &fs::Metadata,
    is_symlink: bool,
) -> Result<&'static str, PatchCommitError> {
    if is_symlink {
        return Ok("120000");
    }
    #[cfg(all(test, not(unix), not(target_family = "wasm")))]
    let executable = windows_test::is_executable(path, metadata);
    #[cfg(not(all(test, not(unix), not(target_family = "wasm"))))]
    let executable = is_executable(path, metadata);
    let executable =
        executable.map_err(|source| PatchCommitError::ReadDir { dir: path.to_path_buf(), source })?;
    Ok(if executable { "100755" } else { "100644" })
}

#[cfg(unix)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the wasm twin reads the permissions through a call that can fail"
)]
fn is_executable(_path: &Path, metadata: &fs::Metadata) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt as _;
    Ok(metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(all(target_family = "wasm", not(unix)))]
fn is_executable(path: &Path, _metadata: &fs::Metadata) -> io::Result<bool> {
    pnpm_fs::copy_permissions(path).map(|permissions| permissions.mode() & 0o111 != 0)
}
