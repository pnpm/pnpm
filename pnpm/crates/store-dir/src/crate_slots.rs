//! Cargo packages in the store, at `<store_dir>/crates/<name>/<version>/<slot>`.
//!
//! - A Cargo workspace links the slots it uses from its
//!   [`CARGO_REGISTRY_LINK_DIR`] and [`CARGO_GIT_LINK_DIR`].
//! - An install registers the workspace in [`StoreDir::cargo_workspaces`], a
//!   registry of its own: the npm project registry's mark walks every
//!   directory of a project, and a Cargo `target` directory is large.
//! - `store prune` removes a slot that no registered workspace links, but only
//!   a slot that has a created record (see [`record_created_crate_slot`]).

use crate::{
    RegisterProjectError,
    StoreDir,
    project_registry::register_in,
};
use std::{
    ffi::OsString,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// The directory, relative to a Cargo workspace root, that links the
/// registry crates the workspace uses.
pub const CARGO_REGISTRY_LINK_DIR: [&str; 3] = [".pnpm", "crates", "crates-io"];

/// The directory, relative to a Cargo workspace root, that links the git
/// packages the workspace uses.
pub const CARGO_GIT_LINK_DIR: [&str; 3] = [".pnpm", "crates", "git"];

/// The file name suffix of a slot's created record, which sits beside the slot.
const CREATED_RECORD_SUFFIX: &str = ".created";

/// The file in a crate tool's directory (`<store_dir>/crate-tools/<key>`) that
/// names its current build generation.
pub const CRATE_TOOL_CURRENT_FILE: &str = "current";

/// The marker file in a crate tool's directory that records an install used it
/// since the last `store prune`.
pub(crate) const CRATE_TOOL_USED_FILE: &str = "used";

impl StoreDir {
    /// The directory of the Cargo package slots.
    pub fn crates(&self) -> PathBuf {
        self.root().join("crates")
    }

    /// The builds of the `crate:` tools of projects, one directory each.
    pub fn crate_tools(&self) -> PathBuf {
        self.root().join("crate-tools")
    }

    /// The registry of the Cargo workspaces installed from the store.
    pub fn cargo_workspaces(&self) -> PathBuf {
        self.root().join("cargo-workspaces")
    }
}

/// Register the Cargo workspace at `root` in [`StoreDir::cargo_workspaces`].
pub fn register_cargo_workspace(
    store_dir: &StoreDir,
    root: &Path,
) -> Result<(), RegisterProjectError> {
    register_in(&store_dir.cargo_workspaces(), root)
}

/// Record that an install of a registered workspace created `slot`.
///
/// An older pnpm linked slots without registering the workspace. A slot that
/// existed before the install may be linked by such a workspace, which
/// `store prune` cannot find, so only a slot the install created gets this
/// record. `store prune` keeps a slot without it.
pub fn record_created_crate_slot(slot: &Path) -> io::Result<()> {
    let record = created_record_path(slot);
    if let Some(parent) = record.parent() {
        fs::create_dir_all(parent)?;
    }
    create_marker_file(&record)
}

/// Record that an install used the crate tool directory `tool_dir` since the
/// last `store prune`.
pub fn mark_crate_tool_used(tool_dir: &Path) -> io::Result<()> {
    create_marker_file(&tool_dir.join(CRATE_TOOL_USED_FILE))
}

/// The generation directory name that [`CRATE_TOOL_CURRENT_FILE`] in `tool_dir`
/// points to, if it is a single normal path component.
#[must_use]
pub fn current_crate_tool_generation(tool_dir: &Path) -> Option<OsString> {
    read_current_crate_tool_generation(tool_dir).ok().flatten()
}

/// Read the generation directory name that [`CRATE_TOOL_CURRENT_FILE`] in
/// `tool_dir` points to, returning `Ok(None)` when the pointer file is missing
/// or does not name a single normal path component.
pub(crate) fn read_current_crate_tool_generation(tool_dir: &Path) -> io::Result<Option<OsString>> {
    let name = match fs::read_to_string(tool_dir.join(CRATE_TOOL_CURRENT_FILE)) {
        Ok(name) => name,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut components = Path::new(name.trim()).components();
    let (Some(std::path::Component::Normal(name)), None) = (components.next(), components.next())
    else {
        return Ok(None);
    };
    Ok(Some(name.to_os_string()))
}

pub(crate) fn create_marker_file(path: &Path) -> io::Result<()> {
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

fn created_record_path(slot: &Path) -> PathBuf {
    let mut name = slot
        .file_name()
        .map(OsString::from)
        .unwrap_or_default();
    name.push(CREATED_RECORD_SUFFIX);
    slot.with_file_name(name)
}

/// The slot whose created record is at `record`, or `None` when `record` is
/// not one.
pub(crate) fn slot_of_created_record(record: &Path) -> Option<PathBuf> {
    let name = record.file_name()?.to_str()?;
    let slot = name.strip_suffix(CREATED_RECORD_SUFFIX)?;
    Some(record.with_file_name(slot))
}
