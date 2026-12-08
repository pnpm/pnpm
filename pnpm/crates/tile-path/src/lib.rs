//! The [tlog-tiles](https://c2sp.org/tlog-tiles) resource paths: hash tiles
//! at `tile/<L>/<N>[.p/<W>]` and entry bundles at
//! `tile/entries/<N>[.p/<W>]`, relative to the log's URL prefix.
//!
//! Creusot proves each function against a specification of the text a path
//! renders to, see `pnpm/VERIFICATION.md`. A path is valid when tlog-tiles
//! allows its width and, for a hash tile, its level. No function here panics.
//! [`TilePath::from_str`] accepts a text only when it is the rendering of a
//! valid [`TilePath`], and returns that path, and it accepts the rendering of
//! every valid [`TilePath`]. [`Display`] writes the rendering, and a valid
//! hash tile path converted to a [`Tile`] and back is unchanged.
//!
//! [`Display`]: fmt::Display

#[cfg(creusot)]
pub mod lemmas;
#[cfg(creusot)]
pub mod logic;

pub use pnpm_hash_tiles::TILE_WIDTH;

mod characters;
mod read;
mod render;

#[cfg(creusot)]
use creusot_std::macros::ensures;
#[cfg(creusot)]
use logic::{
    index_of,
    is_valid,
    partial_entries_text,
    rendered,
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
use pnpm_hash_tiles::HashTile;
#[cfg(creusot)]
use pnpm_hash_tiles::{
    TILE_HEIGHT,
    logic as hash_tile,
};
use std::{
    error::Error,
    fmt,
    str::FromStr,
};
use tlog_tiles::Tile;

/// A tile resource of a tiled log.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(creusot), derive(PartialEq, Eq, Hash))]
pub enum TilePath {
    /// A tile of Merkle tree hashes.
    Hashes {
        /// The tile's level; level 0 holds entry hashes.
        level: u8,
        /// The tile's index within its level.
        index: u64,
        /// The number of hashes, [`TILE_WIDTH`] for a full tile.
        width: u32,
    },
    /// A bundle of entries.
    Entries {
        /// The bundle's index.
        index: u64,
        /// The number of entries, [`TILE_WIDTH`] for a full bundle.
        width: u32,
    },
}

/// Why a tile path was rejected.
#[derive(Debug, Clone)]
#[cfg_attr(not(creusot), derive(PartialEq, Eq))]
pub struct TilePathError {
    path: String,
}

impl From<HashTile> for TilePath {
    #[cfg_attr(creusot, ensures(is_valid(result)))]
    #[cfg_attr(creusot, ensures(match result {
        TilePath::Hashes { level, index, width } => level@ == hash_tile::level_of(tile)
            && index@ == hash_tile::index_of(tile) && width@ == hash_tile::width_of(tile),
        TilePath::Entries { .. } => false,
    }))]
    fn from(tile: HashTile) -> Self {
        TilePath::Hashes { level: tile.level(), index: tile.index(), width: tile.width() }
    }
}

impl TilePath {
    /// The path of a hash tile computed by [`tlog_tiles`]. `None` for a tile
    /// that [`HashTile::of_tile`] rejects.
    #[cfg_attr(creusot, ensures(match result {
        Some(path) => is_valid(path) && match path {
            TilePath::Hashes { level, index, width } => tile_height(*tile) == TILE_HEIGHT@
                && !tile_is_data(*tile) && tile_level(*tile) == level@
                && tile_index(*tile) == index@ && tile_width(*tile) == width@,
            TilePath::Entries { .. } => false,
        },
        None => !(tile_height(*tile) == TILE_HEIGHT@ && !tile_is_data(*tile)
            && is_well_formed(*tile)),
    }))]
    #[must_use]
    pub fn of_tile(tile: &Tile) -> Option<Self> {
        HashTile::of_tile(tile).map(TilePath::from)
    }

    /// The [`tlog_tiles`] tile this hash tile path names, for reading hashes
    /// through [`tlog_tiles::TileHashReader`]. `None` for an entry bundle, or
    /// for a level or width that [`HashTile::new`] rejects.
    #[cfg_attr(creusot, ensures(match result {
        Some(tile) => is_valid(self) && match self {
            TilePath::Hashes { level, index, width } => tile_height(tile) == TILE_HEIGHT@
                && !tile_is_data(tile) && tile_level(tile) == level@
                && tile_index(tile) == index@ && tile_width(tile) == width@,
            TilePath::Entries { .. } => false,
        },
        None => match self {
            TilePath::Hashes { .. } => !is_valid(self),
            TilePath::Entries { .. } => true,
        },
    }))]
    #[must_use]
    pub fn to_tile(self) -> Option<Tile> {
        match self {
            TilePath::Hashes { level, index, width } => {
                HashTile::new(level, index, width).map(HashTile::tile)
            }
            TilePath::Entries { .. } => None,
        }
    }

    /// Whether the tile is full, and so immutable.
    #[cfg_attr(creusot, ensures(result == (width_of(self) == TILE_WIDTH@)))]
    #[must_use]
    pub const fn is_full(self) -> bool {
        self.width() == TILE_WIDTH
    }

    /// The path prefix under which partial entry bundles of `index` are
    /// stored (`tile/entries/<N>.p`), without a trailing `/`.
    #[cfg_attr(creusot, ensures(result@ == partial_entries_text(index@)))]
    #[must_use]
    pub fn partial_entries_prefix(index: u64) -> String {
        render::partial_entries_prefix(index)
    }

    /// The index of the tile within its level, or of the bundle.
    #[cfg_attr(creusot, ensures(result@ == index_of(self)))]
    const fn index(self) -> u64 {
        match self {
            TilePath::Hashes { index, .. } | TilePath::Entries { index, .. } => index,
        }
    }

    /// The number of hashes or entries the tile holds.
    #[cfg_attr(creusot, ensures(result@ == width_of(self)))]
    const fn width(self) -> u32 {
        match self {
            TilePath::Hashes { width, .. } | TilePath::Entries { width, .. } => width,
        }
    }

    /// Whether tlog-tiles allows the path: a width from 1 to [`TILE_WIDTH`],
    /// and for a hash tile, a level that [`HashTile::new`] accepts.
    #[cfg_attr(creusot, ensures(result == is_valid(self)))]
    fn is_valid(self) -> bool {
        match self {
            TilePath::Hashes { level, index, width } => {
                HashTile::new(level, index, width).is_some()
            }
            TilePath::Entries { width, .. } => matches!(width, 1..=TILE_WIDTH),
        }
    }
}

// `Display` for `TilePath` and for `TilePathError` calls
// `Formatter::write_str` rather than `write!` or a derive, because both build
// `fmt::Arguments`, which `creusot-std` gives no contract.
impl fmt::Display for TilePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&render::render(*self))
    }
}

impl FromStr for TilePath {
    type Err = TilePathError;

    #[cfg_attr(creusot, ensures(match result {
        Ok(path) => is_valid(path) && rendered(path) == text@,
        Err(_) => true,
    }))]
    #[cfg_attr(creusot, ensures(forall<path: TilePath> is_valid(path) && rendered(path) == text@
        ==> result == Ok(path)))]
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match read::read(text) {
            Some(path) if path.is_valid() && render::render(path) == text => Ok(path),
            Some(_) | None => Err(TilePathError { path: text.to_owned() }),
        }
    }
}

impl fmt::Display for TilePathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("not a tile path: ")?;
        formatter.write_str(&self.path)
    }
}

impl Error for TilePathError {}

#[cfg(test)]
mod tests;
#[cfg(creusot)]
#[expect(dead_code, reason = "a theorem is proved, never called")]
mod theorems;
