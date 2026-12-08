//! The [`tlog_tiles`] methods that build a [`Tile`], stated over its height,
//! level, index and width.
//!
//! A [`Tile`] keeps its fields private, so each field has an opaque logic
//! function, such as [`tile_level`]. [`Tile::new`] panics on a tile that
//! [`is_tile`] rejects, but `Tile::default()` builds a tile of height 0, so
//! no axiom says that every tile is well formed. Each contract that returns
//! a tile says whether that tile is.
//!
//! These contracts leave out the hashing and the proofs, which no verified
//! crate calls.
//!
//! No test runs these methods. Each contract was checked against the
//! running method when it was written.

use creusot_std::{
    logic::Int,
    macros::{
        ensures,
        extern_spec,
        logic,
        requires,
    },
};
use tlog_tiles::Tile;

/// The height of `tile`: a full tile holds 2^height hashes.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn tile_height(tile: Tile) -> Int {
    dead
}

/// The level of `tile` among the tiles of its height. Level 0 holds the
/// entry hashes.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn tile_level(tile: Tile) -> Int {
    dead
}

/// The index of `tile` within its level.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn tile_index(tile: Tile) -> Int {
    dead
}

/// The number of hashes `tile` holds.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn tile_width(tile: Tile) -> Int {
    dead
}

/// Whether `tile` holds entries rather than hashes.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn tile_is_data(tile: Tile) -> bool {
    dead
}

/// Whether [`Tile::new`] builds a tile of `height`, `level` and `width`
/// rather than panicking.
#[logic(open)]
pub fn is_tile(height: Int, level: Int, width: Int) -> bool {
    pearlite! {
        1 <= height && height <= 30 && 0 <= level && level < 64
            && 1 <= width && width <= height.pow2()
    }
}

/// Whether [`Tile::new`] would build `tile`.
#[logic(open)]
pub fn is_well_formed(tile: Tile) -> bool {
    pearlite! { is_tile(tile_height(tile), tile_level(tile), tile_width(tile)) }
}

extern_spec! {
    impl Tile {
        #[requires(is_tile(height@, level@, width@))]
        #[ensures(tile_height(result) == height@ && tile_level(result) == level@)]
        #[ensures(tile_index(result) == index@ && tile_width(result) == width@)]
        #[ensures(tile_is_data(result) == is_data)]
        fn new(height: u8, level: u8, index: u64, width: u32, is_data: bool) -> Tile;

        #[ensures(result@ == tile_height(*self))]
        fn height(&self) -> u8;

        #[ensures(result@ == tile_level(*self))]
        fn level(&self) -> u8;

        #[ensures(result@ == tile_index(*self))]
        fn level_index(&self) -> u64;

        #[ensures(result@ == tile_width(*self))]
        fn width(&self) -> u32;

        #[ensures(result == tile_is_data(*self))]
        fn is_data(&self) -> bool;

        // The method shifts `new_tree_size` right by `height` bits more at
        // each level, until nothing is left. From the size this precondition
        // excludes, the shift reaches 64 bits, which panics where overflow
        // checks are on and is masked to fewer bits where they are off.
        #[requires(1 <= height@ && height@ <= 30)]
        #[requires(new_tree_size@ < (height@ * (63 / height@)).pow2())]
        #[ensures(forall<position> 0 <= position && position < result@.len() ==>
            tile_height(result@[position]) == height@
                && !tile_is_data(result@[position])
                && is_well_formed(result@[position]))]
        fn new_tiles(height: u8, old_tree_size: u64, new_tree_size: u64) -> Vec<Tile>;

        // A storage index of 2^62 or more is outside what a test of this
        // contract covers.
        #[requires(1 <= height@ && height@ <= 30 && index@ < 62.pow2())]
        #[ensures(tile_height(result) == height@ && !tile_is_data(result))]
        #[ensures(is_well_formed(result))]
        #[ensures(tile_level(result) * height@ < 64)]
        #[ensures(tile_index(result) * height@.pow2() <= index@)]
        fn from_index(height: u8, index: u64) -> Tile;

        // The method shifts by `levels` times the height bits, and adds a
        // full tile's width to the start of the parent tile.
        #[requires(is_well_formed(*self))]
        #[requires((tile_level(*self) + levels@) * tile_height(*self) < 64)]
        #[requires((tile_index(*self) + 1) * tile_height(*self).pow2() <= u64::MAX@)]
        #[ensures(match result {
            Some(parent) => tile_height(parent) == tile_height(*self)
                && tile_level(parent) == tile_level(*self) + levels@
                && tile_is_data(parent) == tile_is_data(*self)
                && is_well_formed(parent),
            None => true,
        })]
        fn parent(&self, levels: u8, tree_size: u64) -> Option<Tile>;
    }
}
