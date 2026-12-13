//! Reading the level, the index and the width of a [`TilePath`] from a path.

use crate::{
    TILE_WIDTH,
    TilePath,
    characters::{
        DIGITS,
        ENTRIES,
        TILE,
    },
};
#[cfg(creusot)]
use crate::{
    lemmas::{
        concat_cancel,
        digits_value_push,
        rendered_parts,
        split_is_unique,
    },
    logic::{
        self,
        after_kind_text,
        after_tile_text,
        digits_value,
        encoded_index,
        index_of,
        is_digit,
        is_valid,
        kind_text,
        rendered,
        width_of,
    },
};
#[cfg(creusot)]
use creusot_std::{
    logic::Seq,
    macros::{
        ensures,
        invariant,
        proof_assert,
        snapshot,
    },
};
use split_first_char::SplitFirstChar;

/// The path that `text` names where a rendered path holds its parts: the
/// level or `entries` between the first two `/`, the index up to a `.`, and
/// the width after it. The caller checks that the path is valid and renders
/// to `text`.
#[cfg_attr(creusot, ensures(forall<path: TilePath> is_valid(path) && rendered(path) == text@
    ==> result == Some(path)))]
pub(crate) fn read(text: &str) -> Option<TilePath> {
    #[cfg(creusot)]
    proof_assert! {
        forall<path: TilePath> is_valid(path) && rendered(path) == text@ ==> {
            rendered_parts(path);
            text@ == TILE@.concat(after_tile_text(path))
        }
    };
    let after_tile = take_chars(text, &TILE)?;
    #[cfg(creusot)]
    proof_assert! {
        forall<path: TilePath> is_valid(path) && rendered(path) == text@ ==> {
            rendered_parts(path);
            concat_cancel(TILE@, after_tile@, after_tile_text(path));
            after_tile@ == after_tile_text(path)
        }
    };
    let (kind, after_kind) = after_tile.split_once('/')?;
    #[cfg(creusot)]
    proof_assert! {
        forall<path: TilePath> is_valid(path) && rendered(path) == text@ ==> {
            rendered_parts(path);
            split_is_unique(kind_text(path), after_kind_text(path), kind@, after_kind@, '/');
            kind@ == kind_text(path) && after_kind@ == after_kind_text(path)
        }
    };
    let (index, width) = read_index_and_width(after_kind)?;
    read_kind(kind, index, width)
}

/// The index and the width that `after_kind` holds, the text of a path after
/// its level or `entries` and the `/` after that: the index up to a `.`, and
/// the width after it, or [`TILE_WIDTH`] where there is no `.`. `None` for a
/// width above [`TILE_WIDTH`].
#[cfg_attr(creusot, ensures(forall<path: TilePath>
    is_valid(path) && after_kind@ == after_kind_text(path) ==> match result {
        Some((index, width)) => index@ == index_of(path) && width@ == width_of(path),
        None => false,
    }))]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the width is at most `TILE_WIDTH` when it narrows"
)]
fn read_index_and_width(after_kind: &str) -> Option<(u64, u32)> {
    let (index_text, width) = match after_kind.split_once('.') {
        Some((index_text, width_text)) => {
            #[cfg(creusot)]
            proof_assert! {
                forall<path: TilePath> is_valid(path) && after_kind@ == after_kind_text(path) ==> {
                    rendered_parts(path);
                    split_is_unique(
                        encoded_index(index_of(path)),
                        logic::width_text(width_of(path)),
                        index_text@,
                        width_text@,
                        '.',
                    );
                    width_of(path) != TILE_WIDTH@
                        && index_text@ == encoded_index(index_of(path))
                        && width_text@ == logic::width_text(width_of(path))
                }
            };
            (index_text, read_number(width_text))
        }
        None => (after_kind, u64::from(TILE_WIDTH)),
    };
    #[cfg(creusot)]
    proof_assert! {
        forall<path: TilePath> is_valid(path) && after_kind@ == after_kind_text(path) ==> {
            rendered_parts(path);
            index_text@ == encoded_index(index_of(path)) && width@ == width_of(path)
        }
    };
    if width > u64::from(TILE_WIDTH) {
        return None;
    }
    Some((read_number(index_text), width as u32))
}

/// The path at `index` and of `width` whose level or `entries` is `kind`: an
/// entry bundle for `entries`, and otherwise a hash tile at the level that
/// the digits of `kind` spell. `None` for a level above [`u8::MAX`].
#[cfg_attr(creusot, ensures(forall<path: TilePath>
    is_valid(path) && kind@ == kind_text(path) && index@ == index_of(path)
        && width@ == width_of(path) ==> result == Some(path)))]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the level is at most `u8::MAX` when it narrows"
)]
fn read_kind(kind: &str, index: u64, width: u32) -> Option<TilePath> {
    if matches!(take_chars(kind, &ENTRIES), Some(after) if after.is_empty()) {
        return Some(TilePath::Entries { index, width });
    }
    #[cfg(creusot)]
    proof_assert! { ENTRIES@.concat_empty(); ENTRIES@.concat(Seq::empty()) == ENTRIES@ };
    #[cfg(creusot)]
    proof_assert! {
        forall<path: TilePath> is_valid(path) && kind@ == kind_text(path) ==> {
            rendered_parts(path);
            match path {
                TilePath::Hashes { level, .. } => digits_value(kind@) == level@ && level@ <= 63,
                TilePath::Entries { .. } => false,
            }
        }
    };
    let level = read_number(kind);
    if level > u64::from(u8::MAX) {
        return None;
    }
    Some(TilePath::Hashes { level: level as u8, index, width })
}

/// `text` without `characters` at its start. `None` when it does not start
/// with them.
#[cfg_attr(creusot, ensures(match result {
    Some(rest) => text@ == characters@.concat(rest@),
    None => forall<rest: Seq<char>> text@ != characters@.concat(rest),
}))]
fn take_chars<'text>(text: &'text str, characters: &[char]) -> Option<&'text str> {
    let mut rest = text;
    let mut position = 0;
    #[cfg_attr(creusot, invariant(position@ <= characters@.len()))]
    #[cfg_attr(creusot, invariant(text@ == characters@.subsequence(0, position@).concat(rest@)))]
    while position < characters.len() {
        let (first, after) = rest.split_first_char()?;
        if first != characters[position] {
            #[cfg(creusot)]
            proof_assert! { text@[position@] == first };
            return None;
        }
        #[cfg(creusot)]
        proof_assert! {
            characters@.subsequence(0, position@ + 1)
                == characters@.subsequence(0, position@).concat(Seq::singleton(first))
        };
        #[cfg(creusot)]
        proof_assert! {
            text@ == characters@.subsequence(0, position@).concat(Seq::singleton(first)).concat(after@)
        };
        rest = after;
        position += 1;
    }
    #[cfg(creusot)]
    proof_assert! { characters@.subsequence(0, characters@.len()) == characters@ };
    Some(rest)
}

/// The number that the decimal digits of `text` spell, with every other
/// character skipped. A number above [`u64::MAX`] reads as [`u64::MAX`].
#[cfg_attr(creusot, ensures(digits_value(text@) <= u64::MAX@ ==> result@ == digits_value(text@)))]
fn read_number(text: &str) -> u64 {
    let mut value: u64 = 0;
    let mut rest = text;
    #[cfg(creusot)]
    let mut done = snapshot! { Seq::empty() };
    #[cfg_attr(creusot, invariant(text@ == done.concat(rest@)))]
    #[cfg_attr(creusot, invariant(value@ == if digits_value(*done) <= u64::MAX@ {
        digits_value(*done)
    } else {
        u64::MAX@
    }))]
    while let Some((first, after)) = rest.split_first_char() {
        if let Some(digit) = digit_value(first) {
            value = value.saturating_mul(10).saturating_add(digit);
        }
        #[cfg(creusot)]
        proof_assert! { digits_value_push(*done, first); text@ == done.concat(Seq::singleton(first)).concat(after@) };
        #[cfg(creusot)]
        {
            done = snapshot! { done.concat(Seq::singleton(first)) };
        }
        rest = after;
    }
    #[cfg(creusot)]
    proof_assert! { done.concat_empty(); text@ == *done };
    value
}

/// The value of `character` as a decimal digit. `None` for any other
/// character.
#[cfg_attr(creusot, ensures(match result {
    Some(value) => is_digit(character) && value@ == character@ - 48,
    None => !is_digit(character),
}))]
fn digit_value(character: char) -> Option<u64> {
    let mut value = 0;
    #[cfg_attr(creusot, invariant(value@ <= DIGITS@.len()))]
    #[cfg_attr(creusot, invariant(forall<other> 0 <= other && other < value@
        ==> DIGITS@[other]@ != character@))]
    while value < DIGITS.len() {
        if DIGITS[value] == character {
            return Some(value as u64);
        }
        value += 1;
    }
    None
}
