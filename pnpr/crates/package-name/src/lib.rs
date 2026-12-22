pub use archive_paths::ArchivePaths;
pub use pnpm_package_name::{
    PythonNameError,
    canonicalize_python_name,
};

use derive_more::{
    Display,
    Error,
};
use pnpr_error::RegistryError;
use serde::{
    Deserialize,
    Serialize,
};
use std::fmt;
use strum::{
    EnumIter,
    IntoEnumIterator as _,
};

mod archive_paths;

/// The protocol whose naming rules a registry surface follows.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    EnumIter,
)]
#[serde(rename_all = "lowercase")]
pub enum Ecosystem {
    #[default]
    Npm,
    Cargo,
    Pypi,
    Oci,
    Maven,
    /// Files mirrored from a download server, such as runtime archives.
    /// Upstream-only: nothing is published to it.
    Files,
}

impl Ecosystem {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Ecosystem::Npm => "npm",
            Ecosystem::Cargo => "cargo",
            Ecosystem::Pypi => "pypi",
            Ecosystem::Oci => "oci",
            Ecosystem::Maven => "maven",
            Ecosystem::Files => "files",
        }
    }

    /// Every ecosystem pnpr can serve.
    pub fn all() -> impl Iterator<Item = Self> {
        Self::iter()
    }

    /// Whether a hosted registry can serve this ecosystem.
    #[must_use]
    pub const fn hostable(self) -> bool {
        !matches!(self, Self::Files)
    }

    /// Every ecosystem a hosted registry can serve.
    pub fn hostable_all() -> impl Iterator<Item = Self> {
        Self::all().filter(|ecosystem| ecosystem.hostable())
    }

    /// The path this ecosystem's endpoints sit under, whatever else the
    /// server is configured with. Every URL pnpr writes about itself and every
    /// route it mounts starts here.
    #[must_use]
    pub fn base_path(self) -> String {
        format!("/{self}")
    }
}

impl fmt::Display for Ecosystem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub const MAX_CRATE_NAME_LEN: usize = 64;

#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum CrateNameError {
    #[display("crate name must not be empty")]
    Empty,
    #[display("crate name {name:?} is longer than {MAX_CRATE_NAME_LEN} characters")]
    TooLong { name: String },
    #[display("crate name {name:?} must start with a letter or `_`")]
    InvalidStart { name: String },
    #[display("crate name {name:?} may only contain ASCII letters, digits, `-` and `_`")]
    InvalidCharacter { name: String },
}

/// The OCI distribution spec's limit on a whole repository name.
pub const MAX_OCI_NAME_LEN: usize = 255;

/// The maximum length of a Maven `<groupId>/<artifactId>` package name.
pub const MAX_MAVEN_NAME_LEN: usize = 255;

#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum MavenNameError {
    #[display("Maven coordinate must not be empty")]
    Empty,
    #[display("Maven coordinate {name:?} is longer than {MAX_MAVEN_NAME_LEN} characters")]
    TooLong { name: String },
    #[display("Maven coordinate {name:?} must be `<groupId>/<artifactId>`")]
    MissingSeparator { name: String },
    #[display("Maven coordinate {name:?} must contain only one `/` between groupId and artifactId")]
    ExtraSeparator { name: String },
    #[display("Maven groupId {group_id:?} is not valid")]
    InvalidGroupId { group_id: String },
    #[display("Maven artifactId {artifact_id:?} is not valid")]
    InvalidArtifactId { artifact_id: String },
}

#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum OciNameError {
    #[display("image name must not be empty")]
    Empty,
    #[display("image name {name:?} is longer than {MAX_OCI_NAME_LEN} characters")]
    TooLong { name: String },
    #[display("image name {name:?} has an empty path component")]
    EmptyComponent { name: String },
    #[display("image name component {component:?} must start and end with a letter or digit")]
    ComponentBoundary { component: String },
    #[display(
        "image name component {component:?} may only contain letters, digits, `.`, `_` and `-`"
    )]
    InvalidCharacter { component: String },
    #[display(
        "image name component {component:?} may only join alphanumeric runs with `.`, `_`, `__`, or `-`"
    )]
    ComponentSeparator { component: String },
}

/// The canonical name of an npm package, Cargo crate, Python project, OCI
/// image repository, or Maven coordinate.
/// Construction applies the ecosystem's normalization and validation before
/// the name can be used as a storage or cache key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CanonicalPackageName {
    raw: String,
    /// The unscoped portion, for `@scope/name` and `namespace/image` this is
    /// the last component, for `name` this is the whole thing. Used to
    /// validate tarball filenames, which are always `<basename>-<version>.tgz`.
    basename: String,
    ecosystem: Ecosystem,
}

impl CanonicalPackageName {
    /// Create a canonical name directly from an already-stored name without
    /// re-parsing it against a specific ecosystem grammar.
    #[must_use]
    pub fn from_stored(raw: &str, ecosystem: Ecosystem) -> Self {
        let basename = raw
            .rsplit_once('/')
            .map_or(raw, |(_, last)| last)
            .to_string();
        Self { raw: raw.to_string(), basename, ecosystem }
    }

    pub fn parse(raw: &str, ecosystem: Ecosystem) -> Result<Self, RegistryError> {
        let canonical = match ecosystem {
            Ecosystem::Npm | Ecosystem::Files => raw.to_string(),
            Ecosystem::Cargo => canonicalize_crate_name(raw)
                .map_err(|error| {
                    invalid_ecosystem_name(raw.to_owned(), ecosystem, error.to_string())
                })?,
            Ecosystem::Pypi => canonicalize_python_name(raw)
                .map_err(|error| {
                    invalid_ecosystem_name(raw.to_owned(), ecosystem, error.to_string())
                })?,
            // Multi-segment names carry their own grammar and skip `is_safe_segment`.
            Ecosystem::Oci | Ecosystem::Maven => return Self::parse_multi_segment(raw, ecosystem),
        };
        Self::parse_canonical(&canonical, ecosystem)
            .map_err(|error| match ecosystem {
                Ecosystem::Npm | Ecosystem::Files => error,
                Ecosystem::Cargo | Ecosystem::Pypi | Ecosystem::Oci | Ecosystem::Maven => {
                    invalid_ecosystem_name(
                        raw.to_owned(),
                        ecosystem,
                        "its canonical form is not a safe registry key".to_string(),
                    )
                }
            })
    }

    fn parse_multi_segment(raw: &str, ecosystem: Ecosystem) -> Result<Self, RegistryError> {
        let (canonical, basename) = match ecosystem {
            Ecosystem::Oci => {
                let canonical = canonicalize_oci_name(raw)
                    .map_err(|err| {
                        invalid_ecosystem_name(raw.to_owned(), ecosystem, err.to_string())
                    })?;
                let basename = canonical
                    .rsplit_once('/')
                    .map(|(_, last)| last)
                    .unwrap_or(canonical.as_str())
                    .to_string();
                (canonical, basename)
            }
            Ecosystem::Maven => {
                let (_, artifact_id) = validate_maven_name(raw)
                    .map_err(|err| {
                        invalid_ecosystem_name(raw.to_owned(), ecosystem, err.to_string())
                    })?;
                (raw.to_string(), artifact_id.to_string())
            }
            _ => unreachable!("only multi-segment ecosystems reach parse_multi_segment"),
        };
        Ok(Self { raw: canonical, basename, ecosystem })
    }

    fn parse_canonical(raw: &str, ecosystem: Ecosystem) -> Result<Self, RegistryError> {
        let invalid = || RegistryError::InvalidPackageName { name: raw.to_string() };
        if raw.is_empty() || raw.len() > 214 {
            return Err(invalid());
        }
        let basename = if let Some(rest) = raw.strip_prefix('@') {
            let (scope, name) = rest.split_once('/').ok_or_else(invalid)?;
            if !is_safe_segment(scope) || !is_safe_segment(name) {
                return Err(invalid());
            }
            name.to_string()
        } else {
            if !is_safe_segment(raw) {
                return Err(invalid());
            }
            raw.to_string()
        };
        Ok(Self { raw: raw.to_string(), basename, ecosystem })
    }

    /// Check the naming rules for publishing a new npm package. Reads retain
    /// the legacy grammar used by [`Self::parse`].
    pub fn validate_npm_publish(&self) -> Result<(), RegistryError> {
        if !pnpm_package_name::is_valid_new_npm_package_name(&self.raw) {
            return Err(RegistryError::InvalidPackageName { name: self.raw.clone() });
        }
        Ok(())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    #[must_use]
    pub fn ecosystem(&self) -> Ecosystem {
        self.ecosystem
    }

    #[must_use]
    pub fn tarball_name_for_version(&self, version: &str) -> String {
        format!("{}-{version}.tgz", self.basename)
    }

    /// The blob a hosted tar registry stores `version` in: its tar, zstd
    /// compressed, in place of the published `.tgz`.
    #[must_use]
    pub fn tar_name_for_version(&self, version: &str) -> String {
        format!("{}-{version}.tar.zst", self.basename)
    }

    #[must_use]
    pub fn sigstore_name_for_version(&self, version: &str) -> String {
        format!("{}-{version}.sigstore", self.basename)
    }

    /// Validate `filename` and return the canonical disk filename
    /// (`<basename>-<version>.tgz`). Used by the publish handler so
    /// libnpmpublish's `@scope/name-1.0.0.tgz` attachment lands on
    /// disk under the same path the GET endpoint serves.
    pub fn canonicalize_tarball_name(&self, filename: &str) -> Result<String, RegistryError> {
        self.parse_tarball_name(filename).map(|(canonical, _)| canonical)
    }

    fn parse_versioned_stem<'a>(&self, stem: &'a str) -> Option<&'a str> {
        let rest = stem
            .strip_prefix(&self.raw)
            .or_else(|| stem.strip_prefix(&self.basename))?;
        let version = rest.strip_prefix('-')?;
        is_safe_segment(version).then_some(version)
    }

    /// Like [`Self::canonicalize_tarball_name`] but also returns the
    /// version segment extracted from the filename. The publish
    /// handler uses the version to look up `versions[v].dist` and
    /// verify the tarball's integrity against what the packument
    /// declares.
    pub fn parse_tarball_name(&self, filename: &str) -> Result<(String, String), RegistryError> {
        let invalid = || RegistryError::InvalidTarballName {
            package: self.raw.clone(),
            filename: filename.to_string(),
        };
        let stem = filename.strip_suffix(".tgz").ok_or_else(invalid)?;
        let version = self.parse_versioned_stem(stem).ok_or_else(invalid)?;
        Ok((self.tarball_name_for_version(version), version.to_string()))
    }

    /// Parse a sigstore provenance attachment filename (`<basename>-<version>.sigstore`
    /// or with scope prefix / `.sigstore.json` extension). Returns the canonical
    /// disk filename (`<basename>-<version>.sigstore`) and the version string.
    pub fn parse_sigstore_name(&self, filename: &str) -> Result<(String, String), RegistryError> {
        let invalid = || RegistryError::InvalidTarballName {
            package: self.raw.clone(),
            filename: filename.to_string(),
        };
        let stem = filename
            .strip_suffix(".sigstore.json")
            .or_else(|| filename.strip_suffix(".sigstore"))
            .ok_or_else(invalid)?;
        let version = self.parse_versioned_stem(stem).ok_or_else(invalid)?;
        Ok((self.sigstore_name_for_version(version), version.to_string()))
    }
}

fn invalid_ecosystem_name(name: String, ecosystem: Ecosystem, reason: String) -> RegistryError {
    RegistryError::InvalidEcosystemPackageName { name, ecosystem: ecosystem.to_string(), reason }
}

pub fn canonicalize_crate_name(name: &str) -> Result<String, CrateNameError> {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err(CrateNameError::Empty);
    };
    if name.len() > MAX_CRATE_NAME_LEN {
        return Err(CrateNameError::TooLong { name: name.to_string() });
    }
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(CrateNameError::InvalidStart { name: name.to_string() });
    }
    if !chars.all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_')) {
        return Err(CrateNameError::InvalidCharacter { name: name.to_string() });
    }
    Ok(name.to_ascii_lowercase().replace('_', "-"))
}

/// Normalize and validate an OCI repository name against the distribution
/// spec's grammar: `/`-joined components, each a `.`, `_`, `__`, or `-`-joined
/// run of alphanumerics. Uppercase is folded rather than refused, so two names
/// that differ only in case cannot become two repositories on a
/// case-insensitive filesystem.
pub fn canonicalize_oci_name(raw: &str) -> Result<String, OciNameError> {
    if raw.is_empty() {
        return Err(OciNameError::Empty);
    }
    if raw.len() > MAX_OCI_NAME_LEN {
        return Err(OciNameError::TooLong { name: raw.to_string() });
    }
    let canonical = raw.to_ascii_lowercase();
    for component in canonical.split('/') {
        validate_oci_component(component, &canonical)?;
    }
    Ok(canonical)
}

fn validate_oci_component(component: &str, name: &str) -> Result<(), OciNameError> {
    if component.is_empty() {
        return Err(OciNameError::EmptyComponent { name: name.to_string() });
    }
    let alphanumeric = |character: char| character.is_ascii_alphanumeric();
    if !component.starts_with(alphanumeric) || !component.ends_with(alphanumeric) {
        return Err(OciNameError::ComponentBoundary { component: component.to_string() });
    }
    if component
        .chars()
        .any(|character| {
            !(character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-'))
        })
    {
        return Err(OciNameError::InvalidCharacter { component: component.to_string() });
    }
    let mut rest = component;
    while let Some(start) = rest.find(|character: char| !character.is_ascii_alphanumeric()) {
        let tail = &rest[start..];
        let end = tail.find(alphanumeric).unwrap_or(tail.len());
        if !is_oci_separator(&tail[..end]) {
            return Err(OciNameError::ComponentSeparator { component: component.to_string() });
        }
        rest = &tail[end..];
    }
    Ok(())
}

fn is_oci_separator(run: &str) -> bool {
    matches!(run, "." | "_" | "__") || run.bytes().all(|byte| byte == b'-')
}

/// Validate a Maven `<groupId>/<artifactId>` coordinate and return its
/// `(group_id, artifact_id)` parts.
pub fn validate_maven_name(raw: &str) -> Result<(&str, &str), MavenNameError> {
    if raw.is_empty() {
        return Err(MavenNameError::Empty);
    }
    if raw.len() > MAX_MAVEN_NAME_LEN {
        return Err(MavenNameError::TooLong { name: raw.to_string() });
    }
    let Some((group_id, artifact_id)) = raw.split_once('/') else {
        return Err(MavenNameError::MissingSeparator { name: raw.to_string() });
    };
    if artifact_id.contains('/') {
        return Err(MavenNameError::ExtraSeparator { name: raw.to_string() });
    }
    validate_maven_group_id(group_id)?;
    validate_maven_artifact_id(artifact_id)?;
    Ok((group_id, artifact_id))
}

/// Validate a Maven `groupId`: non-empty dot-separated segments of `[A-Za-z0-9_-]`.
pub fn validate_maven_group_id(group_id: &str) -> Result<(), MavenNameError> {
    let valid = !group_id.is_empty()
        && group_id
            .split('.')
            .all(|segment| {
                !segment.is_empty()
                    && segment != "-"
                    && segment
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            });
    if !valid {
        return Err(MavenNameError::InvalidGroupId { group_id: group_id.to_string() });
    }
    Ok(())
}

/// Validate a Maven `artifactId`: `[A-Za-z0-9_.-]+`, not starting or ending with `.`
/// and containing no `..`.
pub fn validate_maven_artifact_id(artifact_id: &str) -> Result<(), MavenNameError> {
    let valid = !artifact_id.is_empty()
        && !artifact_id.starts_with('.')
        && !artifact_id.ends_with('.')
        && !artifact_id.contains("..")
        && artifact_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
    if !valid {
        return Err(MavenNameError::InvalidArtifactId { artifact_id: artifact_id.to_string() });
    }
    Ok(())
}

// `:` is rejected because on Windows `C:foo` is a drive-relative *prefix*
// component: `PathBuf::join` treats it as a new path rather than a child
// segment, so a `:`-carrying name or filename could escape the storage or
// cache root.
//
// `?`, `#`, `%`, whitespace, and control characters are rejected because a name
// reaches an upstream by interpolation into its URL: the request path is
// percent-decoded before it gets here, so `foo#bar` and `foo?bar` fetch `foo`
// while being authorized and cached under a name of their own.
//
// No package name, semver version, or artifact filename in any ecosystem this
// serves carries one of these.
fn is_safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && !segment.starts_with('.')
        && segment != ".."
        && !segment
            .chars()
            .any(|character| {
                matches!(character, '/' | '\\' | ':' | '?' | '#' | '%')
                    || character.is_whitespace()
                    || character.is_control()
            })
}

/// Whether `filename` is safe to use as a single on-disk path segment (no
/// traversal, no separators, no absolute-path or Windows drive prefixes). The
/// upstream tarball path uses it to admit a non-canonical basename preserved
/// from an upstream `dist.tarball` (see `rewrite_tarball_urls`) into the
/// cache layout, the packument match is what authorizes the name; this only
/// keeps it on disk safely.
#[must_use]
pub fn is_safe_path_segment(filename: &str) -> bool {
    is_safe_segment(filename)
}

/// Whether Windows opens `segment` as a device rather than a file, such as
/// `con`, `NUL.txt`, `com1.json`, or `LPT¹`. The stem before the first `.`
/// decides, ignoring ASCII case.
#[must_use]
pub fn is_windows_device_name(segment: &str) -> bool {
    let stem = segment
        .split('.')
        .next()
        .unwrap_or(segment);
    if ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
    {
        return true;
    }
    let Some(prefix) = stem.get(..3) else { return false };
    (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
        && matches!(
            &stem[3..],
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³",
        )
}

#[cfg(test)]
mod tests;
