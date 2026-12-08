//! The fields of a [`HashTile`] and its type invariant.

use crate::{
    HashTile,
    TILE_HEIGHT,
};
use creusot_std::{
    invariant::Invariant,
    logic::Int,
    macros::logic,
};
use pnpm_creusot_models::tlog_tiles_model::is_tile;

/// Whether [`tlog_tiles::Tile::new`] builds a tile of [`TILE_HEIGHT`] at
/// `level` and of `width`.
#[logic(open)]
pub fn is_hash_tile(level: Int, width: Int) -> bool {
    pearlite! { is_tile(TILE_HEIGHT@, level, width) }
}

/// The level of `tile`. Level 0 holds the entry hashes.
#[logic(open(crate))]
pub fn level_of(tile: HashTile) -> Int {
    pearlite! { tile.level@ }
}

/// The index of `tile` within its level.
#[logic(open(crate))]
pub fn index_of(tile: HashTile) -> Int {
    pearlite! { tile.index@ }
}

/// The number of hashes `tile` holds.
#[logic(open(crate))]
pub fn width_of(tile: HashTile) -> Int {
    pearlite! { tile.width@ }
}

impl Invariant for HashTile {
    #[logic(open)]
    fn invariant(self) -> bool {
        pearlite! { is_hash_tile(level_of(self), width_of(self)) }
    }
}
