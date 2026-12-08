//! The assets of a target narrowed by their format.

use super::NamedAsset;
use crate::asset::{
    Format,
    tar_archive_stem,
};

/// The assets of `matching` whose names give them the `declared` format, or
/// all of them when none does: the one chosen is then read in that format.
pub(super) fn in_format<'n, 'a>(
    matching: Vec<&'n NamedAsset<'a>>,
    declared: Option<Format>,
) -> Vec<&'n NamedAsset<'a>> {
    let named_so: Vec<&NamedAsset<'a>> = matching
        .iter()
        .copied()
        .filter(|(_, format, _)| Some(*format) == declared)
        .collect();
    if named_so.is_empty() { matching } else { named_so }
}

/// The assets of `matching` without each `.tar.zst` archive that `matching`
/// also holds in another tar compression. A release that adds a zstd build
/// keeps resolving to the archive it offered before.
pub(super) fn without_zstd_copies<'n, 'a>(
    matching: Vec<&'n NamedAsset<'a>>,
) -> Vec<&'n NamedAsset<'a>> {
    let other_compressions: Vec<&str> = matching
        .iter()
        .filter(|(_, format, _)| *format != Format::TarZst)
        .filter_map(|(asset, _, _)| tar_archive_stem(&asset.name))
        .collect();
    matching
        .into_iter()
        .filter(|(asset, format, _)| {
            *format != Format::TarZst
                || !tar_archive_stem(&asset.name)
                    .is_some_and(|stem| other_compressions.contains(&stem))
        })
        .collect()
}
