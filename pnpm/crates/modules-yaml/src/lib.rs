#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

//! Read and write pnpm's `node_modules/.modules.yaml` manifest.
//!
//! The manifest is stored at `<modules_dir>/.modules.yaml`, where
//! `modules_dir` is the path of a `node_modules` directory. The on-disk
//! format is JSON: writes emit [`serde_json::to_string_pretty`] output to
//! match pnpm exactly, and reads parse JSON first, falling back to a YAML
//! parser for manifests written by old pnpm versions.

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
use pipe_trait::Pipe;
use pnpm_diagnostics::miette::{
    self,
    Diagnostic,
};
use pnpm_fs::lexical_normalize;
use serde::{
    Deserialize,
    Serialize,
    de::DeserializeOwned,
};
use std::{
    collections::BTreeMap,
    io,
    iter,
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
///
/// This is the normalized shape: `ignoredBuilds` is widened from the on-disk
/// `DepPath[]` array to an in-memory set. Pacquet keeps the raw and
/// normalized shapes in a single struct: serde handles the
/// array↔[`IndexSet`] conversion at the [`Self::ignored_builds`]
/// field via [`IndexSet`]'s deduplicating `Deserialize` impl, so a
/// separate raw-shape type is not needed. `IndexSet` (insertion-ordered)
/// is chosen over `HashSet` / `BTreeSet` to match JavaScript `Set`'s
/// iteration semantics, the on-disk array order round-trips
/// byte-for-byte.
///
/// Every required field carries a `#[serde(default)]` so
/// legacy manifests written by older pnpm versions still deserialize;
/// the read path then fills in the modern shape from the legacy fields.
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
    /// Legacy: the v5-era flat alias map, kept for read-side
    /// compatibility. Replaced by [`Self::hoisted_dependencies`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hoisted_aliases: Option<BTreeMap<DepPath, Vec<String>>>,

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
        deserialize_with = "deserialize_layout_version",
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
    pub pruned_at: String,

    /// Legacy: the v5-era flag used to mean "hoist everything publicly."
    /// Replaced by [`Self::public_hoist_pattern`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shamefully_hoist: Option<bool>,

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

/// A lightweight version of [`Modules`] that skips deserializing the potentially
/// large `hoisted_dependencies` and `hoisted_locations` maps. Used during
/// the install fast path to check layout consistency without allocating massive
/// amounts of memory.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the node_modules/.modules.yaml format."
    )
)]
pub struct ModulesLayout {
    #[serde(default)]
    pub hoist_pattern: Option<Vec<String>>,
    #[serde(default)]
    pub included: IncludedDependencies,
    #[serde(default, deserialize_with = "deserialize_layout_version")]
    pub layout_version: Option<LayoutVersion>,
    #[serde(default)]
    pub node_linker: Option<NodeLinker>,
    #[serde(default)]
    pub package_manager: String,
    #[serde(default)]
    pub pending_builds: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_builds: Option<IndexSet<DepPath>>,
    #[serde(default)]
    pub pruned_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_hoist_pattern: Option<Vec<String>>,
    /// Legacy: the v5-era flag used to mean "hoist everything publicly."
    /// Needed by [`read_modules_layout`] to apply the same normalization as
    /// [`read_modules_manifest`] and avoid false-positive layout mismatches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shamefully_hoist: Option<bool>,
    #[serde(default)]
    pub skipped: Vec<String>,
    #[serde(default)]
    pub store_dir: String,
    #[serde(default)]
    pub virtual_store_dir: String,
    #[serde(default)]
    pub virtual_store_dir_max_length: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_builds: Option<BTreeMap<String, AllowBuildValue>>,
    /// See [`Modules::virtual_store_only`]. Read by the layout-drift
    /// check, which skips the hoist-pattern comparison when it is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_store_only: Option<bool>,
    /// See [`Modules::pending_skills`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_skills: Option<IndexSet<DepPath>>,
    /// See [`Modules::linked_skills`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_skills: Option<Vec<String>>,
    /// Whether approved skills await a target directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_unlinked_skills: Option<bool>,
    /// See [`Modules::rejected_by_strict_peers`].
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
///
/// The unit type carries no data: its existence is the value. It
/// serializes as the integer `5` and converts from `u32` only when the
/// on-disk value is exactly `5`. On [`Modules`] and [`ModulesLayout`] it
/// is wrapped in an [`Option`] whose `None` means "not the layout this
/// build emits", a missing field and an unsupported version read alike,
/// so an old layout rebuilds `node_modules` instead of making the whole
/// manifest unreadable.
///
/// The `#[serde(try_from = "u32", into = "u32")]` proxy lets us reuse
/// serde's number deserializer, while the [`TryFrom`] impl owns the
/// "is this version supported" decision and returns
/// [`UnsupportedLayoutVersionError`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct LayoutVersion;

impl LayoutVersion {
    /// The single layout version pacquet supports.
    const VALUE: u32 = 5;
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

/// Read `layoutVersion`, reporting any number that is not the version
/// this build supports as `None`, the same "layout predates this pnpm"
/// signal a missing field carries, which the caller reacts to by
/// rebuilding `node_modules`. Rejecting it at parse time instead would
/// make the whole manifest unreadable, and an unreadable manifest fails
/// the install. pnpm reads any number here too and defers the decision to
/// its own compatibility check.
///
/// The number is read as `f64` because that is the one JSON numeric type,
/// so `5` and `5.0` are the same version to pnpm and must be here too.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a whole number past `i64` saturates, which `u32::try_from` refuses as it would the original"
)]
fn deserialize_layout_version<'de, Deser>(
    deserializer: Deser,
) -> Result<Option<LayoutVersion>, Deser::Error>
where
    Deser: serde::Deserializer<'de>,
{
    Ok(Option::<f64>::deserialize(deserializer)?
        .filter(|found| found.fract() == 0.0)
        .and_then(|found| u32::try_from(found as i64).ok())
        .map(LayoutVersion::try_from)
        .and_then(Result::ok))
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

    #[display("Failed to parse {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_MODULES_YAML_PARSE_YAML))]
    ParseYaml { path: PathBuf, source: Box<serde_saphyr::Error> },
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

/// Parse the manifest as JSON first (the format every current pnpm writes),
/// falling back to the YAML parser for manifests written by old pnpm
/// versions. JSON parsing also accepts object keys longer than YAML's
/// 1,024-character simple-key limit, which long dependency paths can exceed.
fn deserialize_modules<Manifest>(content: &str) -> Result<Manifest, serde_saphyr::Error>
where
    Manifest: DeserializeOwned,
{
    match serde_json::from_str(content) {
        Ok(manifest) => Ok(manifest),
        Err(_) => serde_saphyr::from_str(content),
    }
}

/// Read `<modules_dir>/.modules.yaml` and return the normalized manifest.
///
/// Returns `Ok(None)` when the file does not exist or contains a YAML
/// `null` document.
///
/// Production callers turbofish [`Host`]: `read_modules_manifest::<Host>(dir)`.
pub fn read_modules_manifest<Sys>(modules_dir: &Path) -> Result<Option<Modules>, ReadModulesError>
where
    Sys: FsReadToString + Clock,
{
    let manifest_path = modules_dir.join(MODULES_FILENAME);
    let content = match Sys::read_to_string(&manifest_path) {
        Ok(content) => content,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ReadModulesError::ReadFile { path: manifest_path, source });
        }
    };
    let parsed: Option<Modules> = content
        .pipe_as_ref(deserialize_modules)
        .map_err(|source| ReadModulesError::ParseYaml {
            path: manifest_path.clone(),
            source: Box::new(source),
        })?;
    let Some(mut manifest) = parsed else { return Ok(None) };
    apply_legacy_shamefully_hoist(&mut manifest);
    resolve_virtual_store_dir(&mut manifest, modules_dir);
    if manifest.pruned_at.is_empty() {
        manifest.pruned_at = httpdate::fmt_http_date(Sys::now());
    }
    if manifest.virtual_store_dir_max_length == 0 {
        manifest.virtual_store_dir_max_length = DEFAULT_VIRTUAL_STORE_DIR_MAX_LENGTH;
    }
    Ok(Some(manifest))
}

/// Reads the manifest into the lightweight [`ModulesLayout`] struct, skipping
/// large maps like `hoisted_dependencies` and `hoisted_locations`.
pub fn read_modules_layout<Sys>(
    modules_dir: &Path,
) -> Result<Option<ModulesLayout>, ReadModulesError>
where
    Sys: FsReadToString + Clock,
{
    let manifest_path = modules_dir.join(MODULES_FILENAME);
    let content = match Sys::read_to_string(&manifest_path) {
        Ok(content) => content,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ReadModulesError::ReadFile { path: manifest_path, source });
        }
    };
    let parsed: Option<ModulesLayout> = content
        .pipe_as_ref(deserialize_modules)
        .map_err(|source| ReadModulesError::ParseYaml {
            path: manifest_path.clone(),
            source: Box::new(source),
        })?;
    let Some(mut manifest) = parsed else { return Ok(None) };

    normalize_modules_layout::<Sys>(&mut manifest, modules_dir);
    Ok(Some(manifest))
}

/// Fill in what a stored layout leaves to its reader: the legacy
/// `shamefully_hoist` flag becomes a public-hoist pattern, the virtual store
/// directory is resolved against the modules directory, and the prune stamp
/// and length cap take their defaults.
fn normalize_modules_layout<Sys: Clock>(manifest: &mut ModulesLayout, modules_dir: &Path) {
    if let Some(shamefully_hoist) = manifest.shamefully_hoist
        && manifest.public_hoist_pattern.is_none()
    {
        manifest.public_hoist_pattern =
            Some(if shamefully_hoist { vec!["*".to_string()] } else { Vec::new() });
    }

    let stored_path = Path::new(&manifest.virtual_store_dir);
    let resolved = match (manifest.virtual_store_dir.is_empty(), stored_path.is_absolute()) {
        (true, _) => modules_dir.join(".pnpm"),
        (false, true) => stored_path.to_path_buf(),
        (false, false) => lexical_normalize(&modules_dir.join(stored_path)),
    };
    manifest.virtual_store_dir = resolved.display().to_string();

    if manifest.pruned_at.is_empty() {
        manifest.pruned_at = httpdate::fmt_http_date(Sys::now());
    }
    if manifest.virtual_store_dir_max_length == 0 {
        manifest.virtual_store_dir_max_length = DEFAULT_VIRTUAL_STORE_DIR_MAX_LENGTH;
    }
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
    drop_legacy_hoisted_aliases_when_unreferenced(&mut manifest);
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

/// Translate the legacy `shamefullyHoist` and `hoistedAliases` fields into
/// the modern `publicHoistPattern` and `hoistedDependencies` shapes.
fn apply_legacy_shamefully_hoist(manifest: &mut Modules) {
    let Some(shamefully_hoist) = manifest.shamefully_hoist else {
        return;
    };
    let kind = if shamefully_hoist { HoistKind::Public } else { HoistKind::Private };
    match (&manifest.public_hoist_pattern, shamefully_hoist) {
        (None, false) => manifest.public_hoist_pattern = Some(Vec::new()),
        (None, true) => manifest.public_hoist_pattern = Some(vec!["*".to_string()]),
        (Some(_), _) => {}
    }
    if manifest.hoisted_dependencies.is_empty()
        && let Some(aliases_by_path) = &manifest.hoisted_aliases
    {
        manifest.hoisted_dependencies = aliases_by_path
            .iter()
            .map(|(dep_path, alias_names)| {
                let entry = alias_names
                    .iter()
                    .cloned()
                    .zip(iter::repeat(kind))
                    .collect();
                (dep_path.clone().into(), entry)
            })
            .collect();
    }
}

/// Drop the legacy `hoistedAliases` field on write when neither hoist
/// pattern is present.
fn drop_legacy_hoisted_aliases_when_unreferenced(manifest: &mut Modules) {
    if manifest.hoist_pattern.is_none() && manifest.public_hoist_pattern.is_none() {
        manifest.hoisted_aliases = None;
    }
}
