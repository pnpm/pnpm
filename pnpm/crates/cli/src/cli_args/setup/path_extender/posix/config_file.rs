use pnpm_fs::OpenDir;
use std::{
    ffi::OsString,
    fs,
    io,
    path::Path,
};

pub(super) struct ConfigFile {
    parent: OpenDir,
    name: OsString,
    pub(super) file: Option<fs::File>,
}

impl ConfigFile {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let entry = match fs::symlink_metadata(path) {
            Ok(entry) => Some(entry),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        // A dangling link cannot authorize creating a file elsewhere.
        let target = match &entry {
            Some(link) if link.is_symlink() => fs::canonicalize(path)?,
            _ => path.to_path_buf(),
        };
        let name = target
            .file_name()
            .ok_or(io::ErrorKind::InvalidInput)?
            .to_owned();
        let directory = target
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if entry.is_none() {
            fs::create_dir_all(directory)?;
        }
        let parent = OpenDir::open_for_traversal(directory)?;
        if entry.is_none() {
            return Ok(Self { parent, name, file: None });
        }
        let file = parent
            .open_descendant_file(Path::new(&name))?
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "Expected a regular file")
            })?;
        #[cfg(unix)]
        if let Some(link) = entry.filter(fs::Metadata::is_symlink) {
            check_link_owner(&link, &file)?;
        }
        Ok(Self { parent, name, file: Some(file) })
    }

    pub(super) fn write(&self, content: &str) -> io::Result<()> {
        let bytes = content.as_bytes();
        match &self.file {
            None => self.parent.create_child_file_new(&self.name, bytes),
            #[cfg(unix)]
            Some(file) => self.parent.update_child_file(&self.name, file, bytes),
            #[cfg(not(unix))]
            Some(_) => self.parent.write_child_file(&self.name, bytes),
        }
    }
}

#[cfg(unix)]
fn check_link_owner(link: &fs::Metadata, target: &fs::File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    let user = pnpm_ffi_process::effective_user_id();
    if link.uid() != user || target.metadata()?.uid() != user {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The shell config link and its target must both belong to the current user",
        ));
    }
    Ok(())
}
