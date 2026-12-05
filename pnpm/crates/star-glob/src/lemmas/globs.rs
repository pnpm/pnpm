//! The lemmas about what a glob matches.

use super::{
    cons_tail,
    empty_part,
    empty_text,
    head_and_tail,
    middle_of,
    range_of_prefix,
    range_of_suffix,
    suffix_of_suffix,
    tail_of_concat,
};
use crate::logic::{
    after_star,
    ends_with,
    glob,
    in_order,
    joined,
    no_star_in,
};
use creusot_std::{
    logic::{
        Int,
        Seq,
        such_that,
    },
    macros::{
        ensures,
        logic,
        requires,
        variant,
    },
};
use pnpm_creusot_models::str_model::occurs_at;

/// A `*`-free `part` and then `rest` matches what starts with `part` and
/// goes on to match `rest`.
#[logic]
#[variant(part.len())]
#[requires(!part.contains('*'))]
#[ensures(forall<text: Seq<char>> glob(part.concat(rest), text)
    == (occurs_at(text, part, 0) && glob(rest, text.subsequence(part.len(), text.len()))))]
pub fn prefix_text(part: Seq<char>, rest: Seq<char>) {
    pearlite! {
        empty_part();
        if part.len() > 0 {
            prefix_text(part.tail(), rest);
            tail_of_concat(part, rest);
            head_and_tail(part)
        } else {
            empty_text(part);
            rest.concat_empty()
        }
    }
}

/// A `*`-free text matches exactly itself.
#[logic]
#[requires(!part.contains('*'))]
#[ensures(forall<text: Seq<char>> glob(part, text) == (text == part))]
pub fn exact_text(part: Seq<char>) {
    pearlite! {
        prefix_text(part, Seq::empty());
        part.concat_empty();
        empty_part()
    }
}

/// `*` and then `rest` matches `text` exactly when `rest` matches a suffix of
/// it.
#[logic]
#[ensures(glob(Seq::singleton('*').concat(rest), text) == exists<skip: Int> 0 <= skip
    && skip <= text.len() && glob(rest, text.subsequence(skip, text.len())))]
pub fn star_glob(rest: Seq<char>, text: Seq<char>) {
    pearlite! { cons_tail('*', rest) }
}

/// `*` and then `rest` matches `text` when `rest` matches `text[skip..]`.
#[logic]
#[requires(0 <= skip && skip <= text.len() && glob(rest, text.subsequence(skip, text.len())))]
#[ensures(glob(Seq::singleton('*').concat(rest), text))]
pub fn star_then(rest: Seq<char>, text: Seq<char>, skip: Int) {
    pearlite! { star_glob(rest, text) }
}

/// A suffix of `text` that `pattern` matches.
#[logic]
#[requires(0 <= skip && skip <= text.len() && glob(pattern, text.subsequence(skip, text.len())))]
#[ensures(exists<other: Int> 0 <= other && other <= text.len()
    && glob(pattern, text.subsequence(other, text.len())))]
pub fn glob_witness(pattern: Seq<char>, text: Seq<char>, skip: Int) {}

/// An occurrence of `segments[from]` at `at` with the rest after it.
#[logic]
#[requires(0 <= from && from + 1 < segments.len())]
#[requires(occurs_at(text, segments[from]@, at))]
#[requires(after_star(segments, from + 1, text.subsequence(at + segments[from]@.len(), text.len())))]
#[ensures(after_star(segments, from, text))]
pub fn after_star_witness(segments: Seq<String>, from: Int, text: Seq<char>, at: Int) {}

/// [`after_star`] is `*` and then `segments[from..]` joined by `*`.
#[logic]
#[requires(0 <= from && from < segments.len() && no_star_in(segments, from, segments.len()))]
#[ensures(after_star(segments, from, text) == exists<skip: Int> 0 <= skip && skip <= text.len()
    && glob(joined(segments, from), text.subsequence(skip, text.len())))]
pub fn glob_after_star(segments: Seq<String>, from: Int, text: Seq<char>) {
    pearlite! {
        after_star_to_glob(segments, from, text);
        glob_to_after_star(segments, from, text)
    }
}

/// What [`after_star`] holds, `*` and then `segments[from..]` joined by `*`
/// also holds.
#[logic]
#[variant(segments.len() - from)]
#[requires(0 <= from && from < segments.len() && no_star_in(segments, from, segments.len()))]
#[ensures(after_star(segments, from, text) ==> exists<skip: Int> 0 <= skip && skip <= text.len()
    && glob(joined(segments, from), text.subsequence(skip, text.len())))]
pub fn after_star_to_glob(segments: Seq<String>, from: Int, text: Seq<char>) {
    pearlite! {
        exact_text(segments[from]@);
        if from + 1 < segments.len() && after_star(segments, from, text) {
            let part = segments[from]@;
            let rest = joined(segments, from + 1);
            prefix_text(part, Seq::singleton('*').concat(rest));
            part.concat_assoc(Seq::singleton('*'), rest);
            let at = such_that(|at: Int| occurs_at(text, part, at)
                && after_star(segments, from + 1, text.subsequence(at + part.len(), text.len())));
            let after = text.subsequence(at + part.len(), text.len());
            after_star_to_glob(segments, from + 1, after);
            let skip = such_that(|skip: Int| 0 <= skip && skip <= after.len()
                && glob(rest, after.subsequence(skip, after.len())));
            star_then(rest, after, skip);
            suffix_of_suffix(text, at, part.len());
            range_of_suffix(text, at, 0, part.len());
            glob_witness(joined(segments, from), text, at)
        } else {
            ()
        }
    }
}

/// What `*` and then `segments[from..]` joined by `*` holds, [`after_star`]
/// also holds.
#[logic]
#[variant(segments.len() - from)]
#[requires(0 <= from && from < segments.len() && no_star_in(segments, from, segments.len()))]
#[ensures((exists<skip: Int> 0 <= skip && skip <= text.len()
    && glob(joined(segments, from), text.subsequence(skip, text.len())))
    ==> after_star(segments, from, text))]
pub fn glob_to_after_star(segments: Seq<String>, from: Int, text: Seq<char>) {
    pearlite! {
        exact_text(segments[from]@);
        if from + 1 < segments.len() && exists<skip: Int> 0 <= skip && skip <= text.len()
            && glob(joined(segments, from), text.subsequence(skip, text.len()))
        {
            let part = segments[from]@;
            let rest = joined(segments, from + 1);
            prefix_text(part, Seq::singleton('*').concat(rest));
            part.concat_assoc(Seq::singleton('*'), rest);
            let skip = such_that(|skip: Int| 0 <= skip && skip <= text.len()
                && glob(joined(segments, from), text.subsequence(skip, text.len())));
            let after = text.subsequence(skip + part.len(), text.len());
            suffix_of_suffix(text, skip, part.len());
            range_of_suffix(text, skip, 0, part.len());
            star_glob(rest, after);
            glob_to_after_star(segments, from + 1, after);
            after_star_witness(segments, from, text, skip)
        } else {
            ()
        }
    }
}

/// [`after_star`] is ending with the last segment and holding
/// `segments[from..last]` in order before it.
#[logic]
#[requires(0 <= from && from < segments.len())]
#[ensures(after_star(segments, from, text) == (ends_with(text, segments[segments.len() - 1]@)
    && in_order(segments, from, segments.len() - 1,
        text.subsequence(0, text.len() - segments[segments.len() - 1]@.len()))))]
pub fn after_star_split(segments: Seq<String>, from: Int, text: Seq<char>) {
    pearlite! {
        after_star_to_split(segments, from, text);
        split_to_after_star(segments, from, text)
    }
}

/// What [`after_star`] holds ends with the last segment and holds
/// `segments[from..last]` in order before it.
#[logic]
#[variant(segments.len() - from)]
#[requires(0 <= from && from < segments.len())]
#[ensures(after_star(segments, from, text) ==> ends_with(text, segments[segments.len() - 1]@)
    && in_order(segments, from, segments.len() - 1,
        text.subsequence(0, text.len() - segments[segments.len() - 1]@.len())))]
pub fn after_star_to_split(segments: Seq<String>, from: Int, text: Seq<char>) {
    pearlite! {
        if from + 1 < segments.len() && after_star(segments, from, text) {
            let part = segments[from]@;
            let last = segments[segments.len() - 1]@;
            let at = such_that(|at: Int| occurs_at(text, part, at)
                && after_star(segments, from + 1, text.subsequence(at + part.len(), text.len())));
            after_star_to_split(segments, from + 1, text.subsequence(at + part.len(), text.len()));
            middle_of(text, at + part.len(), last.len());
            suffix_of_suffix(text, at + part.len(), text.len() - at - part.len() - last.len());
            range_of_prefix(text, text.len() - last.len(), at, part.len())
        } else {
            ()
        }
    }
}

/// A text that ends with the last segment and holds `segments[from..last]`
/// in order before it is what [`after_star`] holds.
#[logic]
#[variant(segments.len() - from)]
#[requires(0 <= from && from < segments.len())]
#[ensures(ends_with(text, segments[segments.len() - 1]@)
    && in_order(segments, from, segments.len() - 1,
        text.subsequence(0, text.len() - segments[segments.len() - 1]@.len()))
    ==> after_star(segments, from, text))]
pub fn split_to_after_star(segments: Seq<String>, from: Int, text: Seq<char>) {
    pearlite! {
        let part = segments[from]@;
        let last = segments[segments.len() - 1]@;
        let front = text.subsequence(0, text.len() - last.len());
        if from + 1 < segments.len() && ends_with(text, last)
            && in_order(segments, from, segments.len() - 1, front)
        {
            let at = such_that(|at: Int| occurs_at(front, part, at)
                && in_order(segments, from + 1, segments.len() - 1,
                    front.subsequence(at + part.len(), front.len())));
            split_to_after_star(segments, from + 1, text.subsequence(at + part.len(), text.len()));
            middle_of(text, at + part.len(), last.len());
            suffix_of_suffix(text, at + part.len(), text.len() - at - part.len() - last.len());
            range_of_prefix(text, text.len() - last.len(), at, part.len())
        } else {
            ()
        }
    }
}

/// Segments in order in a suffix of `text` are in order in `text`.
#[logic]
#[requires(0 <= skip && skip <= text.len())]
#[ensures(in_order(segments, from, to, text.subsequence(skip, text.len()))
    ==> in_order(segments, from, to, text))]
pub fn in_order_of_suffix(segments: Seq<String>, from: Int, to: Int, text: Seq<char>, skip: Int) {
    pearlite! {
        if from < to && in_order(segments, from, to, text.subsequence(skip, text.len())) {
            let part = segments[from]@;
            let suffix = text.subsequence(skip, text.len());
            let at = such_that(|at: Int| occurs_at(suffix, part, at)
                && in_order(segments, from + 1, to, suffix.subsequence(at + part.len(), suffix.len())));
            range_of_suffix(text, skip, at, part.len());
            suffix_of_suffix(text, skip, at + part.len())
        } else {
            ()
        }
    }
}

/// When `segments[index]` first occurs in `text` at `count`, the rest of
/// the segments are in order after that occurrence whenever they are after
/// any occurrence.
#[logic]
#[requires(0 <= index && index < to)]
#[requires(occurs_at(text, segments[index]@, count))]
#[requires(forall<earlier: Int> earlier < count ==> !occurs_at(text, segments[index]@, earlier))]
#[ensures(in_order(segments, index, to, text) == in_order(segments, index + 1, to,
    text.subsequence(count + segments[index]@.len(), text.len())))]
pub fn first_occurrence(segments: Seq<String>, index: Int, to: Int, text: Seq<char>, count: Int) {
    pearlite! {
        if in_order(segments, index, to, text) {
            let part = segments[index]@;
            let at = such_that(|at: Int| occurs_at(text, part, at)
                && in_order(segments, index + 1, to, text.subsequence(at + part.len(), text.len())));
            suffix_of_suffix(text, count + part.len(), at - count);
            in_order_of_suffix(segments, index + 1, to,
                text.subsequence(count + part.len(), text.len()), at - count)
        } else {
            ()
        }
    }
}

/// The whole pattern of two or more segments is the first segment at the
/// start and [`after_star`] of the rest.
#[logic]
#[requires(segments.len() >= 2 && no_star_in(segments, 0, segments.len()))]
#[ensures(glob(joined(segments, 0), text) == (occurs_at(text, segments[0]@, 0)
    && after_star(segments, 1, text.subsequence(segments[0]@.len(), text.len()))))]
pub fn first_and_rest(segments: Seq<String>, text: Seq<char>) {
    pearlite! {
        let part = segments[0]@;
        let rest = joined(segments, 1);
        prefix_text(part, Seq::singleton('*').concat(rest));
        part.concat_assoc(Seq::singleton('*'), rest);
        cons_tail('*', rest);
        glob_after_star(segments, 1, text.subsequence(part.len(), text.len()))
    }
}
