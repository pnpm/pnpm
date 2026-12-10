//! Properties stated for every input, each as a verified caller.

use crate::{
    TILE_WIDTH,
    TilePath,
    TilePathError,
    characters::{
        ENTRIES,
        PARTIAL,
        TILE,
    },
    logic::{
        decimal,
        encoded_index,
        is_valid,
        rendered,
    },
    render,
};
use creusot_std::{
    logic::Seq,
    macros::{
        ensures,
        proof_assert,
        requires,
    },
};
use std::str::FromStr;

/// The rendering of a valid path parses back as that path.
#[requires(is_valid(path))]
#[ensures(match result {
    Ok(parsed) => parsed == path,
    Err(_) => false,
})]
pub fn rendering_parses_back(path: TilePath) -> Result<TilePath, TilePathError> {
    TilePath::from_str(&render::render(path))
}

/// The path of a partial entry bundle is the prefix that
/// [`TilePath::partial_entries_prefix`] gives for its index, a `/`, and its
/// width.
#[requires(width@ < TILE_WIDTH@)]
#[ensures(rendered(TilePath::Entries { index, width })
    == result@.concat(Seq::singleton('/')).concat(decimal(width@)))]
pub fn partial_bundle_extends_prefix(index: u64, width: u32) -> String {
    proof_assert! {
        let start = TILE@
            .concat(ENTRIES@)
            .concat(Seq::singleton('/'))
            .concat(encoded_index(index@));
        start.concat_assoc(PARTIAL@.concat(Seq::singleton('/')), decimal(width@));
        start.concat_assoc(PARTIAL@, Seq::singleton('/'));
        rendered(TilePath::Entries { index, width })
            == start.concat(PARTIAL@).concat(Seq::singleton('/')).concat(decimal(width@))
    };
    TilePath::partial_entries_prefix(index)
}

/// A valid hash tile path turned into a [`tlog_tiles::Tile`] and back is the
/// path it was. An entry bundle names no such tile.
#[requires(is_valid(path))]
#[ensures(match path {
    TilePath::Hashes { .. } => result == Some(path),
    TilePath::Entries { .. } => result == None,
})]
pub fn tile_round_trips(path: TilePath) -> Option<TilePath> {
    match path.to_tile() {
        Some(tile) => TilePath::of_tile(&tile),
        None => None,
    }
}
