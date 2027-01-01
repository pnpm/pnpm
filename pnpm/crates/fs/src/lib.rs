#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]
pub mod file_mode;
#[cfg(all(windows, feature = "test"))]
pub mod test_support;
pub use background_drop::background_drop;
pub use canonical_paths::CanonicalPaths;
pub use capabilities::*;
pub use copy_dirent::{
    copy_dir_contents,
    copy_dirent,
    copy_dirent_staged,
    create_symlink,
};
pub use copy_file_exclusive::{
    CopyPermissions,
    copy_file_atomic,
    copy_file_atomic_with_permissions,
    copy_file_exclusive,
    copy_file_exclusive_with,
    copy_permissions,
    read_file_permissions,
};
pub use cross_device::is_cross_device;
pub use de_hardlink_dir::de_hardlink_dir;
pub use dir_lock::DirLock;
pub use ensure_file::*;
pub use exchange_dirents::exchange_dirents;
#[cfg(not(target_os = "wasi"))]
pub use file_lock::{
    lock_file,
    try_lock_file,
};
pub use fold_path_names::fold_path_names;
pub use internal_symlink::{
    AdmittedSymlink,
    SymlinkPlacement,
    SymlinkPlacementContext,
    SymlinkTargetKind,
    SymlinkTargets,
    admit_internal_symlink,
    is_symlink,
    is_symlink_metadata,
    recreate_internal_symlink,
    relative_link_target,
    resolve_symlink_placement,
    selected_paths_and_ancestors,
    symlink_file_or_copy,
};
pub use is_dir_not_empty::is_dir_not_empty;
pub use is_git_branch_lockfile_name::is_git_branch_lockfile_name;
pub use is_hardlinked::is_hardlinked;
pub use is_not_found::is_not_found;
pub use is_same_entry::is_same_entry;
pub use is_subdir::is_subdir;
pub use lexical_normalize::{
    lexical_normalize,
    lexical_normalize_posix,
};
pub use link_failure::{
    LinkFailure,
    LinkFallback,
    LinkFallbackPolicy,
};
pub use lock_mode::LockMode;
pub use lock_wait::{
    announce_lock_wait,
    lock_file_announcing_wait,
};
pub use mapped_drive_path::canonicalize_preserving_mapped_drive;
pub use open_dir::{
    ChildFileStat,
    OpenDir,
    detach_external_hardlinks,
};
#[cfg(unix)]
pub use pending_temp::die_from_signal;
pub use pending_temp::{
    PendingTempFile,
    install_temp_file_cleanup,
    remove_pending_temp_files,
    track_temp_file,
};
/// Re-exported so a caller naming a mode need not depend on the FFI crate.
pub use pnpm_ffi_fs::FileMode;
#[cfg(unix)]
pub use pnpm_ffi_fs::can_execute;
pub use private_named_tempfile::private_named_tempfile_in;
pub use read_modules_dir::{
    containing_modules_dir,
    read_modules_dir,
};
pub use realpath_missing::{
    realpath_missing,
    resolve_path_with_symlinks,
    symlinked_dir_real_path,
};
pub use relative_path::{
    join_slash_separated_path,
    push_slash_separated_path,
    relative_path,
};
pub use remove_dirent::remove_dirent;
pub use rename_even_across_devices::{
    rename_even_across_devices,
    rename_even_across_devices_staged,
};
pub use rename_to_free_name::rename_to_free_name;
pub use retry::{
    create_dir_all_with_retry,
    create_dir_with_retry,
    is_transient_file_lock_error,
    metadata_with_retry,
    remove_dir_all_with_retry,
    remove_dir_with_retry,
    remove_file_with_retry,
    rename_with_retry,
    symlink_metadata_with_retry,
};
pub use secure_temp_lock::{
    open_secure_lock_file,
    secure_temp_lock_dir,
    secure_user_lock_dir,
    secure_user_lock_file_path,
};
pub use store_file::{
    CasPaths,
    StoreFile,
    cas_paths_from_paths,
};
pub use symlink_dir::*;
pub use sync_file::sync_file;
pub use umask_named_tempfile::{
    named_tempfile_with_mode_in,
    umask_named_tempfile_in,
};
#[cfg(target_os = "wasi")]
pub use wasi_fs::{
    check_file_owner,
    create_inheriting_mode as create_file_inheriting_mode,
    create_new as create_new_with_mode,
    executable_access,
    file_link_count,
    lock_file,
    open_nofollow as open_file_without_following,
    register_sqlite_permissions,
    try_lock_file,
};
pub use write_atomic::{
    write_atomic,
    write_atomic_private,
    write_atomic_private_if_new,
};

mod background_drop;
mod canonical_paths;
mod capabilities;
mod copy_dirent;
mod copy_file_exclusive;
mod cross_device;
mod de_hardlink_dir;
mod dir_lock;
mod ensure_file;
mod exchange_dirents;
#[cfg(not(target_os = "wasi"))]
mod file_lock;
mod fold_path_names;
mod internal_symlink;
mod is_dir_not_empty;
mod is_git_branch_lockfile_name;
mod is_hardlinked;
mod is_not_found;
mod is_same_entry;
mod is_subdir;
mod lexical_normalize;
mod link_failure;
mod lock_mode;
mod lock_wait;
mod mapped_drive_path;
mod open_dir;
mod pending_temp;
mod private_named_tempfile;
mod read_modules_dir;
mod realpath_missing;
mod relative_path;
mod remove_dirent;
mod rename_even_across_devices;
mod rename_to_free_name;
mod retry;
mod secure_temp_lock;
mod store_file;
mod symlink_dir;
mod sync_file;
mod umask_named_tempfile;
#[cfg(target_os = "wasi")]
mod wasi_fs;
mod write_atomic;

#[cfg(target_os = "wasi")]
pub fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(std::path::PathBuf::from)
}

#[cfg(target_family = "wasm")]
pub use pnpm_wasm_host::process_id;

/// Returns the supervising host's temporary directory.
#[cfg(target_family = "wasm")]
#[must_use]
pub fn temp_dir() -> std::path::PathBuf {
    std::env::var_os("PNPM_WASM_TMPDIR").expect("WASI host must supply PNPM_WASM_TMPDIR").into()
}

#[cfg(any(target_family = "wasm", all(test, unix)))]
mod path_list;
#[cfg(target_family = "wasm")]
pub use path_list::{
    JoinPathsError,
    join_paths,
    split_paths,
};
#[cfg(not(target_family = "wasm"))]
pub use std::{
    env::{
        JoinPathsError,
        join_paths,
        split_paths,
        temp_dir,
    },
    process::id as process_id,
};
