use std::{
    ffi::OsString,
    path::PathBuf,
};

/// When a shim puts the target's own `node_modules` directories on
/// `NODE_PATH`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum OwnNodePaths {
    /// Only alongside a project modules directory or
    /// [`LinkBinsOptions::extra_node_paths`].
    #[default]
    WithExtras,
    /// Even with neither, for a shim that must not name the installing
    /// project but still extends `NODE_PATH`.
    Always,
}

/// What the linker has to know of a project modules directory that is not
/// named `node_modules`.
#[derive(Debug, Default, Clone)]
pub struct CustomModulesDir {
    /// The name of the directory when `extendNodePath` is on. Bins linked
    /// into the `.bin` of a directory with this name get that directory
    /// first on `NODE_PATH`: Node only looks for packages in `node_modules`
    /// directories, so a tool installed there could not otherwise load the
    /// project's other packages, such as its plugins, ahead of its own.
    pub name_on_node_path: Option<OsString>,
    /// The directory when pnpm installs packages into it: the root's custom
    /// `modulesDir` under the hoisted linker. Bin targets inside it get
    /// their executable bits the way targets under `node_modules` do.
    pub installed: Option<PathBuf>,
}

/// Options shared by every bin one linking call writes, pnpm's
/// `LinkBinOptions`.
#[derive(Debug, Default, Clone)]
pub struct LinkBinsOptions {
    /// Compare full shim contents after replacing a target's interpreter or native binary.
    pub force: bool,
    /// Windows shims in a shared package can be invoked through a project
    /// junction. A target outside the package must use its physical path.
    pub shared_package_shims: bool,
    /// pnpm's `extraNodePaths`; see [`super::link_bins_of_packages`].
    pub extra_node_paths: Vec<String>,
    pub own_node_paths: OwnNodePaths,
    /// pnpm's `preferSymlinkedExecutables`: on Unix, materialize each
    /// bin as a relative symlink to the target file instead of a shell
    /// shim. Inert on Windows, where bins always get shims. The node
    /// runtime binary is symlinked regardless of this setting.
    pub prefer_symlinked_executables: bool,
    /// Bins written inside this directory name the paths inside it relative
    /// to themselves: the shim target marker, the shim `NODE_PATH` entries,
    /// and the node runtime symlink. `None` writes absolute paths. Inert on
    /// Windows.
    pub relocatable_root: Option<PathBuf>,
    pub custom_modules_dir: CustomModulesDir,
    /// The pnpm executable. On Windows, a bin whose target is an `.exe` gets
    /// an `.exe` of its own beside its shims, which is a hard link of this
    /// executable unless the target is the only file of its package. `None`
    /// writes and removes no `.exe`, for a caller that is not that
    /// executable or a bin directory that holds native shims of its own.
    pub native_shim_source: Option<PathBuf>,
}
