//! Local-filesystem resolver.
//!
//! Resolves `file:`, `link:`, `workspace:`, and bare filesystem
//! specifiers, the four shapes the install layer can satisfy from
//! the project tree rather than a registry or git host. The fetch
//! side for the directory case lives in `pnpm-directory-fetcher`;
//! this crate is resolution-only.
//!
//! Public entry points:
//!
//! - [`resolve_from_local_scheme`], claims a wanted dep iff its bare
//!   specifier starts with `link:`, `workspace:`, or `file:`. The
//!   `path:` prefix is rejected with [`PathProtocolNotSupportedError`]
//!   (the `ERR_PNPM_PATH_IS_UNSUPPORTED_PROTOCOL` error).
//! - [`resolve_from_local_path`], claims a wanted dep purely by path
//!   shape (relative path, absolute path, drive letter, tarball
//!   filename). Bare-specifier dispatchers run this *after*
//!   [`resolve_from_local_scheme`] so scheme prefixes don't slip
//!   through.
//! - [`resolve_latest_from_local`], declines (returns
//!   `Ok(LatestInfo::default())`) for `link:` / `file:` /
//!   `workspace:` specs so they don't accidentally route to a
//!   named-registry alias named `link` / `file` / `workspace`.

pub use chain::{
    LocalPathResolver,
    LocalResolver,
    LocalSchemeResolver,
};
pub use directory_manifest::{
    LocalDirectory,
    LocalDirectoryUse,
    PublishingProjectSearch,
    WorkspaceProjectManifests,
    directory_name_manifest,
    local_directory_manifest,
};
pub use local_resolver::{
    LocalCurrentPkg,
    LocalFilesystemPolicy,
    LocalResolveResult,
    LocalResolverContext,
    LocalResolverOptions,
    LocalResolverUpdate,
    LocalSpecError,
    LocalTarballResolution,
    ResolveLocalError,
    resolve_from_local_path,
    resolve_from_local_scheme,
    resolve_latest_from_local,
};
pub use parse_bare_specifier::{
    PathProtocolNotSupportedError,
    WantedLocalDependency,
    linked_directory,
    local_file_path,
    local_path_save_specifier,
    local_spec_path,
    local_tarball_path,
    recorded_local_path,
};
pub use pnpm_local_spec::{
    is_local_filesystem_specifier,
    is_tarball_filename,
};

mod chain;
mod directory_manifest;
mod local_resolver;
mod parse_bare_specifier;

#[cfg(not(target_family = "wasm"))]
use home::home_dir;
#[cfg(target_family = "wasm")]
use pnpm_fs::home_dir;
