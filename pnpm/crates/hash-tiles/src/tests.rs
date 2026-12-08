use super::{
    HashTile,
    INDEX_LIMIT,
    TILE_HEIGHT,
    TILE_WIDTH,
    TREE_SIZE_LIMIT,
};
use pretty_assertions::assert_eq;
use tlog_tiles::Tile;

/// The fields of `tile`, to compare with those of a [`HashTile`].
fn fields(tile: &Tile) -> (u8, u64, u32) {
    (tile.level(), tile.level_index(), tile.width())
}

/// The fields of `hash_tile`, to compare with those of a [`Tile`].
fn hash_tile_fields(hash_tile: HashTile) -> (u8, u64, u32) {
    (hash_tile.level(), hash_tile.index(), hash_tile.width())
}

#[test]
fn limits_are_the_shifts_they_stand_for() {
    assert_eq!(TILE_WIDTH, 1 << TILE_HEIGHT);
    assert_eq!(TREE_SIZE_LIMIT, 1 << (TILE_HEIGHT * (63 / TILE_HEIGHT)));
    assert_eq!(INDEX_LIMIT, 1 << 62);
}

#[test]
fn new_accepts_what_tlog_tiles_accepts() {
    for (level, width) in [(0, 1), (0, TILE_WIDTH), (63, 1), (63, TILE_WIDTH)] {
        let hash_tile = HashTile::new(level, 5, width).unwrap();
        assert_eq!(hash_tile_fields(hash_tile), (level, 5, width));
    }
    for (level, width) in [(64, 1), (0, 0), (0, TILE_WIDTH + 1), (u8::MAX, u32::MAX)] {
        let hash_tile = HashTile::new(level, 5, width);
        assert_eq!(hash_tile.map(hash_tile_fields), None, "level {level}, width {width}");
    }
}

#[test]
fn of_tile_takes_hash_tiles_of_the_tile_height_only() {
    let tile = Tile::new(TILE_HEIGHT, 2, 7, 9, false);
    let hash_tile = HashTile::of_tile(&tile).unwrap();
    assert_eq!(hash_tile_fields(hash_tile), fields(&tile));
    for tile in
        [Tile::new(TILE_HEIGHT, 2, 7, 9, true), Tile::new(2, 0, 0, 1, false), Tile::default()]
    {
        assert_eq!(HashTile::of_tile(&tile).map(hash_tile_fields), None, "{tile:?}");
    }
}

#[test]
fn tile_round_trips() {
    for (level, index, width) in [(0, 0, 1), (1, 5, 9), (63, u64::MAX, TILE_WIDTH)] {
        let hash_tile = HashTile::new(level, index, width).unwrap();
        let tile = hash_tile.tile();
        assert_eq!((tile.height(), tile.is_data()), (TILE_HEIGHT, false));
        let round_trip = HashTile::of_tile(&tile).map(hash_tile_fields);
        assert_eq!(round_trip, Some(hash_tile_fields(hash_tile)));
    }
}

#[test]
fn new_tiles_lists_what_tlog_tiles_lists() {
    let sizes = [0, 1, 255, 256, 257, 65_536, 70_000];
    let pairs = sizes
        .into_iter()
        .flat_map(|old| {
            sizes
                .into_iter()
                .map(move |new| (old, new))
        })
        .filter(|(old, new)| old <= new)
        .chain([
            (TREE_SIZE_LIMIT - 70_000, TREE_SIZE_LIMIT - 1),
            (TREE_SIZE_LIMIT - 1, TREE_SIZE_LIMIT - 1),
        ]);
    for (old_tree_size, new_tree_size) in pairs {
        let expected: Vec<_> = Tile::new_tiles(TILE_HEIGHT, old_tree_size, new_tree_size)
            .iter()
            .map(fields)
            .collect();
        let hash_tiles: Vec<_> = HashTile::new_tiles(old_tree_size, new_tree_size)
            .unwrap()
            .into_iter()
            .map(hash_tile_fields)
            .collect();
        assert_eq!(hash_tiles, expected, "from {old_tree_size} to {new_tree_size}");
    }
}

#[test]
fn new_tiles_declines_a_tree_at_the_size_limit() {
    for (old_tree_size, new_tree_size) in
        [(0, TREE_SIZE_LIMIT), (TREE_SIZE_LIMIT, TREE_SIZE_LIMIT), (u64::MAX, u64::MAX)]
    {
        let hash_tiles = HashTile::new_tiles(old_tree_size, new_tree_size);
        assert!(hash_tiles.is_none(), "from {old_tree_size} to {new_tree_size}: {hash_tiles:?}");
    }
    let unchanged = HashTile::new_tiles(TREE_SIZE_LIMIT - 1, TREE_SIZE_LIMIT - 1);
    assert_eq!(unchanged.map(|hash_tiles| hash_tiles.len()), Some(0));
}

#[test]
fn storing_finds_the_tile_tlog_tiles_finds() {
    let tree_sizes = [1, 2, 255, 256, 257, 70_000, TREE_SIZE_LIMIT - 1, u64::MAX];
    let indexes = (0..1_000).chain([65_535, 140_000, 1 << 40, INDEX_LIMIT - 1]);
    for index in indexes {
        for tree_size in tree_sizes {
            let expected = Tile::from_index(TILE_HEIGHT, index).parent(0, tree_size);
            let found = HashTile::storing(index, tree_size);
            assert_eq!(
                found.map(hash_tile_fields),
                expected.as_ref().map(fields),
                "index {index}, tree size {tree_size}",
            );
        }
    }
}

#[test]
fn storing_declines_an_index_at_the_index_limit() {
    for index in [INDEX_LIMIT, u64::MAX] {
        let hash_tile = HashTile::storing(index, u64::MAX);
        assert_eq!(hash_tile.map(hash_tile_fields), None, "index {index}");
    }
}
