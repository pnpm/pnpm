//! A package's resolution as its entry writes it: without the integrity,
//! which the entry records at its top and a variant beside its resolution,
//! and absent where it follows from the package's key.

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
    PlatformAssetResolution,
    PlatformAssetTarget,
    Prefix,
    RegistryResolution,
    TarballResolution,
    VariationsResolution,
};
use serde::{
    Deserialize,
    Serialize,
};
use ssri::Integrity;
use std::borrow::Cow;

/// The `resolution` of a [`super::NextPackage`], and of each variant of a
/// variations resolution: without an integrity the entry or the variant
/// records beside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NextResolution<'a> {
    Tagged(NextTagged<'a>),
    /// Any other resolution, and a binary one that keeps its integrity.
    Whole(Cow<'a, LockfileResolution>),
}

/// The resolutions whose shape differs from [`LockfileResolution`]'s, tagged
/// with their `type` as it tags them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum NextTagged<'a> {
    Binary(BinaryWithoutIntegrity),
    Variations(NextVariations<'a>),
}

/// [`VariationsResolution`] with each variant's integrity beside its
/// resolution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NextVariations<'a> {
    pub variants: Vec<NextVariant<'a>>,
}

/// [`PlatformAssetResolution`] with its resolution's integrity apart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NextVariant<'a> {
    pub resolution: NextResolution<'a>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrity: Option<Integrity>,
    pub targets: Vec<PlatformAssetTarget>,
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
        other => {
            let (resolution, integrity) = split_integrity(other);
            (Some(resolution), integrity)
        }
    }
}

/// The resolution without an integrity it can be written without, and that
/// integrity.
fn split_integrity(resolution: &LockfileResolution) -> (NextResolution<'_>, Option<&Integrity>) {
    match resolution {
        LockfileResolution::Tarball(tarball) if tarball.integrity.is_some() => (
            NextResolution::Whole(Cow::Owned(LockfileResolution::Tarball(TarballResolution {
                integrity: None,
                ..tarball.clone()
            }))),
            tarball.integrity.as_ref(),
        ),
        LockfileResolution::Binary(binary) => (
            NextResolution::Tagged(NextTagged::Binary(BinaryWithoutIntegrity {
                url: binary.url.clone(),
                bin: binary.bin.clone(),
                archive: binary.archive,
                prefix: binary.prefix.clone(),
            })),
            Some(&binary.integrity),
        ),
        LockfileResolution::Variations(variations) => {
            let variants = variations.variants
                .iter()
                .map(|variant| {
                    let (resolution, integrity) = split_integrity(&variant.resolution);
                    NextVariant {
                        resolution,
                        integrity: integrity.cloned(),
                        targets: variant.targets.clone(),
                    }
                })
                .collect();
            (NextResolution::Tagged(NextTagged::Variations(NextVariations { variants })), None)
        }
        other => (NextResolution::Whole(Cow::Borrowed(other)), None),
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
        (Some(resolution), integrity) => join_integrity(key, resolution, integrity)?,
    };
    Ok(resolution)
}

/// The inverse of [`split_integrity`]. Fails on a binary without an integrity.
fn join_integrity(
    key: &PackageKey,
    resolution: NextResolution<'_>,
    integrity: Option<Integrity>,
) -> Result<LockfileResolution, NextFormatError> {
    let resolution = match (resolution, integrity) {
        (NextResolution::Tagged(NextTagged::Binary(binary)), integrity) => {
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
        (NextResolution::Tagged(NextTagged::Variations(variations)), _) => {
            let variants = variations.variants
                .into_iter()
                .map(|variant| {
                    Ok(PlatformAssetResolution {
                        resolution: join_integrity(key, variant.resolution, variant.integrity)?,
                        targets: variant.targets,
                    })
                })
                .collect::<Result<_, NextFormatError>>()?;
            LockfileResolution::Variations(VariationsResolution { variants })
        }
        (NextResolution::Whole(resolution), integrity) => {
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
