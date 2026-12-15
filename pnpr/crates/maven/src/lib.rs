#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

//! Maven 2 repository layout, POM verification, `maven-metadata.xml`, and
//! sidecar checksum helpers pnpr speaks.

pub mod checksums;
pub mod document;
pub mod metadata;
pub mod pom;
pub mod version;

pub use checksums::{
    ArtifactDigests,
    ChecksumAlgorithm,
    DigestHasher,
    parse_checksum_text,
    parse_upstream_integrity,
};
pub use document::{
    MAVEN_FORMAT_VERSION,
    MavenArtifactFile,
    MavenDocument,
    MavenVersionEntry,
};
pub use metadata::{
    ArtifactMetadataXml,
    ParsedSnapshotMetadata,
    SnapshotMetadata,
    SnapshotVersion,
    is_maven_timestamp,
    parse_artifact_metadata,
    parse_snapshot_metadata,
    render_artifact_metadata,
    render_snapshot_metadata,
};
pub use pnpr_package_name::MavenNameError as NameError;
pub use pom::{
    PomSummary,
    verify_gradle_module_coordinates,
    verify_pom_coordinates,
};
pub use version::compare_maven_versions;

mod md5;
mod xml;

#[cfg(test)]
mod tests;

use derive_more::{
    Display,
    Error,
};
use pnpr_package_name::{
    validate_maven_artifact_id,
    validate_maven_group_id,
};

/// Errors produced when parsing or validating Maven repository paths, XML, or POMs.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum MavenError {
    #[display("invalid Maven repository path: {_0}")]
    InvalidPath(#[error(not(source))] String),
    #[display("invalid Maven coordinate: {_0}")]
    InvalidCoordinate(NameError),
    #[display("invalid Maven version {_0:?}")]
    InvalidVersion(#[error(not(source))] String),
    #[display("invalid artifact filename {_0:?}")]
    InvalidFilename(#[error(not(source))] String),
    #[display("invalid XML: {_0}")]
    InvalidXml(#[error(not(source))] String),
    #[display("invalid POM: {_0}")]
    InvalidPom(#[error(not(source))] String),
    #[display("invalid maven-metadata.xml: {_0}")]
    InvalidMetadata(#[error(not(source))] String),
    #[display("POM {field} {actual:?} does not match target {expected:?}")]
    CoordinateMismatch { field: String, expected: String, actual: String },
}

impl From<NameError> for MavenError {
    fn from(err: NameError) -> Self {
        Self::InvalidCoordinate(err)
    }
}

/// Classification of an uploaded artifact file inside a Maven version directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MavenFileKind {
    Pom,
    GradleModule,
    Other,
}

/// Parsed Maven 2 repository path relative to `/maven/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MavenPath {
    /// `<groupPath>/<artifactId>/maven-metadata.xml[.md5|.sha1|.sha256|.sha512]`
    ArtifactMetadata { group_id: String, artifact_id: String, checksum: Option<ChecksumAlgorithm> },
    /// `<groupPath>/<artifactId>/<version>-SNAPSHOT/maven-metadata.xml[.md5|.sha1|.sha256|.sha512]`
    SnapshotMetadata {
        group_id: String,
        artifact_id: String,
        version: String,
        checksum: Option<ChecksumAlgorithm>,
    },
    /// `<groupPath>/<artifactId>/<version>/<filename>[.md5|.sha1|.sha256|.sha512]`
    ArtifactFile {
        group_id: String,
        artifact_id: String,
        version: String,
        filename: String,
        checksum: Option<ChecksumAlgorithm>,
    },
}

impl MavenPath {
    /// Canonical package name (`<groupId>/<artifactId>`) addressed by this path.
    #[must_use]
    pub fn package_name(&self) -> String {
        match self {
            Self::ArtifactMetadata { group_id, artifact_id, .. }
            | Self::SnapshotMetadata { group_id, artifact_id, .. }
            | Self::ArtifactFile { group_id, artifact_id, .. } => {
                format!("{group_id}/{artifact_id}")
            }
        }
    }

    /// Relative path inside the upstream repository (using `/` for groupId dots).
    #[must_use]
    pub fn upstream_relative_path(&self) -> String {
        match self {
            Self::ArtifactMetadata { group_id, artifact_id, checksum } => format!(
                "{}/{artifact_id}/maven-metadata.xml{}",
                group_id.replace('.', "/"),
                checksum_suffix(*checksum),
            ),
            Self::SnapshotMetadata {
                group_id,
                artifact_id,
                version,
                checksum,
            } => format!(
                "{}/{artifact_id}/{version}/maven-metadata.xml{}",
                group_id.replace('.', "/"),
                checksum_suffix(*checksum),
            ),
            Self::ArtifactFile {
                group_id,
                artifact_id,
                version,
                filename,
                checksum,
            } => format!(
                "{}/{artifact_id}/{version}/{filename}{}",
                group_id.replace('.', "/"),
                checksum_suffix(*checksum),
            ),
        }
    }
}

/// Maximum length in bytes of the combined `<version>/<filename>` blob key stored in SQL.
pub const MAX_ARTIFACT_KEY_LEN: usize = 512;

/// Returns `true` when `version` denotes a Maven snapshot version (`*-SNAPSHOT`).
#[must_use]
pub fn is_snapshot_version(version: &str) -> bool {
    version
        .strip_suffix("-SNAPSHOT")
        .is_some_and(|prefix| !prefix.is_empty())
}

/// Returns an alternative [`MavenPath::ArtifactMetadata`] interpretation when
/// a metadata URL's final package directory happens to end in `-SNAPSHOT`
/// (which [`parse_maven_path`] treats as [`MavenPath::SnapshotMetadata`] by default).
#[must_use]
pub fn parse_artifact_metadata_fallback(raw_path: &str) -> Option<MavenPath> {
    let trimmed = raw_path.strip_prefix('/').unwrap_or(raw_path);
    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments.len() < 4
        || segments
            .iter()
            .any(|segment| !is_safe_segment(segment))
    {
        return None;
    }
    let last = *segments.last()?;
    let (base_last, checksum) = split_checksum_suffix(last);
    if base_last != "maven-metadata.xml" || !is_snapshot_version(segments[segments.len() - 2]) {
        return None;
    }
    let group_segments = &segments[..segments.len() - 2];
    let artifact_id = segments[segments.len() - 2];
    let group_id = join_validated_coordinates(group_segments, artifact_id).ok()?;
    Some(MavenPath::ArtifactMetadata { group_id, artifact_id: artifact_id.to_owned(), checksum })
}

/// Parses a Maven 2 path relative to the `/maven/` mount into metadata or artifact coordinates.
pub fn parse_maven_path(raw_path: &str) -> Result<MavenPath, MavenError> {
    let trimmed = raw_path.strip_prefix('/').unwrap_or(raw_path);
    if trimmed.is_empty() || trimmed.ends_with('/') {
        return Err(MavenError::InvalidPath("empty or directory path".to_owned()));
    }
    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments
        .iter()
        .any(|segment| !is_safe_segment(segment))
    {
        return Err(MavenError::InvalidPath("unsafe path segment".to_owned()));
    }
    let last = *segments.last().unwrap_or(&"");
    let (base_last, checksum) = split_checksum_suffix(last);
    if base_last == "maven-metadata.xml" {
        parse_metadata_path(&segments, checksum)
    } else {
        parse_artifact_file_path(&segments, base_last, checksum)
    }
}

/// Validates that `filename` belongs to `(artifact_id, version)` and returns its role.
pub fn validate_artifact_filename(
    artifact_id: &str,
    version: &str,
    filename: &str,
) -> Result<MavenFileKind, MavenError> {
    validate_version(version)?;
    if !is_safe_segment(filename)
        || filename == "maven-metadata.xml"
        || split_checksum_suffix(filename).1.is_some()
        || version.len() + 1 + filename.len() > MAX_ARTIFACT_KEY_LEN
    {
        return Err(MavenError::InvalidFilename(filename.to_owned()));
    }
    let expected_prefix = format!("{artifact_id}-");
    let Some(rest) = filename.strip_prefix(&expected_prefix) else {
        return Err(MavenError::InvalidFilename(filename.to_owned()));
    };
    if !matches_version_prefix(version, rest) {
        return Err(MavenError::InvalidFilename(filename.to_owned()));
    }
    if filename.ends_with(".pom") {
        Ok(MavenFileKind::Pom)
    } else if filename.ends_with(".module") {
        Ok(MavenFileKind::GradleModule)
    } else {
        Ok(MavenFileKind::Other)
    }
}

fn parse_metadata_path(
    segments: &[&str],
    checksum: Option<ChecksumAlgorithm>,
) -> Result<MavenPath, MavenError> {
    if segments.len() >= 4 && is_snapshot_version(segments[segments.len() - 2]) {
        let group_segments = &segments[..segments.len() - 3];
        let artifact_id = segments[segments.len() - 3];
        let version = segments[segments.len() - 2];
        if let Ok(group_id) = join_validated_coordinates(group_segments, artifact_id)
            && validate_version(version).is_ok()
        {
            return Ok(MavenPath::SnapshotMetadata {
                group_id,
                artifact_id: artifact_id.to_owned(),
                version: version.to_owned(),
                checksum,
            });
        }
    }
    if segments.len() >= 3 {
        let group_segments = &segments[..segments.len() - 2];
        let artifact_id = segments[segments.len() - 2];
        let group_id = join_validated_coordinates(group_segments, artifact_id)?;
        return Ok(MavenPath::ArtifactMetadata {
            group_id,
            artifact_id: artifact_id.to_owned(),
            checksum,
        });
    }
    Err(MavenError::InvalidPath(
        "metadata path needs at least groupId, artifactId, and filename".to_owned(),
    ))
}

fn parse_artifact_file_path(
    segments: &[&str],
    base_filename: &str,
    checksum: Option<ChecksumAlgorithm>,
) -> Result<MavenPath, MavenError> {
    if segments.len() < 4 || base_filename.is_empty() {
        return Err(MavenError::InvalidPath(
            "artifact path needs groupId, artifactId, version, and file".to_owned(),
        ));
    }
    let group_segments = &segments[..segments.len() - 3];
    let artifact_id = segments[segments.len() - 3];
    let version = segments[segments.len() - 2];
    let group_id = join_validated_coordinates(group_segments, artifact_id)?;
    validate_version(version)?;
    if version.len() + 1 + base_filename.len() > MAX_ARTIFACT_KEY_LEN {
        return Err(MavenError::InvalidFilename(base_filename.to_owned()));
    }
    Ok(MavenPath::ArtifactFile {
        group_id,
        artifact_id: artifact_id.to_owned(),
        version: version.to_owned(),
        filename: base_filename.to_owned(),
        checksum,
    })
}

fn join_validated_coordinates(
    group_segments: &[&str],
    artifact_id: &str,
) -> Result<String, MavenError> {
    if group_segments.is_empty()
        || group_segments
            .iter()
            .any(|part| part.contains('.'))
    {
        return Err(MavenError::InvalidPath("invalid groupId path segments".to_owned()));
    }
    let group_id = group_segments.join(".");
    validate_maven_group_id(&group_id)?;
    validate_maven_artifact_id(artifact_id)?;
    Ok(group_id)
}

/// Validates a Maven version path/metadata segment (`<= 128` safe ASCII characters).
pub fn validate_version(version: &str) -> Result<(), MavenError> {
    let valid = !version.is_empty()
        && version.len() <= 128
        && !version.starts_with('.')
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'+'));
    if !valid {
        return Err(MavenError::InvalidVersion(version.to_owned()));
    }
    Ok(())
}

fn matches_version_prefix(version: &str, rest_after_artifact: &str) -> bool {
    if matches_exact_version_delimiter(rest_after_artifact, version) {
        return true;
    }
    let Some(base_version) = version.strip_suffix("-SNAPSHOT") else {
        return false;
    };
    let Some(after_base) = rest_after_artifact
        .strip_prefix(base_version)
        .and_then(|rest| rest.strip_prefix('-'))
    else {
        return false;
    };
    is_snapshot_timestamp_prefix(after_base)
}

fn matches_exact_version_delimiter(rest: &str, version: &str) -> bool {
    let Some(tail) = rest.strip_prefix(version) else {
        return false;
    };
    tail.starts_with('.') || tail.starts_with('-')
}

fn is_snapshot_timestamp_prefix(text: &str) -> bool {
    let Some((date_time, rest)) = text.split_once('-') else {
        return false;
    };
    let Some((date, time)) = date_time.split_once('.') else {
        return false;
    };
    let Some((build, tail)) = split_digits_prefix(rest) else {
        return false;
    };
    date.len() == 8
        && time.len() == 6
        && date.bytes().all(|byte| byte.is_ascii_digit())
        && time.bytes().all(|byte| byte.is_ascii_digit())
        && !build.is_empty()
        && (tail.starts_with('.') || tail.starts_with('-'))
}

fn split_digits_prefix(text: &str) -> Option<(&str, &str)> {
    let count = text
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    if count == 0 {
        return None;
    }
    Some(text.split_at(count))
}

fn split_checksum_suffix(segment: &str) -> (&str, Option<ChecksumAlgorithm>) {
    let Some((stem, ext)) = segment.rsplit_once('.') else {
        return (segment, None);
    };
    match ChecksumAlgorithm::from_extension(ext) {
        Some(alg) if !stem.is_empty() => (stem, Some(alg)),
        _ => (segment, None),
    }
}

fn is_safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.starts_with('.')
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'+'))
}

const fn checksum_suffix(checksum: Option<ChecksumAlgorithm>) -> &'static str {
    match checksum {
        Some(ChecksumAlgorithm::Md5) => ".md5",
        Some(ChecksumAlgorithm::Sha1) => ".sha1",
        Some(ChecksumAlgorithm::Sha256) => ".sha256",
        Some(ChecksumAlgorithm::Sha512) => ".sha512",
        None => "",
    }
}
