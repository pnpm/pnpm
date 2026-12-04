use std::{
    collections::HashMap,
    path::PathBuf,
};

/// The manifest `pnpm deploy` installs each workspace package with, keyed by
/// the package's canonical source directory.
pub type DeployedManifests = HashMap<PathBuf, DeployedManifest>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeployedManifest {
    /// The file holding the package's published manifest, which replaces its
    /// own `package.json`.
    Published(PathBuf),
    /// The package keeps its own `package.json`, because its published form
    /// could not be built.
    Unpublishable { reason: String },
}
