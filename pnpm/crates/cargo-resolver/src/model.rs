use semver::{
    Version,
    VersionReq,
};
use serde::Deserialize;
use std::{
    borrow::Cow,
    collections::{
        BTreeMap,
        BTreeSet,
    },
    fmt,
};

#[derive(Debug, Deserialize)]
pub(crate) struct CargoMetadata {
    pub(crate) packages: Vec<MetadataPackage>,
    pub(crate) workspace_members: BTreeSet<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MetadataPackage {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) version: Version,
    pub(crate) dependencies: Vec<MetadataDependency>,
    #[serde(default)]
    pub(crate) features: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub(crate) manifest_path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MetadataDependency {
    pub(crate) name: String,
    #[serde(flatten)]
    pub(crate) origin: DependencyOrigin,
    pub(crate) req: VersionReq,
    #[serde(default)]
    pub(crate) kind: DependencyKind,
    #[serde(default)]
    pub(crate) rename: Option<String>,
    #[serde(default)]
    pub(crate) optional: bool,
    #[serde(default = "default_true")]
    pub(crate) uses_default_features: bool,
    #[serde(default)]
    pub(crate) features: Vec<String>,
}

/// Where a dependency comes from: a registry or git `source`, or, for a path
/// dependency, no source and the `path` of its directory.
#[derive(Debug, Deserialize)]
pub(crate) struct DependencyOrigin {
    pub(crate) source: Option<String>,
    #[serde(default)]
    pub(crate) path: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct RegistryVersion {
    pub(crate) version: Version,
    pub(crate) dependencies: Vec<RegistryDependency>,
    pub(crate) features: BTreeMap<String, Vec<String>>,
    pub(crate) checksum: String,
    pub(crate) yanked: bool,
    pub(crate) pubtime: Option<jiff::Timestamp>,
}

#[derive(Debug, Clone)]
pub(crate) struct RegistryDependency {
    pub(crate) alias: String,
    pub(crate) name: String,
    pub(crate) requirement: VersionReq,
    pub(crate) kind: DependencyKind,
    pub(crate) registry: Option<String>,
    pub(crate) optional: bool,
    pub(crate) default_features: bool,
    pub(crate) features: BTreeSet<String>,
}

impl RegistryDependency {
    pub(crate) fn feature_selection(&self) -> FeatureSelection {
        FeatureSelection {
            default_features: self.default_features,
            features: self.features.clone(),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct FeatureSelection {
    pub(crate) default_features: bool,
    pub(crate) features: BTreeSet<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DependencyKind {
    #[default]
    Normal,
    Dev,
    Build,
    Unknown,
}

impl DependencyKind {
    pub(crate) fn from_raw(kind: Option<&str>) -> Self {
        match kind {
            None | Some("normal") => Self::Normal,
            Some("dev") => Self::Dev,
            Some("build") => Self::Build,
            Some(_) => Self::Unknown,
        }
    }
}

impl<'de> Deserialize<'de> for DependencyKind {
    fn deserialize<Deserializer>(deserializer: Deserializer) -> Result<Self, Deserializer::Error>
    where
        Deserializer: serde::Deserializer<'de>,
    {
        let kind = Option::<Cow<'de, str>>::deserialize(deserializer)?;
        Ok(Self::from_raw(kind.as_deref()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum PackageKey {
    Root,
    Registry {
        name: String,
        compatibility: String,
    },
    /// A requirement met on more than one compatibility line. Its versions
    /// stand for those lines, each depending on the line it names, so the
    /// solver can try the newest and backtrack to an older one.
    ///
    /// The features are part of the key: two dependencies asking the same
    /// crate for different features may need different lines, and a version
    /// that suits both still unifies them, because both choices lead to the
    /// same line package.
    Requirement {
        name: String,
        requirement: String,
        default_features: bool,
        features: Vec<String>,
    },
    /// A dependency nothing in the index meets. Nothing is ever registered
    /// under it, so the solver finds no version to pick.
    Unsatisfiable {
        name: String,
        requirement: String,
    },
}

impl fmt::Display for PackageKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root => formatter.write_str("pnpm Cargo workspace"),
            Self::Registry { name, compatibility } => write!(formatter, "{name}@{compatibility}"),
            Self::Requirement { name, requirement, .. } => {
                write!(formatter, "{name} {requirement}")
            }
            Self::Unsatisfiable { name, requirement } => {
                write!(formatter, "{name} {requirement} (no version available)")
            }
        }
    }
}

/// Error returned when cooperative cancellation aborts Cargo discovery or resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelError;

impl fmt::Display for CancelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Cargo resolution cancelled")
    }
}

impl std::error::Error for CancelError {}

impl miette::Diagnostic for CancelError {}

/// Whether a dependency declared with `requirement` and `source` accepts
/// `version`.
///
/// A path (`None`) or git (`git+…`) dependency declared without a version
/// appears in `cargo metadata` as `*`. Cargo accepts any version for it,
/// prereleases included, while semver's `*` rejects prereleases. A registry
/// `*` is a requirement the manifest spells out, so it keeps semver's rule.
pub(crate) fn accepts_declared_version(
    requirement: &VersionReq,
    source: Option<&str>,
    version: &Version,
) -> bool {
    let unversioned =
        *requirement == VersionReq::STAR && source.is_none_or(|source| source.starts_with("git+"));
    unversioned || requirement.matches(version)
}

pub(crate) fn ensure_not_cancelled(
    should_cancel: &(dyn Fn() -> bool + Send + Sync),
) -> miette::Result<()> {
    if should_cancel() { Err(CancelError.into()) } else { Ok(()) }
}

const fn default_true() -> bool {
    true
}
