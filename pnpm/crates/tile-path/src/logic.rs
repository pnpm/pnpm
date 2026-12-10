//! The text a [`TilePath`] renders to, and which paths are valid.

use crate::{
    TilePath,
    characters::{
        DIGITS,
        ENTRIES,
        PARTIAL,
        TILE,
    },
};
use creusot_std::{
    logic::{
        Int,
        Seq,
    },
    macros::{
        ensures,
        logic,
        requires,
        variant,
    },
};
use pnpm_hash_tiles::{
    TILE_WIDTH,
    logic::is_hash_tile,
};

/// The character of `digit`, a number from 0 to 9.
#[logic(open(crate))]
pub fn digit_char(digit: Int) -> char {
    pearlite! { DIGITS@[digit] }
}

/// Whether `character` is a decimal digit.
#[logic(open)]
pub fn is_digit(character: char) -> bool {
    pearlite! { 48 <= character@ && character@ <= 57 }
}

/// The number that the decimal digits of `text` spell when every other
/// character is skipped: 0 for a text without digits.
#[logic(open)]
#[variant(text.len())]
#[ensures(result >= 0)]
pub fn digits_value(text: Seq<char>) -> Int {
    pearlite! {
        if text.len() == 0 {
            0
        } else if is_digit(text[text.len() - 1]) {
            digits_value(text.init()) * 10 + (text[text.len() - 1]@ - 48)
        } else {
            digits_value(text.init())
        }
    }
}

/// The decimal digits of `value`, without leading zeros.
#[logic(open(crate))]
#[variant(value)]
#[requires(value >= 0)]
pub fn decimal(value: Int) -> Seq<char> {
    pearlite! {
        if value < 10 {
            Seq::singleton(digit_char(value))
        } else {
            decimal(value / 10).concat(Seq::singleton(digit_char(value % 10)))
        }
    }
}

/// The three digits of `value`, a number below 1000, with leading zeros.
#[logic(open(crate))]
pub fn group(value: Int) -> Seq<char> {
    pearlite! {
        Seq::singleton(digit_char(value / 100))
            .concat(Seq::singleton(digit_char(value / 10 % 10)))
            .concat(Seq::singleton(digit_char(value % 10)))
    }
}

/// The `x<NNN>/` path element of the group of three digits `value`.
#[logic(open(crate))]
pub fn index_element(value: Int) -> Seq<char> {
    pearlite! { Seq::singleton('x').concat(group(value)).concat(Seq::singleton('/')) }
}

/// The `x<NNN>/` path elements of an index whose quotient by 1000 is
/// `thousands`, the most significant first. There are none when `thousands`
/// is 0.
#[logic(open(crate))]
#[variant(thousands)]
#[requires(thousands >= 0)]
pub fn index_prefix(thousands: Int) -> Seq<char> {
    pearlite! {
        if thousands == 0 {
            Seq::empty()
        } else {
            index_prefix(thousands / 1000).concat(index_element(thousands % 1000))
        }
    }
}

/// The path elements of `index`: its `x<NNN>/` elements, then its last three
/// digits.
#[logic(open(crate))]
#[requires(index >= 0)]
pub fn encoded_index(index: Int) -> Seq<char> {
    pearlite! { index_prefix(index / 1000).concat(group(index % 1000)) }
}

/// What follows the index in the path of a tile of `width`: nothing for a
/// full tile, and `.p/<W>` for a partial one.
#[logic(open(crate))]
#[requires(width >= 0)]
pub fn width_suffix(width: Int) -> Seq<char> {
    pearlite! {
        if width == TILE_WIDTH@ {
            Seq::empty()
        } else {
            PARTIAL@.concat(Seq::singleton('/')).concat(decimal(width))
        }
    }
}

/// The path element after `tile/`: the level of a hash tile, or `entries`.
#[logic(open(crate))]
pub fn kind_text(path: TilePath) -> Seq<char> {
    pearlite! {
        match path {
            TilePath::Hashes { level, .. } => decimal(level@),
            TilePath::Entries { .. } => ENTRIES@,
        }
    }
}

/// The index of `path`.
#[logic(open)]
pub fn index_of(path: TilePath) -> Int {
    pearlite! {
        match path {
            TilePath::Hashes { index, .. } => index@,
            TilePath::Entries { index, .. } => index@,
        }
    }
}

/// The width of `path`.
#[logic(open)]
pub fn width_of(path: TilePath) -> Int {
    pearlite! {
        match path {
            TilePath::Hashes { width, .. } => width@,
            TilePath::Entries { width, .. } => width@,
        }
    }
}

/// The text of `path` after its index: the index's path elements, then
/// the width suffix.
#[logic(open(crate))]
pub fn after_kind_text(path: TilePath) -> Seq<char> {
    pearlite! { encoded_index(index_of(path)).concat(width_suffix(width_of(path))) }
}

/// The text of `path` after `tile/`.
#[logic(open(crate))]
pub fn after_tile_text(path: TilePath) -> Seq<char> {
    pearlite! { kind_text(path).concat(Seq::singleton('/')).concat(after_kind_text(path)) }
}

/// The text after the `.` of a partial tile of `width`: `p/<W>`.
#[logic(open(crate))]
#[requires(width >= 0)]
pub fn width_text(width: Int) -> Seq<char> {
    pearlite! { Seq::singleton('p').concat(Seq::singleton('/')).concat(decimal(width)) }
}

/// The text that `path` renders to.
#[logic(open(crate))]
pub fn rendered(path: TilePath) -> Seq<char> {
    pearlite! {
        TILE@
            .concat(kind_text(path))
            .concat(Seq::singleton('/'))
            .concat(encoded_index(index_of(path)))
            .concat(width_suffix(width_of(path)))
    }
}

/// The path prefix under which the partial entry bundles of `index` are
/// stored: `tile/entries/<N>.p`.
#[logic(open(crate))]
#[requires(index >= 0)]
pub fn partial_entries_text(index: Int) -> Seq<char> {
    pearlite! {
        TILE@
            .concat(ENTRIES@)
            .concat(Seq::singleton('/'))
            .concat(encoded_index(index))
            .concat(PARTIAL@)
    }
}

/// Whether tlog-tiles allows `path`: a width from 1 to [`TILE_WIDTH`], and
/// for a hash tile, a level that [`tlog_tiles::Tile::new`] accepts.
#[logic(open)]
pub fn is_valid(path: TilePath) -> bool {
    pearlite! {
        match path {
            TilePath::Hashes { level, width, .. } => is_hash_tile(level@, width@),
            TilePath::Entries { width, .. } => 1 <= width@ && width@ <= TILE_WIDTH@,
        }
    }
}
