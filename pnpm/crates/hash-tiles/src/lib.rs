//! The hash tiles of a [tlog-tiles](https://c2sp.org/tlog-tiles) log, each
//! of height [`TILE_HEIGHT`], and the [`tlog_tiles`] calls that compute them.
//!
//! Creusot proves each function against the model of [`tlog_tiles`] in
//! `pnpm-creusot-models`, see `pnpm/VERIFICATION.md`. No function here
//! panics, the calls into [`tlog_tiles`] included, and every [`HashTile`]
//! has a level and a width that [`Tile::new`] accepts, as its type
//! invariant. A [`HashTile`] converted to a [`Tile`] and back is unchanged.

#[cfg(creusot)]
pub mod logic;

#[cfg(creusot)]
use creusot_std::macros::{
    ensures,
    invariant,
    requires,
};
#[cfg(creusot)]
use logic::{
    index_of,
    is_hash_tile,
    level_of,
    width_of,
};
#[cfg(creusot)]
use pnpm_creusot_models::tlog_tiles_model::{
    is_well_formed,
    tile_height,
    tile_index,
    tile_is_data,
    tile_level,
    tile_width,
};
use tlog_tiles::Tile;

/// The height of every tile: a full tile holds 2⁸ hashes.
pub const TILE_HEIGHT: u8 = 8;

// `TILE_WIDTH`, `TREE_SIZE_LIMIT` and `INDEX_LIMIT` are written out rather
// than as shifts such as `1 << TILE_HEIGHT`, because Creusot translates a
// shift into an operation its provers do not evaluate.

/// The number of hashes in a full tile. A full entry bundle of a
/// tlog-tiles log holds the same number of entries.
pub const TILE_WIDTH: u32 = 256;

/// The highest level that [`Tile::new`] accepts.
const MAX_LEVEL: u8 = 63;

/// The least tree size, 2⁵⁶, for which [`Tile::new_tiles`] at
/// [`TILE_HEIGHT`] shifts the size right by 64 bits. That shift panics where
/// overflow checks are on. Where they are off it is a shift by 0 bits, after
/// which the method panics or, for two equal sizes, never returns.
const TREE_SIZE_LIMIT: u64 = 0x0100_0000_0000_0000;

/// The least storage index, 2⁶², that the model of [`Tile::from_index`]
/// does not cover. A tree of 2⁶¹ entries or fewer stores every hash below
/// it.
const INDEX_LIMIT: u64 = 0x4000_0000_0000_0000;

/// A tile of [`TILE_HEIGHT`] that holds Merkle tree hashes.
#[derive(Debug, Clone, Copy)]
pub struct HashTile {
    level: u8,
    index: u64,
    width: u32,
}

impl HashTile {
    /// The hash tile at `level`, of index `index` within the level, holding
    /// `width` hashes. `None` for a level above 63 or a width outside
    /// `1..=TILE_WIDTH`, which [`Tile::new`] rejects.
    #[cfg_attr(creusot, ensures(match result {
        Some(tile) => level_of(tile) == level@ && index_of(tile) == index@
            && width_of(tile) == width@,
        None => !is_hash_tile(level@, width@),
    }))]
    #[must_use]
    pub fn new(level: u8, index: u64, width: u32) -> Option<Self> {
        match (level, width) {
            (0..=MAX_LEVEL, 1..=TILE_WIDTH) => Some(HashTile { level, index, width }),
            _ => None,
        }
    }

    /// The hash tile that `tile` is. `None` for a tile of another height, a
    /// tile of entries, or a tile that [`Tile::new`] would not build.
    #[cfg_attr(creusot, ensures(match result {
        Some(hash_tile) => tile_height(*tile) == TILE_HEIGHT@ && !tile_is_data(*tile)
            && level_of(hash_tile) == tile_level(*tile)
            && index_of(hash_tile) == tile_index(*tile)
            && width_of(hash_tile) == tile_width(*tile),
        None => !(tile_height(*tile) == TILE_HEIGHT@ && !tile_is_data(*tile)
            && is_well_formed(*tile)),
    }))]
    #[must_use]
    pub fn of_tile(tile: &Tile) -> Option<Self> {
        if tile.height() != TILE_HEIGHT || tile.is_data() {
            return None;
        }
        HashTile::new(tile.level(), tile.level_index(), tile.width())
    }

    /// The hash tile that `tile` is, for a tile known to be one.
    #[cfg_attr(creusot, requires(tile_height(*tile) == TILE_HEIGHT@ && !tile_is_data(*tile)))]
    #[cfg_attr(creusot, requires(is_well_formed(*tile)))]
    #[cfg_attr(creusot, ensures(level_of(result) == tile_level(*tile)))]
    #[cfg_attr(creusot, ensures(index_of(result) == tile_index(*tile)))]
    #[cfg_attr(creusot, ensures(width_of(result) == tile_width(*tile)))]
    fn from_tile(tile: &Tile) -> Self {
        HashTile { level: tile.level(), index: tile.level_index(), width: tile.width() }
    }

    /// The hash tiles to publish when a tree grows from `old_tree_size`
    /// entries to `new_tree_size`, as [`Tile::new_tiles`] lists them. `None`
    /// for a tree of 2⁵⁶ entries or more, which [`Tile::new_tiles`] does not
    /// handle.
    #[cfg_attr(creusot, ensures(match result {
        Some(_) => new_tree_size@ < TREE_SIZE_LIMIT@,
        None => new_tree_size@ >= TREE_SIZE_LIMIT@,
    }))]
    #[must_use]
    pub fn new_tiles(old_tree_size: u64, new_tree_size: u64) -> Option<Vec<Self>> {
        if new_tree_size >= TREE_SIZE_LIMIT {
            return None;
        }
        let tiles = Tile::new_tiles(TILE_HEIGHT, old_tree_size, new_tree_size);
        let mut hash_tiles = Vec::with_capacity(tiles.len());
        let mut position = 0;
        #[cfg_attr(creusot, invariant(position@ <= tiles@.len()))]
        while position < tiles.len() {
            hash_tiles.push(HashTile::from_tile(&tiles[position]));
            position += 1;
        }
        Some(hash_tiles)
    }

    /// The hash tile of a tree of `tree_size` entries that holds the hash at
    /// storage `index`, at the width the tree gives it. `None` when that tile
    /// starts at or past the end of the tree, or for an index of 2⁶² or more.
    #[must_use]
    pub fn storing(index: u64, tree_size: u64) -> Option<Self> {
        if index >= INDEX_LIMIT {
            return None;
        }
        let tile = Tile::from_index(TILE_HEIGHT, index).parent(0, tree_size)?;
        Some(HashTile::from_tile(&tile))
    }

    /// The [`tlog_tiles`] tile, for reading the hashes it holds.
    #[cfg_attr(creusot, ensures(tile_height(result) == TILE_HEIGHT@ && !tile_is_data(result)))]
    #[cfg_attr(creusot, ensures(tile_level(result) == level_of(self)))]
    #[cfg_attr(creusot, ensures(tile_index(result) == index_of(self)))]
    #[cfg_attr(creusot, ensures(tile_width(result) == width_of(self)))]
    #[must_use]
    pub fn tile(self) -> Tile {
        Tile::new(TILE_HEIGHT, self.level, self.index, self.width, false)
    }

    /// The tile's level. Level 0 holds the entry hashes.
    #[cfg_attr(creusot, ensures(result@ == level_of(self)))]
    #[must_use]
    pub fn level(self) -> u8 {
        self.level
    }

    /// The tile's index within its level.
    #[cfg_attr(creusot, ensures(result@ == index_of(self)))]
    #[must_use]
    pub fn index(self) -> u64 {
        self.index
    }

    /// The number of hashes the tile holds, [`TILE_WIDTH`] for a full tile.
    #[cfg_attr(creusot, ensures(result@ == width_of(self)))]
    #[must_use]
    pub fn width(self) -> u32 {
        self.width
    }
}

#[cfg(test)]
mod tests;
#[cfg(creusot)]
#[expect(dead_code, reason = "a theorem is proved, never called")]
mod theorems;
