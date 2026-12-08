//! Properties stated for every input, each as a verified caller.

use crate::HashTile;
use creusot_std::macros::ensures;

/// A hash tile turned into a [`tlog_tiles::Tile`] and back is the tile it
/// was.
#[ensures(result)]
pub fn tile_round_trips(hash_tile: HashTile) -> bool {
    match HashTile::of_tile(&hash_tile.tile()) {
        Some(round_trip) => {
            round_trip.level() == hash_tile.level()
                && round_trip.index() == hash_tile.index()
                && round_trip.width() == hash_tile.width()
        }
        None => false,
    }
}
