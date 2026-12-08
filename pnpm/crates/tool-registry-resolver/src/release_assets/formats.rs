//! The assets of a target narrowed by their format.

use super::NamedAsset;
use crate::asset::Format;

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

/// The assets of `matching` other than `.tar.zst` archives, unless only
/// `.tar.zst` archives fit. A release that adds a zstd build keeps resolving
/// to the asset it resolved to before.
pub(super) fn zstd_as_fallback<'n, 'a>(
    matching: Vec<&'n NamedAsset<'a>>,
) -> Vec<&'n NamedAsset<'a>> {
    let others: Vec<&NamedAsset<'a>> = matching
        .iter()
        .copied()
        .filter(|(_, format, _)| *format != Format::TarZst)
        .collect();
    if others.is_empty() { matching } else { others }
}
