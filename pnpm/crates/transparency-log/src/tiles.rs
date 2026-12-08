//! The [tlog-tiles](https://c2sp.org/tlog-tiles) resource paths: hash tiles
//! at `tile/<L>/<N>[.p/<W>]` and entry bundles at
//! `tile/entries/<N>[.p/<W>]`, relative to the log's URL prefix.

pub use pnpm_hash_tiles::{
    HashTile,
    TILE_HEIGHT,
    TILE_WIDTH,
};
pub use pnpm_tile_path::{
    TilePath,
    TilePathError,
};
