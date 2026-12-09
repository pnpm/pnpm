//! A package's resolution as its entry writes it: without the integrity,
//! which the entry records at its top, and absent where it follows from the
//! package's key.

use super::{
    super::NextFormatError,
    key_directory,
};
use crate::{
    BinaryArchive,
    BinaryResolution,
    BinarySpec,
    CrateResolution,
    DirectoryResolution,
    LockfileResolution,
    PackageKey,
    Prefix,
    RegistryResolution,
    TarballResolution,
};
use serde::{
    Deserialize,
    Serialize,
};
use ssri::Integrity;
use std::borrow::Cow;

/// The `resolution` of a [`super::NextPackage`].
///
/// A variations resolution has no single integrity, so each variant keeps
/// its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NextResolution<'a> {
    Binary(TaggedBinary),
    /// Any other resolution, and a binary one that keeps its integrity.
    Whole(Cow<'a, LockfileResolution>),
}

/// A binary resolution tagged with its `type`, as [`LockfileResolution`]
/// writes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TaggedBinary {
    Binary(BinaryWithoutIntegrity),
}

/// [`BinaryResolution`] without its integrity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BinaryWithoutIntegrity {
    pub url: String,
    pub bin: BinarySpec,
    pub archive: BinaryArchive,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
}

/// The resolution as the entry writes it, with the integrity apart.
pub(super) fn split_resolution<'a>(
    key: &PackageKey,
    resolution: &'a LockfileResolution,
) -> (Option<NextResolution<'a>>, Option<&'a Integrity>) {
    match resolution {
        LockfileResolution::Registry(RegistryResolution { integrity, revision: None }) => {
            (None, Some(integrity))
        }
        LockfileResolution::Crate(CrateResolution { integrity })
            if key.suffix.prefix() == Prefix::Crate =>
        {
            (None, Some(integrity))
        }
        LockfileResolution::Directory(DirectoryResolution { directory })
            if Some(directory) == key_directory(key) =>
        {
            (None, None)
        }
        LockfileResolution::Tarball(tarball) if tarball.integrity.is_some() => (
            Some(NextResolution::Whole(Cow::Owned(LockfileResolution::Tarball(
                TarballResolution { integrity: None, ..tarball.clone() },
            )))),
            tarball.integrity.as_ref(),
        ),
        LockfileResolution::Binary(binary) => (
            Some(NextResolution::Binary(TaggedBinary::Binary(BinaryWithoutIntegrity {
                url: binary.url.clone(),
                bin: binary.bin.clone(),
                archive: binary.archive,
                prefix: binary.prefix.clone(),
            }))),
            Some(&binary.integrity),
        ),
        other => (Some(NextResolution::Whole(Cow::Borrowed(other))), None),
    }
}

/// The resolution an entry records, from its `resolution` and `integrity`.
///
/// Fails when neither the entry nor `key` names a resolution, as a registry
/// package without its integrity could be installed without a check, and on
/// a binary resolution without an integrity.
pub(super) fn join_resolution(
    key: &PackageKey,
    resolution: Option<NextResolution<'_>>,
    integrity: Option<Integrity>,
) -> Result<LockfileResolution, NextFormatError> {
    let resolution = match (resolution, integrity) {
        (None, Some(integrity)) if key.suffix.prefix() == Prefix::Crate => {
            LockfileResolution::Crate(CrateResolution { integrity })
        }
        (None, Some(integrity)) => {
            LockfileResolution::Registry(RegistryResolution { integrity, revision: None })
        }
        (None, None) => {
            let directory = key_directory(key)
                .ok_or_else(|| NextFormatError::MissingResolution { key: key.to_string() })?
                .clone();
            LockfileResolution::Directory(DirectoryResolution { directory })
        }
        (Some(NextResolution::Binary(TaggedBinary::Binary(binary))), integrity) => {
            let integrity = integrity.ok_or_else(|| NextFormatError::MissingIntegrity {
                key: key.to_string(),
            })?;
            LockfileResolution::Binary(BinaryResolution {
                url: binary.url,
                integrity,
                bin: binary.bin,
                archive: binary.archive,
                prefix: binary.prefix,
            })
        }
        (Some(NextResolution::Whole(resolution)), integrity) => {
            match (resolution.into_owned(), integrity) {
                (LockfileResolution::Tarball(tarball), Some(integrity)) => {
                    LockfileResolution::Tarball(TarballResolution {
                        integrity: Some(tarball.integrity.unwrap_or(integrity)),
                        ..tarball
                    })
                }
                (resolution, _) => resolution,
            }
        }
    };
    Ok(resolution)
}
