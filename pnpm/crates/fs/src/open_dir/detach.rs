use super::child_ops::unique_child_tmp_name;
use cap_primitives::{
    ambient_authority,
    fs::{
        self,
        FollowSymlinks,
        OpenOptions,
    },
};
use std::{
    collections::HashMap,
    fs::File,
    io,
    path::{
        Path,
        PathBuf,
    },
};

#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    DELETE,
    FILE_GENERIC_WRITE,
};

struct LinkGroup {
    total: u64,
    entries: Vec<PathBuf>,
}

/// Detach regular files shared outside a package directory. Build-generated
/// links wholly inside the package keep their identity.
pub fn detach_external_hardlinks(store: &Path, package: &Path) -> io::Result<()> {
    let relative = package.strip_prefix(store).map_err(|_| io::ErrorKind::InvalidInput)?;
    let store = fs::open_ambient_dir(store, ambient_authority())?;
    let (root, _) = pnpm_ffi_fs::open_directory_beneath(&store, relative)?;
    let mut groups = HashMap::new();
    collect_links(&root, Path::new(""), &mut groups)?;
    for group in groups.into_values() {
        if group.entries.len() as u64 != group.total {
            for path in group.entries {
                detach_entry(&root, &path)?;
            }
        }
    }
    Ok(())
}

fn collect_links(
    dir: &File,
    relative: &Path,
    groups: &mut HashMap<(u64, u64), LinkGroup>,
) -> io::Result<()> {
    for entry in fs::read_base_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        if kind.is_dir() {
            let (child, _) = pnpm_ffi_fs::open_directory_beneath(dir, name.as_ref())?;
            collect_links(&child, &relative.join(name), groups)?;
        } else if kind.is_file() {
            let (identity, total) = identity_and_links(&entry)?;
            if total <= 1 {
                continue;
            }
            groups
                .entry(identity)
                .or_insert_with(|| LinkGroup { total, entries: Vec::new() })
                .entries
                .push(relative.join(name));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn identity_and_links(entry: &fs::DirEntry) -> io::Result<((u64, u64), u64)> {
    use fs::MetadataExt as _;
    let meta = entry.metadata()?;
    Ok(((meta.dev(), meta.ino()), meta.nlink()))
}

#[cfg(windows)]
fn identity_and_links(entry: &fs::DirEntry) -> io::Result<((u64, u64), u64)> {
    use fs::{
        _WindowsByHandle as _,
        _WindowsDirEntryExt as _,
    };
    let meta = entry.full_metadata()?;
    let unknown = io::ErrorKind::Unsupported;
    Ok((
        (u64::from(meta.volume_serial_number().ok_or(unknown)?), meta.file_index().ok_or(unknown)?),
        u64::from(meta.number_of_links().ok_or(unknown)?),
    ))
}

fn detach_entry(root: &File, path: &Path) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let opened;
    let dir = if parent.as_os_str().is_empty() {
        root
    } else {
        (opened, _) = pnpm_ffi_fs::open_directory_beneath(root, parent)?;
        &opened
    };
    let name = Path::new(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    let mut read = OpenOptions::new();
    read.read(true)._cap_fs_ext_follow(FollowSymlinks::No);
    #[cfg(unix)]
    fs::OpenOptionsExt::custom_flags(&mut read, libc::O_NONBLOCK);
    let source = fs::open(dir, name, &read)?;
    replace_with_private_copy(dir, name, source)
}

fn replace_with_private_copy(dir: &File, name: &Path, mut source: File) -> io::Result<()> {
    let metadata = source.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected a regular package file"));
    }
    let temp = PathBuf::from(unique_child_tmp_name(".pnpm".into()));
    let mut create = OpenOptions::new();
    create.write(true).create_new(true);
    #[cfg(unix)]
    fs::OpenOptionsExt::mode(&mut create, 0o600);
    #[cfg(windows)]
    let readonly = metadata.permissions().readonly();
    #[cfg(windows)]
    if readonly {
        fs::OpenOptionsExt::access_mode(&mut create, FILE_GENERIC_WRITE | DELETE);
    }
    let mut target = fs::open(dir, &temp, &create)?;
    let result = copy_contents(&mut source, &mut target);
    drop(source);
    let result = result.and_then(|()| {
        #[cfg(windows)]
        if readonly {
            return crate::retry::retry_transient_file_locks(|| {
                pnpm_ffi_fs::replace_readonly_child(&target, dir, name)
            });
        }
        crate::retry::retry_transient_file_locks(|| fs::rename(dir, &temp, dir, name))
    });
    #[cfg(windows)]
    if readonly && result.is_err() {
        clear_private_readonly(&target, metadata.permissions());
    }
    drop(target);
    result.inspect_err(|_| {
        let _ = fs::remove_file(dir, &temp);
    })
}

#[cfg(windows)]
fn clear_private_readonly(target: &File, mut permissions: std::fs::Permissions) {
    // Only clear the private copy's attribute so its temporary name can be removed.
    #[expect(
        clippy::permissions_set_readonly_false,
        reason = "Windows only has the read-only attribute"
    )]
    permissions.set_readonly(false);
    let _ = target.set_permissions(permissions);
}

fn copy_contents(source: &mut File, target: &mut File) -> io::Result<()> {
    let permissions = crate::read_file_permissions(source)?;
    #[cfg(any(unix, target_os = "wasi"))]
    let permissions = crate::CopyPermissions::from_mode(permissions.mode() | 0o200);
    #[cfg(target_os = "wasi")]
    crate::CopyPermissions::from_mode(0o600).apply_to_file(target)?;
    io::copy(source, target)?;
    permissions.apply_to_file(target)
}
