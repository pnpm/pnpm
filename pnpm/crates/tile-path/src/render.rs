//! The text of a [`TilePath`], written one character at a time.

#[cfg(creusot)]
use crate::logic::{
    decimal,
    digit_char,
    encoded_index,
    group,
    index_element,
    index_prefix,
    kind_text,
    partial_entries_text,
    rendered,
    width_suffix,
};
use crate::{
    TILE_WIDTH,
    TilePath,
    characters::{
        DIGITS,
        ENTRIES,
        PARTIAL,
        TILE,
    },
};
#[cfg(creusot)]
use creusot_std::{
    logic::Seq,
    macros::{
        ensures,
        invariant,
        proof_assert,
        requires,
        snapshot,
    },
};

/// The base of the groups of three digits that an index is written in.
const GROUP_BASE: u64 = 1000;

/// The text that `path` renders to.
#[cfg_attr(creusot, ensures(result@ == rendered(path)))]
pub(crate) fn render(path: TilePath) -> String {
    let mut text = String::new();
    push_chars(&mut text, &TILE);
    #[cfg(creusot)]
    proof_assert! { Seq::empty().concat(TILE@) == TILE@ };
    push_kind(&mut text, path);
    text.push('/');
    push_index(&mut text, path.index());
    push_width_suffix(&mut text, path.width());
    text
}

/// The path prefix under which the partial entry bundles of `index` are
/// stored.
#[cfg_attr(creusot, ensures(result@ == partial_entries_text(index@)))]
pub(crate) fn partial_entries_prefix(index: u64) -> String {
    let mut text = String::new();
    push_chars(&mut text, &TILE);
    #[cfg(creusot)]
    proof_assert! { Seq::empty().concat(TILE@) == TILE@ };
    push_chars(&mut text, &ENTRIES);
    text.push('/');
    push_index(&mut text, index);
    push_chars(&mut text, &PARTIAL);
    text
}

/// Appends `characters` to `text`.
#[cfg_attr(creusot, ensures((^text)@ == (*text)@.concat(characters@)))]
fn push_chars(text: &mut String, characters: &[char]) {
    #[cfg(creusot)]
    let start = snapshot! { (*text)@ };
    let mut position = 0;
    #[cfg_attr(creusot, invariant(position@ <= characters@.len()))]
    #[cfg_attr(creusot, invariant(text@ == start.concat(characters@.subsequence(0, position@))))]
    while position < characters.len() {
        text.push(characters[position]);
        position += 1;
    }
}

/// Appends the path element after `tile/`: the level of a hash tile, or
/// `entries`.
#[cfg_attr(creusot, ensures((^text)@ == (*text)@.concat(kind_text(path))))]
fn push_kind(text: &mut String, path: TilePath) {
    match path {
        TilePath::Hashes { level, .. } => push_decimal(text, u64::from(level)),
        TilePath::Entries { .. } => push_chars(text, &ENTRIES),
    }
}

/// Appends what follows the index in the path of a tile of `width`: nothing
/// for a full tile, and `.p/<W>` for a partial one.
#[cfg_attr(creusot, ensures((^text)@ == (*text)@.concat(width_suffix(width@))))]
fn push_width_suffix(text: &mut String, width: u32) {
    if width != TILE_WIDTH {
        push_chars(text, &PARTIAL);
        text.push('/');
        push_decimal(text, u64::from(width));
    }
}

/// Appends the decimal digits of `value`, without leading zeros.
#[cfg_attr(creusot, ensures((^text)@ == (*text)@.concat(decimal(value@))))]
fn push_decimal(text: &mut String, value: u64) {
    if value >= 10 {
        push_decimal(text, value / 10);
    }
    text.push(digit(value % 10));
}

/// Appends the path elements of `index`: an `x<NNN>/` element for each group
/// of three digits but the last, then the last group.
#[cfg_attr(creusot, ensures((^text)@ == (*text)@.concat(encoded_index(index@))))]
fn push_index(text: &mut String, index: u64) {
    push_index_prefix(text, index / GROUP_BASE);
    push_group(text, index % GROUP_BASE);
}

/// Appends the `x<NNN>/` elements of an index whose quotient by 1000 is
/// `thousands`.
#[cfg_attr(creusot, ensures((^text)@ == (*text)@.concat(index_prefix(thousands@))))]
fn push_index_prefix(text: &mut String, thousands: u64) {
    if thousands > 0 {
        push_index_prefix(text, thousands / GROUP_BASE);
        push_index_element(text, thousands % GROUP_BASE);
    }
}

/// Appends the `x<NNN>/` element of the group of three digits `value`.
#[cfg_attr(creusot, requires(value@ < 1000))]
#[cfg_attr(creusot, ensures((^text)@ == (*text)@.concat(index_element(value@))))]
fn push_index_element(text: &mut String, value: u64) {
    text.push('x');
    push_group(text, value);
    text.push('/');
}

/// Appends the three digits of `value`, a number below 1000, with leading
/// zeros.
#[cfg_attr(creusot, requires(value@ < 1000))]
#[cfg_attr(creusot, ensures((^text)@ == (*text)@.concat(group(value@))))]
fn push_group(text: &mut String, value: u64) {
    text.push(digit(value / 100));
    text.push(digit(value / 10 % 10));
    text.push(digit(value % 10));
}

/// The character of `value`, a number below 10.
#[cfg_attr(creusot, requires(value@ < 10))]
#[cfg_attr(creusot, ensures(result == digit_char(value@)))]
#[expect(clippy::cast_possible_truncation, reason = "the caller passes a value below 10")]
fn digit(value: u64) -> char {
    DIGITS[value as usize]
}
