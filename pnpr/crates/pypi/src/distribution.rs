//! Wheel and sdist filenames, and the project and version they encode.

use crate::normalize_name;
use derive_more::{
    Display,
    Error,
};
use pep440_rs::Version;
use std::str::FromStr;

/// The kind of distribution a filename denotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistributionKind {
    Wheel,
    Sdist,
}

/// The project and version a distribution filename encodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Distribution {
    /// The normalized project name.
    pub name: String,
    /// The version as spelled in the filename.
    pub version: String,
    pub kind: DistributionKind,
}

/// A filename that is not a wheel or sdist.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
#[display("{filename:?} is not a wheel or source distribution filename")]
pub struct FilenameError {
    pub filename: String,
}

/// Parse a wheel (`name-version(-build)?-py-abi-platform.whl`) or sdist
/// (`name-version.tar.gz` / `.zip`) filename. The name is normalized and
/// the version must be PEP 440. A wheel's build tag starts with a digit,
/// and each of its tags is a `.`-separated set of non-empty
/// `[A-Za-z0-9_]` tags, as the binary distribution format specifies.
pub fn parse_distribution_filename(filename: &str) -> Result<Distribution, FilenameError> {
    parse_distribution(filename).map(|(distribution, _)| distribution)
}

/// [`parse_distribution_filename`], plus the version it parsed.
pub(crate) fn parse_distribution(filename: &str) -> Result<(Distribution, Version), FilenameError> {
    let invalid = || FilenameError { filename: filename.to_string() };
    if filename.contains(['/', '\\']) {
        return Err(invalid());
    }
    let (name, version, kind) = if let Some(stem) = filename.strip_suffix(".whl") {
        let parts: Vec<&str> = stem.split('-').collect();
        let (name, version, build, tags) = match parts.as_slice() {
            [name, version, python, abi, platform] => {
                (*name, *version, None, [*python, *abi, *platform])
            }
            [name, version, build, python, abi, platform] => {
                (*name, *version, Some(*build), [*python, *abi, *platform])
            }
            _ => return Err(invalid()),
        };
        if build.is_some_and(|build| !is_build_tag(build))
            || !tags.into_iter().all(is_compressed_tag_set)
        {
            return Err(invalid());
        }
        (name, version, DistributionKind::Wheel)
    } else if let Some(stem) = filename
        .strip_suffix(".tar.gz")
        .or_else(|| filename.strip_suffix(".zip"))
    {
        let (name, version) = stem.rsplit_once('-').ok_or_else(invalid)?;
        (name, version, DistributionKind::Sdist)
    } else {
        return Err(invalid());
    };
    let name = normalize_name(name).map_err(|_| invalid())?;
    let parsed = Version::from_str(version).map_err(|_| invalid())?;
    Ok((Distribution { name, version: version.to_string(), kind }, parsed))
}

fn is_build_tag(build: &str) -> bool {
    build.starts_with(|first: char| first.is_ascii_digit())
        && build
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || char == '_' || char == '.')
}

fn is_compressed_tag_set(tag_set: &str) -> bool {
    tag_set
        .split('.')
        .all(|tag| {
            !tag.is_empty()
                && tag
                    .chars()
                    .all(|char| char.is_ascii_alphanumeric() || char == '_')
        })
}
