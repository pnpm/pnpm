//! The [`str`], [`String`] and [`char`] methods the verified crates call.

use crate::utf8::is_boundary;
use creusot_std::{
    logic::{
        Int,
        Seq,
    },
    macros::{
        ensures,
        extern_spec,
        logic,
        requires,
        trusted,
    },
};
use std::{
    ops::{
        Index,
        Range,
        RangeFrom,
        RangeTo,
    },
    slice::SliceIndex,
    str::pattern::{
        Pattern,
        ReverseSearcher,
    },
};

/// A pattern that matches a set of characters: the patterns the [`str`]
/// contracts here are specified for.
///
/// The trait is sealed. An impl outside this crate could match other
/// characters than it reports, and the trusted contracts would then state
/// what [`str`] does not do.
pub trait CharPattern: sealed::Sealed {
    #[logic]
    fn matches(self, character: char) -> bool;
}

impl CharPattern for char {
    #[logic(open)]
    fn matches(self, character: char) -> bool {
        pearlite! { self == character }
    }
}

impl CharPattern for [char; 2] {
    #[logic(open)]
    fn matches(self, character: char) -> bool {
        pearlite! { self@[0] == character || self@[1] == character }
    }
}

/// No character of `text` matches `pattern`.
#[logic(open)]
pub fn free_of<Pattern: CharPattern>(text: Seq<char>, pattern: Pattern) -> bool {
    pearlite! {
        forall<index> 0 <= index && index < text.len() ==> !pattern.matches(text[index])
    }
}

/// A pattern that matches one run of characters: the `&str` patterns the
/// [`str`] contracts here are specified for. The trait is sealed, for the
/// reason [`CharPattern`] gives.
pub trait TextPattern: sealed::Sealed {
    /// The characters the pattern matches.
    #[logic]
    fn text(self) -> Seq<char>;
}

impl TextPattern for &str {
    #[logic(open)]
    fn text(self) -> Seq<char> {
        pearlite! { self@ }
    }
}

mod sealed {
    /// The types [`super::CharPattern`] and [`super::TextPattern`] are
    /// implemented for.
    pub trait Sealed {}

    impl Sealed for char {}

    impl Sealed for [char; 2] {}

    impl Sealed for &str {}
}

/// Whether `part` occurs in `text` starting `at` characters in.
#[logic(open)]
pub fn occurs_at(text: Seq<char>, part: Seq<char>, at: Int) -> bool {
    pearlite! {
        0 <= at && at + part.len() <= text.len()
            && text.subsequence(at, at + part.len()) == part
    }
}

#[logic(open)]
pub fn is_ascii_letter(character: char) -> bool {
    pearlite! {
        (65 <= character@ && character@ <= 90) || (97 <= character@ && character@ <= 122)
    }
}

extern_spec! {
    impl str {
        #[ensures(match result {
            None => free_of(self@, delimiter),
            Some((before, after)) => before@.len() < self@.len()
                && delimiter.matches(self@[before@.len()])
                && self@ == before@.concat(Seq::singleton(self@[before@.len()])).concat(after@)
                && free_of(before@, delimiter),
        })]
        fn split_once<Delimiter: Pattern>(&self, delimiter: Delimiter) -> Option<(&str, &str)>
            where Delimiter: CharPattern;

        #[ensures(result == (self@.len() > 0 && pat.matches(self@[0])))]
        fn starts_with<Needle: Pattern>(&self, pat: Needle) -> bool
            where Needle: CharPattern;

        #[ensures(result == !free_of(self@, pat))]
        fn contains<Needle: Pattern>(&self, pat: Needle) -> bool
            where Needle: CharPattern;

        #[ensures(result == (self@.len() == 0))]
        fn is_empty(&self) -> bool;

        #[ensures(match result {
            None => forall<at: Int> !occurs_at(self@, pat.text(), at),
            Some(index) => exists<at: Int> occurs_at(self@, pat.text(), at)
                && index@ == self@.subsequence(0, at).to_bytes().len()
                && forall<earlier: Int> earlier < at ==> !occurs_at(self@, pat.text(), earlier),
        })]
        fn find<Needle: Pattern>(&self, pat: Needle) -> Option<usize>
            where Needle: TextPattern;

        #[ensures(match result {
            None => !occurs_at(self@, prefix.text(), 0),
            Some(rest) => self@ == prefix.text().concat(rest@),
        })]
        fn strip_prefix<Prefix: Pattern>(&self, prefix: Prefix) -> Option<&str>
            where Prefix: TextPattern;

        #[ensures(match result {
            None => !occurs_at(self@, suffix.text(), self@.len() - suffix.text().len()),
            Some(rest) => self@ == rest@.concat(suffix.text()),
        })]
        fn strip_suffix<Suffix: Pattern>(&self, suffix: Suffix) -> Option<&str>
            where Suffix: TextPattern, for<'a> Suffix::Searcher<'a>: ReverseSearcher<'a>;
    }

    impl String {
        #[ensures(result@ == Seq::empty())]
        fn new() -> String;

        #[ensures((^self)@ == (*self)@.concat(Seq::singleton(ch)))]
        fn push(&mut self, ch: char);

        #[ensures((^self)@ == (*self)@.concat(string@))]
        fn push_str(&mut self, string: &str);

        #[ensures(result == (self@.len() == 0))]
        fn is_empty(&self) -> bool;
    }

    impl char {
        #[ensures(result == is_ascii_letter(*self))]
        fn is_ascii_alphabetic(&self) -> bool;
    }
}

/// A byte range a [`str`] is indexed by, as in `&text[start..end]`.
pub trait StrIndex: SliceIndex<str, Output = str> {
    /// Whether the range lies in `text` and starts and ends on character
    /// boundaries, so indexing by it does not panic.
    #[logic]
    fn in_bounds(self, text: Seq<char>) -> bool;

    /// Whether `part` is what the range covers in `text`.
    #[logic]
    fn has_value(self, text: Seq<char>, part: Seq<char>) -> bool;
}

impl StrIndex for Range<usize> {
    #[logic(open)]
    fn in_bounds(self, text: Seq<char>) -> bool {
        pearlite! {
            self.start@ <= self.end@ && self.end@ <= text.to_bytes().len()
                && is_boundary(text, self.start@) && is_boundary(text, self.end@)
        }
    }

    #[logic(open)]
    fn has_value(self, text: Seq<char>, part: Seq<char>) -> bool {
        pearlite! { part.to_bytes() == text.to_bytes().subsequence(self.start@, self.end@) }
    }
}

impl StrIndex for RangeFrom<usize> {
    #[logic(open)]
    fn in_bounds(self, text: Seq<char>) -> bool {
        pearlite! { self.start@ <= text.to_bytes().len() && is_boundary(text, self.start@) }
    }

    #[logic(open)]
    fn has_value(self, text: Seq<char>, part: Seq<char>) -> bool {
        pearlite! {
            part.to_bytes() == text.to_bytes().subsequence(self.start@, text.to_bytes().len())
        }
    }
}

impl StrIndex for RangeTo<usize> {
    #[logic(open)]
    fn in_bounds(self, text: Seq<char>) -> bool {
        pearlite! { self.end@ <= text.to_bytes().len() && is_boundary(text, self.end@) }
    }

    #[logic(open)]
    fn has_value(self, text: Seq<char>, part: Seq<char>) -> bool {
        pearlite! { part.to_bytes() == text.to_bytes().subsequence(0, self.end@) }
    }
}

extern_spec! {
    impl<I: StrIndex> Index<I> for str {
        #[requires(index.in_bounds(self@))]
        #[ensures(index.has_value(self@, (*result)@))]
        fn index(&self, index: I) -> &<str as Index<I>>::Output;
    }
}

/// A string holds at most `isize::MAX` bytes, as the Rust Reference bounds
/// the size of every value. No test can reach that size, so nothing checks
/// this axiom.
#[trusted]
#[logic]
#[ensures(text@.to_bytes().len() <= isize::MAX@)]
pub fn str_size_bound(text: &str) {}
