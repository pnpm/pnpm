//! The contracts in `tlog_tiles_model`. Each opaque logic function there
//! reads as the `Tile` getter whose contract states it: `tile_height` as
//! `Tile::height`, `tile_level` as `Tile::level`, `tile_index` as
//! `Tile::level_index`, `tile_width` as `Tile::width` and `tile_is_data` as
//! `Tile::is_data`.

use super::config;
use proptest::{
    prelude::*,
    sample::select,
};
use tlog_tiles::Tile;

/// `tlog_tiles_model::is_tile`.
fn is_tile(height: u8, level: u8, width: u32) -> bool {
    (1..=30).contains(&height) && level < 64 && (1..=1_u64 << height).contains(&u64::from(width))
}

/// `tlog_tiles_model::is_well_formed`.
fn is_well_formed(tile: &Tile) -> bool {
    is_tile(tile.height(), tile.level(), tile.width())
}

fn heights() -> impl Strategy<Value = u8> {
    1_u8..=30
}

/// Widths that a tile of `height` may have, often a full tile's or 1.
fn widths(height: u8) -> impl Strategy<Value = u32> {
    let full = 1_u32 << height;
    let anywhere = 1..=full;
    let ends = select(vec![1, full]);
    prop_oneof![anywhere, ends]
}

/// The arguments of `Tile::new` that its precondition admits.
fn tile_arguments() -> impl Strategy<Value = (u8, u8, u64, u32, bool)> {
    heights()
        .prop_flat_map(|height| {
            (Just(height), 0_u8..64, any::<u64>(), widths(height), any::<bool>())
        })
}

/// A height and the old and new tree sizes of a growth, where the new size
/// is below the bound the precondition sets and the old size is near it,
/// so that the growth spans few tiles.
fn tree_growths() -> impl Strategy<Value = (u8, u64, u64)> {
    heights()
        .prop_flat_map(|height| {
            let bound = 1_u64 << (u32::from(height) * (63 / u32::from(height)));
            let anywhere = 0..bound;
            let near_bound = bound - 4096..bound;
            let near_zero = 0_u64..4096;
            let new_size = prop_oneof![anywhere, near_bound, near_zero];
            (Just(height), new_size, -2048_i64..2048).prop_map(|(height, new_size, change)| {
                let old_size = new_size.saturating_add_signed(change);
                (height, old_size, new_size)
            })
        })
}

/// A tile and the arguments of `Tile::parent` that its precondition admits:
/// the tile's level plus the levels climbed, times its height, is below 64,
/// and the tile's index leaves room for a full tile below `u64::MAX`.
fn parent_arguments() -> impl Strategy<Value = (Tile, u8, u64)> {
    heights()
        .prop_flat_map(|height| {
            let top_level = 63 / height;
            let index_end = u64::MAX >> height;
            (0..=top_level).prop_flat_map(move |level| {
                let any_index = 0..index_end;
                let near_zero = 0_u64..64;
                let near_end = index_end - 64..index_end;
                let index = prop_oneof![any_index, near_zero, near_end];
                let any_tree_size = any::<u64>();
                let small_tree_size = 0_u64..1 << 20;
                let tree_size = prop_oneof![any_tree_size, small_tree_size];
                (
                    Just(level),
                    0..=top_level - level,
                    index,
                    widths(height),
                    any::<bool>(),
                    tree_size,
                )
                    .prop_map(
                        move |(level, levels, index, width, is_data, tree_size)| {
                            (Tile::new(height, level, index, width, is_data), levels, tree_size)
                        },
                    )
            })
        })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn new_matches_model((height, level, index, width, is_data) in tile_arguments()) {
        prop_assert!(is_tile(height, level, width));
        let tile = Tile::new(height, level, index, width, is_data);
        prop_assert_eq!(tile.height(), height);
        prop_assert_eq!(tile.level(), level);
        prop_assert_eq!(tile.level_index(), index);
        prop_assert_eq!(tile.width(), width);
        prop_assert_eq!(tile.is_data(), is_data);
    }

    #[test]
    fn new_tiles_matches_model((height, old_size, new_size) in tree_growths()) {
        for tile in Tile::new_tiles(height, old_size, new_size) {
            prop_assert_eq!(tile.height(), height);
            prop_assert!(!tile.is_data(), "{tile:?}");
            prop_assert!(is_well_formed(&tile), "{tile:?}");
        }
    }

    /// The indexes stop below 2^62, where the precondition does.
    #[test]
    fn from_index_matches_model(
        height in heights(),
        index in prop_oneof![
            0..1_u64 << 62,
            (1_u64 << 62) - 4096..1_u64 << 62,
            Just((1_u64 << 62) - 1),
            Just(0),
            0_u64..4096,
        ],
    ) {
        let tile = Tile::from_index(height, index);
        prop_assert_eq!(tile.height(), height);
        prop_assert!(!tile.is_data(), "{tile:?}");
        prop_assert!(is_well_formed(&tile), "{tile:?}");
        prop_assert!(u32::from(tile.level()) * u32::from(height) < 64, "{tile:?}");
        prop_assert!(u128::from(tile.level_index()) << height <= u128::from(index), "{tile:?}");
    }

    #[test]
    fn parent_matches_model((tile, levels, tree_size) in parent_arguments()) {
        if let Some(parent) = tile.parent(levels, tree_size) {
            prop_assert_eq!(parent.height(), tile.height());
            prop_assert_eq!(u32::from(parent.level()), u32::from(tile.level()) + u32::from(levels));
            prop_assert_eq!(parent.is_data(), tile.is_data());
            prop_assert!(is_well_formed(&parent), "{parent:?}");
        }
    }
}
