//! The lemmas the proofs of the parser call.

use crate::{
    TILE_WIDTH,
    TilePath,
    characters::{
        ENTRIES,
        PARTIAL,
        TILE,
    },
    logic::{
        after_kind_text,
        after_tile_text,
        decimal,
        digit_char,
        digits_value,
        encoded_index,
        group,
        index_element,
        index_of,
        index_prefix,
        is_digit,
        is_valid,
        kind_text,
        rendered,
        width_of,
        width_suffix,
        width_text,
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
use pnpm_creusot_models::str_model::free_of;

/// The character of a digit has the code of `0` plus the digit.
#[logic]
#[requires(0 <= digit && digit < 10)]
#[ensures(digit_char(digit)@ == 48 + digit)]
#[ensures(is_digit(digit_char(digit)))]
pub fn digit_code(digit: Int) {}

/// Appending a digit to a text shifts the number its digits spell one place
/// and adds the digit. Appending any other character leaves the number as it
/// was.
#[logic]
#[ensures(digits_value(text.concat(Seq::singleton(character))) == if is_digit(character) {
    digits_value(text) * 10 + (character@ - 48)
} else {
    digits_value(text)
})]
pub fn digits_value_push(text: Seq<char>, character: char) {
    init_of_push(text, character);
}

/// A text with one character appended, without its last character, is the
/// text.
#[logic]
#[ensures(text.concat(Seq::singleton(character)).init() == text)]
pub fn init_of_push(text: Seq<char>, character: char) {}

/// The decimal digits of `value` after a text whose digits spell 0 spell
/// `value`, and they are digits, at least one of them.
#[logic]
#[variant(value)]
#[requires(value >= 0 && digits_value(head) == 0)]
#[ensures(digits_value(head.concat(decimal(value))) == value)]
#[ensures(decimal(value).len() >= 1)]
#[ensures(forall<index> 0 <= index && index < decimal(value).len()
    ==> is_digit(decimal(value)[index]))]
pub fn decimal_value(head: Seq<char>, value: Int) {
    pearlite! {
        if value >= 10 {
            decimal_value(head, value / 10);
            head.concat_assoc(decimal(value / 10), Seq::singleton(digit_char(value % 10)));
            digits_value_push(head.concat(decimal(value / 10)), digit_char(value % 10));
            digit_code(value % 10)
        } else {
            digits_value_push(head, digit_char(value));
            digit_code(value)
        }
    }
}

/// Appending the three digits of `value` shifts the number a text spells
/// three places and adds `value`.
#[logic]
#[requires(0 <= value && value < 1000)]
#[ensures(digits_value(head.concat(group(value))) == digits_value(head) * 1000 + value)]
#[ensures(free_of(group(value), '.'))]
pub fn group_value(head: Seq<char>, value: Int) {
    pearlite! {
        {
            let first = Seq::singleton(digit_char(value / 100));
            let second = Seq::singleton(digit_char(value / 10 % 10));
            let third = Seq::singleton(digit_char(value % 10));
            head.concat_assoc(first.concat(second), third);
            head.concat_assoc(first, second);
            digits_value_push(head, digit_char(value / 100));
            digits_value_push(head.concat(first), digit_char(value / 10 % 10));
            digits_value_push(head.concat(first).concat(second), digit_char(value % 10));
            digit_code(value / 100);
            digit_code(value / 10 % 10);
            digit_code(value % 10)
        }
    }
}

/// The `x<NNN>/` elements of an index spell the quotient of the index by
/// 1000, and hold no `.`.
#[logic]
#[variant(thousands)]
#[requires(thousands >= 0)]
#[ensures(digits_value(index_prefix(thousands)) == thousands)]
#[ensures(free_of(index_prefix(thousands), '.'))]
pub fn index_prefix_value(thousands: Int) {
    pearlite! {
        if thousands > 0 {
            let prefix = index_prefix(thousands / 1000);
            let element = thousands % 1000;
            let marked = prefix.concat(Seq::singleton('x'));
            index_prefix_value(thousands / 1000);
            prefix.concat_assoc(
                Seq::singleton('x').concat(group(element)),
                Seq::singleton('/'),
            );
            prefix.concat_assoc(Seq::singleton('x'), group(element));
            digits_value_push(prefix, 'x');
            group_value(marked, element);
            digits_value_push(marked.concat(group(element)), '/');
            free_of_concat(Seq::singleton('x'), group(element), '.');
            free_of_concat(Seq::singleton('x').concat(group(element)), Seq::singleton('/'), '.');
            free_of_concat(prefix, index_element(element), '.')
        }
    }
}

/// A text made of two texts without `character` is without `character`.
#[logic]
#[requires(free_of(first, character) && free_of(second, character))]
#[ensures(free_of(first.concat(second), character))]
pub fn free_of_concat(first: Seq<char>, second: Seq<char>, character: char) {}

/// The path elements of an index spell the index, and hold no `.`.
#[logic]
#[requires(index >= 0)]
#[ensures(digits_value(encoded_index(index)) == index)]
#[ensures(free_of(encoded_index(index), '.'))]
pub fn encoded_index_value(index: Int) {
    pearlite! {
        {
            index_prefix_value(index / 1000);
            group_value(index_prefix(index / 1000), index % 1000)
        }
    }
}

/// Two texts that start with the same text are equal after it.
#[logic]
#[requires(start.concat(first) == start.concat(second))]
#[ensures(first == second)]
pub fn concat_cancel(start: Seq<char>, first: Seq<char>, second: Seq<char>) {
    same_parts(start, first, start, second);
}

/// Two concatenations that are equal and start with texts of one length are
/// made of equal parts.
#[logic]
#[requires(first.concat(rest) == other_first.concat(other_rest))]
#[requires(first.len() == other_first.len())]
#[ensures(first.ext_eq(other_first) && rest.ext_eq(other_rest))]
pub fn same_parts(
    first: Seq<char>,
    rest: Seq<char>,
    other_first: Seq<char>,
    other_rest: Seq<char>,
) {
    pearlite! {
        {
            characters_after(first, rest);
            characters_after(other_first, other_rest)
        }
    }
}

/// Each character of `rest` is in `first.concat(rest)` at its own index plus
/// the length of `first`.
#[logic]
#[ensures(forall<index> 0 <= index && index < rest.len()
    ==> rest[index] == first.concat(rest)[first.len() + index])]
pub fn characters_after(first: Seq<char>, rest: Seq<char>) {}

/// A text has one split at a `delimiter` whose first part holds no
/// `delimiter`: two such splits have equal first parts and equal rests.
#[logic]
#[requires(free_of(first, delimiter) && free_of(other_first, delimiter))]
#[requires(first.concat(Seq::singleton(delimiter)).concat(rest)
    == other_first.concat(Seq::singleton(delimiter)).concat(other_rest))]
#[ensures(first == other_first && rest == other_rest)]
pub fn split_is_unique(
    first: Seq<char>,
    rest: Seq<char>,
    other_first: Seq<char>,
    other_rest: Seq<char>,
    delimiter: char,
) {
    pearlite! {
        {
            split_lengths(first, rest, other_first, other_rest, delimiter);
            same_parts(
                first.concat(Seq::singleton(delimiter)),
                rest,
                other_first.concat(Seq::singleton(delimiter)),
                other_rest,
            );
            same_parts(first, Seq::singleton(delimiter), other_first, Seq::singleton(delimiter))
        }
    }
}

/// The first parts of two splits of one text at a `delimiter`, neither of
/// which holds a `delimiter`, are of one length.
#[logic]
#[requires(free_of(first, delimiter) && free_of(other_first, delimiter))]
#[requires(first.concat(Seq::singleton(delimiter)).concat(rest)
    == other_first.concat(Seq::singleton(delimiter)).concat(other_rest))]
#[ensures(first.len() == other_first.len())]
pub fn split_lengths(
    first: Seq<char>,
    rest: Seq<char>,
    other_first: Seq<char>,
    other_rest: Seq<char>,
    delimiter: char,
) {
}

/// Where the parts of the rendering of a valid path sit, and what reading
/// them finds.
#[logic]
#[requires(is_valid(path))]
#[ensures(rendered(path) == TILE@.concat(after_tile_text(path)))]
#[ensures(free_of(kind_text(path), '/'))]
#[ensures(kind_text(path).len() < after_tile_text(path).len()
    && after_tile_text(path)[kind_text(path).len()] == '/')]
#[ensures(free_of(encoded_index(index_of(path)), '.'))]
#[ensures(width_of(path) != TILE_WIDTH@
    ==> encoded_index(index_of(path)).len() < after_kind_text(path).len()
        && after_kind_text(path)[encoded_index(index_of(path)).len()] == '.')]
#[ensures(digits_value(encoded_index(index_of(path))) == index_of(path))]
#[ensures(1 <= width_of(path) && width_of(path) <= TILE_WIDTH@)]
#[ensures(width_of(path) == TILE_WIDTH@
    ==> after_kind_text(path) == encoded_index(index_of(path)))]
#[ensures(width_of(path) != TILE_WIDTH@
    ==> after_kind_text(path) == encoded_index(index_of(path))
        .concat(Seq::singleton('.'))
        .concat(width_text(width_of(path))))]
#[ensures(width_of(path) != TILE_WIDTH@ ==> digits_value(width_text(width_of(path))) == width_of(path))]
#[ensures(match path {
    TilePath::Hashes { level, .. } => level@ <= 63
        && digits_value(kind_text(path)) == level@
        && kind_text(path).len() >= 1
        && is_digit(kind_text(path)[0]),
    TilePath::Entries { .. } => kind_text(path) == ENTRIES@,
})]
pub fn rendered_parts(path: TilePath) {
    pearlite! {
        {
            let kind = kind_text(path);
            let index = encoded_index(index_of(path));
            let suffix = width_suffix(width_of(path));
            let slash = Seq::singleton('/');
            TILE@.concat_assoc(kind, slash);
            TILE@.concat(kind).concat(slash).concat_assoc(index, suffix);
            TILE@.concat_assoc(kind.concat(slash), index.concat(suffix));
            index.concat_empty();
            encoded_index_value(index_of(path));
            decimal_value(Seq::empty(), width_of(path));
            width_parts(width_of(path));
            index.concat_assoc(Seq::singleton('.'), width_text(width_of(path)));
            match path {
                TilePath::Hashes { level, .. } => decimal_value(Seq::empty(), level@),
                TilePath::Entries { .. } => (),
            }
        }
    }
}

/// The suffix of a partial tile of `width` is a `.` and then the text that
/// spells `width`.
#[logic]
#[requires(0 <= width)]
#[ensures(width != TILE_WIDTH@ ==> width_suffix(width) == Seq::singleton('.').concat(width_text(width)))]
#[ensures(digits_value(width_text(width)) == width)]
pub fn width_parts(width: Int) {
    pearlite! {
        {
            let dot = Seq::singleton('.');
            let letter = Seq::singleton('p');
            let slash = Seq::singleton('/');
            partial_chars();
            dot.concat_assoc(letter, slash);
            dot.concat_assoc(letter.concat(slash), decimal(width));
            letter.concat_empty();
            digits_value_push(Seq::empty(), 'p');
            digits_value_push(letter, '/');
            decimal_value(letter.concat(slash), width)
        }
    }
}

/// The text after the index of a partial tile is a `.` and a `p`.
#[logic]
#[ensures(PARTIAL@ == Seq::singleton('.').concat(Seq::singleton('p')))]
pub fn partial_chars() {}
