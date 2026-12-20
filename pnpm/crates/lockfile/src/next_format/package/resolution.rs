//! A package's resolution as its entry writes it: without the integrity and
//! the registry revision, which the entry records at its top and a variant
//! beside its resolution, and absent where it follows from the package's key.

pub use crate_form::CrateWithoutIntegrity;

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
    PypiResolution,
    RegistryResolution,
    TarballResolution,
    TarballRevision,
    VariationsResolution,
};
use serde::{
    Deserialize,
    Serialize,
};
use ssri::Integrity;
use std::borrow::Cow;

mod crate_form;

/// The `resolution` of a [`super::NextPackage`], and of each variant of a
/// variations resolution: without an integrity the entry or the variant
/// records beside it.
///
/// `Whole` is tried first: it rejects a binary, crate or wheel resolution
/// without its integrity and a variant with its integrity beside its resolution,
/// which `Tagged` reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NextResolution<'a> {
    /// Any other resolution, and one that keeps its integrity.
    Whole(Cow<'a, LockfileResolution>),
    Tagged(NextTagged<'a>),
}

/// The resolutions whose shape differs from [`LockfileResolution`]'s, tagged
/// with their `type` as it tags them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum NextTagged<'a> {
    Binary(BinaryWithoutIntegrity),
    Variations(NextVariations<'a>),
    Crate(CrateWithoutIntegrity),
    Pypi(PypiWithoutIntegrity),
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

/// [`PypiResolution`] without its integrity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PypiWithoutIntegrity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub url: String,
}

/// The fields of an entry that record its resolution, as it is written.
pub(super) struct SplitResolution<'a> {
    pub resolution: Option<NextResolution<'a>>,
    pub integrity: Option<&'a Integrity>,
    pub revision: Option<TarballRevision>,
}

/// The fields of an entry that record its resolution, as it is read.
pub(super) struct WrittenResolution {
    pub resolution: Option<NextResolution<'static>>,
    pub integrity: Option<Integrity>,
    pub revision: Option<TarballRevision>,
}

/// The resolution as the entry writes it, with the integrity and the
/// revision apart.
pub(super) fn split_resolution<'a>(
    key: &PackageKey,
    resolution: &'a LockfileResolution,
) -> SplitResolution<'a> {
    let (written, integrity, revision) = match resolution {
        // A `crate:` key reads an entry without a resolution as a crate's.
        LockfileResolution::Registry(RegistryResolution { integrity, revision })
            if key.suffix.prefix() != Prefix::Crate =>
        {
            (None, Some(integrity), *revision)
        }
        LockfileResolution::Crate(CrateResolution { integrity })
            if key.suffix.prefix() == Prefix::Crate =>
        {
            (None, Some(integrity), None)
        }
        LockfileResolution::Directory(DirectoryResolution { directory })
            if Some(directory) == key_directory(key) =>
        {
            (None, None, None)
        }
        LockfileResolution::Tarball(tarball)
            if tarball.integrity.is_some() || tarball.revision.is_some() =>
        {
            (
                Some(NextResolution::Whole(Cow::Owned(LockfileResolution::Tarball(
                    TarballResolution { integrity: None, revision: None, ..tarball.clone() },
                )))),
                tarball.integrity.as_ref(),
                tarball.revision,
            )
        }
        other => {
            let (written, integrity) = split_integrity(other);
            (Some(written), integrity, None)
        }
    };
    SplitResolution { resolution: written, integrity, revision }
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
        LockfileResolution::Crate(CrateResolution { integrity }) => {
            (NextResolution::Tagged(NextTagged::Crate(CrateWithoutIntegrity {})), Some(integrity))
        }
        LockfileResolution::Pypi(wheel) => (
            NextResolution::Tagged(NextTagged::Pypi(PypiWithoutIntegrity {
                name: wheel.name.clone(),
                url: wheel.url.clone(),
            })),
            Some(&wheel.integrity),
        ),
        LockfileResolution::Variations(variations) => {
            (NextResolution::Tagged(NextTagged::Variations(split_variants(variations))), None)
        }
        other => (NextResolution::Whole(Cow::Borrowed(other)), None),
    }
}

/// `variations` with each variant's integrity beside its resolution.
fn split_variants(variations: &VariationsResolution) -> NextVariations<'_> {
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
    NextVariations { variants }
}

/// The resolution an entry records.
///
/// Fails when neither the entry nor `key` names a resolution, as a registry
/// package without its integrity could be installed without a check, on a
/// binary, crate or wheel resolution without an integrity, on an integrity or a
/// revision the resolution has no place for, and on one that differs from the
/// one the resolution records.
pub(super) fn join_resolution(
    key: &PackageKey,
    written: WrittenResolution,
) -> Result<LockfileResolution, NextFormatError> {
    let WrittenResolution { resolution, integrity, revision } = written;
    let Some(resolution) = resolution else {
        return join_implied(key, integrity, revision);
    };
    let resolution = with_revision(key, resolution, revision)?;
    join_integrity(key, resolution, integrity)
}

/// The resolution of an entry that writes none: a registry package or a
/// crate tool, from its integrity, or a directory package, from its key.
fn join_implied(
    key: &PackageKey,
    integrity: Option<Integrity>,
    revision: Option<TarballRevision>,
) -> Result<LockfileResolution, NextFormatError> {
    let resolution = match integrity {
        Some(integrity) if key.suffix.prefix() == Prefix::Crate => {
            reject(key, "revision", revision.is_some())?;
            LockfileResolution::Crate(CrateResolution { integrity })
        }
        Some(integrity) => LockfileResolution::Registry(RegistryResolution { integrity, revision }),
        None => {
            reject(key, "revision", revision.is_some())?;
            let directory = key_directory(key)
                .ok_or_else(|| NextFormatError::MissingResolution { key: key.to_string() })?
                .clone();
            LockfileResolution::Directory(DirectoryResolution { directory })
        }
    };
    Ok(resolution)
}

/// `resolution` with the entry's `revision`, which only a tarball or a
/// registry resolution has.
fn with_revision<'a>(
    key: &PackageKey,
    resolution: NextResolution<'a>,
    revision: Option<TarballRevision>,
) -> Result<NextResolution<'a>, NextFormatError> {
    let Some(revision) = revision else { return Ok(resolution) };
    let NextResolution::Whole(whole) = resolution else {
        return Err(unexpected(key, "revision"));
    };
    let mut whole = whole.into_owned();
    let (LockfileResolution::Tarball(TarballResolution { revision: nested, .. })
    | LockfileResolution::Registry(RegistryResolution { revision: nested, .. })) = &mut whole
    else {
        return Err(unexpected(key, "revision"));
    };
    *nested =
        Some(merged(nested.take(), revision).map_err(|Conflict| conflicting(key, "revision"))?);
    Ok(NextResolution::Whole(Cow::Owned(whole)))
}

/// The inverse of [`split_integrity`]. Fails as [`join_resolution`] does.
fn join_integrity(
    key: &PackageKey,
    resolution: NextResolution<'_>,
    integrity: Option<Integrity>,
) -> Result<LockfileResolution, NextFormatError> {
    let resolution = match resolution {
        NextResolution::Tagged(NextTagged::Binary(binary)) => {
            LockfileResolution::Binary(BinaryResolution {
                url: binary.url,
                integrity: required(key, integrity)?,
                bin: binary.bin,
                archive: binary.archive,
                prefix: binary.prefix,
            })
        }
        NextResolution::Tagged(NextTagged::Crate(CrateWithoutIntegrity {})) => {
            LockfileResolution::Crate(CrateResolution { integrity: required(key, integrity)? })
        }
        NextResolution::Tagged(NextTagged::Pypi(wheel)) => {
            LockfileResolution::Pypi(PypiResolution {
                name: wheel.name,
                url: wheel.url,
                integrity: required(key, integrity)?,
            })
        }
        NextResolution::Tagged(NextTagged::Variations(variations)) => {
            reject(key, "integrity", integrity.is_some())?;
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
        NextResolution::Whole(whole) => with_integrity(key, whole.into_owned(), integrity)?,
    };
    Ok(resolution)
}

/// `resolution`, read whole, with the integrity written beside it.
fn with_integrity(
    key: &PackageKey,
    mut resolution: LockfileResolution,
    integrity: Option<Integrity>,
) -> Result<LockfileResolution, NextFormatError> {
    let Some(integrity) = integrity else { return Ok(resolution) };
    let nested = match &mut resolution {
        LockfileResolution::Tarball(tarball) => {
            tarball.integrity = Some(
                merged(tarball.integrity.take(), integrity)
                    .map_err(|Conflict| conflicting(key, "integrity"))?,
            );
            return Ok(resolution);
        }
        LockfileResolution::Registry(RegistryResolution { integrity, .. })
        | LockfileResolution::Binary(BinaryResolution { integrity, .. })
        | LockfileResolution::Crate(CrateResolution { integrity })
        | LockfileResolution::Pypi(PypiResolution { integrity, .. }) => integrity,
        _ => return Err(unexpected(key, "integrity")),
    };
    if *nested != integrity {
        return Err(conflicting(key, "integrity"));
    }
    Ok(resolution)
}

/// Two values written for one field differ.
struct Conflict;

/// The value written for a field beside the resolution, which agrees with
/// any value nested in it.
fn merged<Value: PartialEq>(nested: Option<Value>, beside: Value) -> Result<Value, Conflict> {
    match nested {
        Some(nested) if nested != beside => Err(Conflict),
        nested => Ok(nested.unwrap_or(beside)),
    }
}

fn required(key: &PackageKey, integrity: Option<Integrity>) -> Result<Integrity, NextFormatError> {
    integrity.ok_or_else(|| NextFormatError::MissingIntegrity { key: key.to_string() })
}

fn reject(key: &PackageKey, field: &'static str, present: bool) -> Result<(), NextFormatError> {
    if present {
        return Err(unexpected(key, field));
    }
    Ok(())
}

fn unexpected(key: &PackageKey, field: &'static str) -> NextFormatError {
    NextFormatError::UnexpectedField { key: key.to_string(), field }
}

fn conflicting(key: &PackageKey, field: &'static str) -> NextFormatError {
    NextFormatError::ConflictingField { key: key.to_string(), field }
}
