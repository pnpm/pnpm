#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

//! Read and write pnpm's `node_modules/.modules.yaml` manifest.

pub use capabilities::{
    Clock,
    FsCreateDirAll,
    FsReadToString,
    FsWrite,
    Host,
};
pub use hoisted_dir::hoisted_dir;

use derive_more::{
    Display,
    Error,
    From,
    Into,
};
use indexmap::{
    IndexMap,
    IndexSet,
};

use pnpm_diagnostics::miette::{
    self,
    Diagnostic,
};
use pnpm_fs::lexical_normalize;
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    collections::BTreeMap,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Filename of the modules manifest inside `node_modules/`.
///
/// The leading dot is required because `npm shrinkwrap` would otherwise
/// treat the file as an extraneous package.
pub const MODULES_FILENAME: &str = ".modules.yaml";

/// Default value for the `virtualStoreDirMaxLength` field.
pub const DEFAULT_VIRTUAL_STORE_DIR_MAX_LENGTH: u64 = 120;

mod capabilities;
mod hoisted_dir;

/// Newtype wrapper around a dependency-path string.
///
/// [`DepPath`] is a branded string: every construction site is unvalidated, so
/// there are no validating constructors. The brand exists purely to stop a
/// plain `string` from being assigned where a [`DepPath`] is expected at
/// compile time. No validation runs at construction, and
/// `#[serde(transparent)]` makes the wire format identical to `String` so a
/// [`DepPath`] round-trips through JSON / YAML the same way a plain string
/// does.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, From, Into,
)]
#[serde(transparent)]
pub struct DepPath(String);

impl DepPath {
    #[inline]
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Typed view of a `node_modules/.modules.yaml` manifest.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the node_modules/.modules.yaml format."
    )
)]
pub struct Modules {
    /// `HoistedDependencies` is keyed by `DepPath | ProjectId`. Pacquet keeps
    /// the key as [`String`] because [`DepPath`] and `ProjectId` share the
    /// same underlying type with no validation, so the union cannot be
    /// disambiguated statically; the [`String`] type faithfully represents
    /// that union.
    #[serde(default)]
    pub hoisted_dependencies: IndexMap<String, IndexMap<String, HoistKind>>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hoist_pattern: Option<Vec<String>>,

    #[serde(default)]
    pub included: IncludedDependencies,

    #[serde(
        default,
        deserialize_with = "read_layout_version",
        skip_serializing_if = "Option::is_none"
    )]
    pub layout_version: Option<LayoutVersion>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_linker: Option<NodeLinker>,

    #[serde(default)]
    pub package_manager: String,

    #[serde(default)]
    pub pending_builds: Vec<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_builds: Option<IndexSet<DepPath>>,

    #[serde(default)]
    /// Seconds since the Unix epoch.
    #[serde(rename = "prunedAtSeconds")]
    pub pruned_at: u64,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_hoist_pattern: Option<Vec<String>>,

    #[serde(default)]
    pub skipped: Vec<String>,

    #[serde(default)]
    pub store_dir: String,

    #[serde(default)]
    pub virtual_store_dir: String,

    #[serde(default)]
    pub virtual_store_dir_max_length: u64,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub injected_deps: Option<BTreeMap<String, Vec<String>>>,

    /// Per-depPath list of lockfile-relative directory paths where
    /// the package was placed under `nodeLinker: hoisted`. Required
    /// by rebuild (which throws `MISSING_HOISTED_LOCATIONS` when
    /// absent) and consulted by the hoisted dep-graph's skip-fetch
    /// optimization to decide whether the package is already on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hoisted_locations: Option<BTreeMap<String, Vec<String>>>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_builds: Option<BTreeMap<String, AllowBuildValue>>,

    /// `true` when this modules directory was populated by a
    /// `virtualStoreOnly` install (`pnpm fetch`). Such an install
    /// records empty hoist patterns because it did no hoisting, so the
    /// next ordinary install must finish the linking rather than read
    /// the pattern mismatch as drift and purge. Omitted when false,
    /// matching pnpm's delete-when-falsy encoding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_store_only: Option<bool>,

    /// The direct dependencies whose agent skills await approval, as
    /// peer-free depPaths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_skills: Option<IndexSet<DepPath>>,

    /// The agent skill entries pnpm linked, as `/`-separated paths
    /// relative to the workspace root, or absolute when outside it. An
    /// install prunes only these, so an entry pnpm did not write is never
    /// removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_skills: Option<Vec<String>>,
    /// Whether approved skills await a target directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_unlinked_skills: Option<bool>,
    /// Whether `strictPeerDependencies` rejected the tree this install
    /// linked. The current lockfile records that tree, but must not stand
    /// in for a missing `pnpm-lock.yaml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_by_strict_peers: Option<bool>,
}

/// Which dependency groups the install pipeline included.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncludedDependencies {
    #[serde(default)]
    pub dependencies: bool,
    #[serde(default)]
    pub dev_dependencies: bool,
    #[serde(default)]
    pub optional_dependencies: bool,
}

impl IncludedDependencies {
    /// Whether at least one dependency group is left out.
    #[must_use]
    pub fn excludes_a_group(self) -> bool {
        !(self.dependencies && self.dev_dependencies && self.optional_dependencies)
    }

    /// Whether a project's own `optionalDependencies` are included. They
    /// install with its production dependencies, so `--dev` leaves them
    /// out while it still installs the optional dependencies of packages.
    #[must_use]
    pub fn includes_project_optional_dependencies(self) -> bool {
        self.dependencies && self.optional_dependencies
    }
}

/// Linker variant the install pipeline used. The string variants match
/// pnpm's runtime values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeLinker {
    Hoisted,
    Isolated,
    Pnp,
    Loaded,
}

/// Pinned identifier for the `node_modules` layout pacquet emits.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct LayoutVersion;

impl LayoutVersion {
    /// The single layout version pacquet supports.
    const VALUE: u32 = 6;
}

impl From<LayoutVersion> for u32 {
    fn from(_: LayoutVersion) -> u32 {
        LayoutVersion::VALUE
    }
}

impl TryFrom<u32> for LayoutVersion {
    type Error = UnsupportedLayoutVersionError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        if value == LayoutVersion::VALUE {
            Ok(Self)
        } else {
            Err(UnsupportedLayoutVersionError { found: value })
        }
    }
}

/// An incompatible layout takes the install's guarded rebuild path.
fn read_layout_version<'de, Deser: serde::Deserializer<'de>>(
    deserializer: Deser,
) -> Result<Option<LayoutVersion>, Deser::Error> {
    let version = Option::<serde_json::Number>::deserialize(deserializer)?;
    Ok(version
        .and_then(|number| number.as_u64())
        .filter(|number| *number == u64::from(LayoutVersion::VALUE))
        .map(|_| LayoutVersion))
}

/// Returned by [`LayoutVersion::try_from`] when the on-disk `layoutVersion`
/// is not the one pacquet supports.
#[derive(Debug, Display, Error)]
#[display(
    "Unsupported layout version {found}; this build of pnpm only supports layout version {}",
    LayoutVersion::VALUE
)]
pub struct UnsupportedLayoutVersionError {
    pub found: u32,
}

/// Per-alias visibility selected by the legacy `shamefullyHoist` flag.
/// Serializes as `"public"` or `"private"` to match the JSON shape pnpm
/// stores in `hoistedDependencies`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HoistKind {
    Public,
    Private,
}

/// Value stored under an [`Modules::allow_builds`] entry. pnpm
/// allows either a boolean toggle or a string allowlist label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AllowBuildValue {
    Bool(bool),
    String(String),
}

/// Error returned by [`read_modules_manifest`].
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum ReadModulesError {
    #[display("Failed to read {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_MODULES_YAML_READ_IO))]
    ReadFile { path: PathBuf, source: io::Error },

    #[display("Cannot read {path:?}. Recreate node_modules and run pnpm install. {source}")]
    #[diagnostic(code(ERR_PNPM_MODULES_RECREATE))]
    Recreate { path: PathBuf, source: serde_json::Error },
}

/// Error returned by [`write_modules_manifest`].
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum WriteModulesError {
    #[display("Failed to create directory {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_MODULES_YAML_CREATE_DIR))]
    CreateDir { path: PathBuf, source: io::Error },

    #[display("Failed to serialize manifest: {_0}")]
    #[diagnostic(code(ERR_PNPM_MODULES_YAML_SERIALIZE_JSON))]
    SerializeJson(serde_json::Error),

    #[display("Failed to write {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_MODULES_YAML_WRITE_IO))]
    WriteFile { path: PathBuf, source: io::Error },
}

/// Build and skill checks on unchanged installs skip the per-package hoist maps.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepeatInstallState {
    #[serde(default)]
    pub pending_builds: Vec<String>,
    pub ignored_builds: Option<IndexSet<DepPath>>,
    pub linked_skills: Option<Vec<String>>,
    pub has_unlinked_skills: Option<bool>,
}

pub fn read_repeat_install_state<Sys: FsReadToString>(
    modules_dir: &Path,
) -> Result<Option<RepeatInstallState>, ReadModulesError> {
    read_document::<Sys, RepeatInstallState>(modules_dir)
}

fn read_document<Sys: FsReadToString, Document: serde::de::DeserializeOwned>(
    modules_dir: &Path,
) -> Result<Option<Document>, ReadModulesError> {
    let manifest_path = modules_dir.join(MODULES_FILENAME);
    let content = match Sys::read_to_string(&manifest_path) {
        Ok(content) => content,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ReadModulesError::ReadFile { path: manifest_path, source });
        }
    };
    serde_json::from_str(&content)
        .map_err(|source| ReadModulesError::Recreate { path: manifest_path, source })
}

pub fn read_modules_manifest<Sys>(modules_dir: &Path) -> Result<Option<Modules>, ReadModulesError>
where
    Sys: FsReadToString,
{
    let parsed = read_document::<Sys, Modules>(modules_dir)?;
    let Some(mut manifest) = parsed else { return Ok(None) };
    resolve_virtual_store_dir(&mut manifest, modules_dir);
    if manifest.virtual_store_dir_max_length == 0 {
        manifest.virtual_store_dir_max_length = DEFAULT_VIRTUAL_STORE_DIR_MAX_LENGTH;
    }
    Ok(Some(manifest))
}

/// Write `manifest` to `<modules_dir>/.modules.yaml`, creating `modules_dir`
/// if it does not already exist.
///
/// Production callers turbofish [`Host`]: `write_modules_manifest::<Host>(dir, m)`.
pub fn write_modules_manifest<Sys>(
    modules_dir: &Path,
    mut manifest: Modules,
) -> Result<(), WriteModulesError>
where
    Sys: FsCreateDirAll + FsWrite,
{
    manifest.skipped.sort();

    // Junctions on Windows break when the project moves, so the absolute
    // path is intentionally preserved there.
    if !cfg!(windows) {
        rewrite_virtual_store_dir_relative(&mut manifest, modules_dir);
    }
    let serialized =
        serde_json::to_string_pretty(&manifest).map_err(WriteModulesError::SerializeJson)?;
    Sys::create_dir_all(modules_dir)
        .map_err(|source| WriteModulesError::CreateDir {
            path: modules_dir.to_path_buf(),
            source,
        })?;
    let manifest_path = modules_dir.join(MODULES_FILENAME);
    Sys::write(&manifest_path, serialized.as_bytes())
        .map_err(|source| WriteModulesError::WriteFile { path: manifest_path, source })
}

/// When `virtualStoreDir` is missing, default to `modules_dir/.pnpm`. When
/// it is relative, resolve it against `modules_dir`.
fn resolve_virtual_store_dir(manifest: &mut Modules, modules_dir: &Path) {
    let stored_path = Path::new(&manifest.virtual_store_dir);
    let resolved = match (manifest.virtual_store_dir.is_empty(), stored_path.is_absolute()) {
        (true, _) => modules_dir.join(".pnpm"),
        (false, true) => stored_path.to_path_buf(),
        // Lexically normalize so the joined path collapses `..`
        // segments. Node's `path.join` does this; Rust's
        // [`PathBuf::join`] does not. Without normalization a stored
        // relative path like `../../Users/.../store/v11/links` joined
        // with `<workspace>/node_modules` round-trips as
        // `<workspace>/node_modules/../../Users/...`, which never byte-
        // matches the config's `virtual_store_dir()`, and
        // [`crate::Install`]'s no-op short-circuit relies on that
        // equality to skip materialization on a clean install.
        (false, false) => lexical_normalize(&modules_dir.join(stored_path)),
    };
    manifest.virtual_store_dir = resolved.to_string_lossy().into_owned();
}

/// Store `virtualStoreDir` relative to `modules_dir`, falling back to the
/// original value when no relative form exists. This is the
/// `path.relative(modulesDir, virtualStoreDir)` of the manifest's
/// `virtualStoreDir`.
///
/// `pathdiff::diff_paths` is the Rust-side equivalent of Node's
/// `path.relative` (i.e. it produces `..` segments for non-descendant
/// targets); plain `Path::strip_prefix` would only handle descendants
/// and leave sibling/parent absolute paths untouched, which would
/// diverge from Node's `path.relative` output.
fn rewrite_virtual_store_dir_relative(manifest: &mut Modules, modules_dir: &Path) {
    let stored_path = Path::new(&manifest.virtual_store_dir);
    let relative =
        pathdiff::diff_paths(stored_path, modules_dir).unwrap_or_else(|| stored_path.to_path_buf());
    manifest.virtual_store_dir = relative.to_string_lossy().into_owned();
}
