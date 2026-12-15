//! One `.npmignore` / `.gitignore` line, matched the way ignore-walk matches
//! it: minimatch with `matchBase`, `dot`, `nocase`, and `flipNegate`.

mod braces;
mod sequence;
mod slash_split;

use super::segment::{
    LiteralCase,
    SegmentPattern,
};
use braces::expand_braces;
use slash_split::{
    LeadingSlash,
    split_on_slash_runs_into,
};
use std::collections::HashSet;

/// Cap on the flat memoization stamp table (`rows * cols`) before falling back
/// to the reusable `HashSet`.
const MAX_DENSE_MEMO_CELLS: usize = 65_536;

#[derive(Clone, Copy)]
pub(super) enum PathSuffix {
    None,
    TrailingSlash,
}

/// Reusable scratch buffers for matching [`IgnoreRule`]s without per-rule or
/// per-entry heap allocations.
#[derive(Default)]
pub(crate) struct MatchScratch {
    chars: Vec<char>,
    memo: MemoState,
}

#[derive(Default)]
struct MemoState {
    stamps: Vec<u32>,
    generation: u32,
    overflow_failed: HashSet<(usize, usize)>,
}

impl MemoState {
    fn begin(&mut self, rows: usize, cols: usize) -> Memo<'_> {
        let needed = rows.saturating_mul(cols);
        if needed == 0 {
            return Memo::None;
        }
        if needed > MAX_DENSE_MEMO_CELLS {
            self.overflow_failed.clear();
            return Memo::Sparse(&mut self.overflow_failed);
        }
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.stamps.fill(0);
            self.generation = 1;
        }
        if self.stamps.len() < needed {
            self.stamps.resize(needed, 0);
        }
        Memo::Dense { stamps: &mut self.stamps[..needed], cols, generation: self.generation }
    }
}

#[derive(Debug)]
pub(super) struct IgnoreRule {
    /// A leading `!`: a match includes the path instead of excluding it.
    pub(super) negate: bool,
    /// One alternative per brace expansion, each split on `/`.
    alternatives: Vec<Alternative>,
    /// Whether some alternative is a single segment, optionally followed by
    /// a trailing `/`.
    is_relative: bool,
}

#[derive(Debug)]
struct Alternative {
    segments: Vec<Segment>,
    /// True when at least two globstars precede a non-empty suffix, so
    /// backtracking can revisit the same `(suffix, rest)` pair.
    needs_memo: bool,
}

#[derive(Debug)]
enum Segment {
    Globstar,
    Pattern(SegmentPattern),
}

impl IgnoreRule {
    /// `line` is already trimmed and is neither empty nor a comment.
    pub(super) fn parse(line: &str) -> Self {
        Self::parse_with_case(line, LiteralCase::Unicode)
    }

    /// Like [`Self::parse`], but literal characters ignore ASCII case only.
    pub(super) fn parse_ascii_case(line: &str) -> Self {
        Self::parse_with_case(line, LiteralCase::Ascii)
    }

    fn parse_with_case(line: &str, literal_case: LiteralCase) -> Self {
        let negations = line
            .chars()
            .take_while(|&current| current == '!')
            .count();
        let alternatives = expand_braces(line[negations..].to_owned())
            .iter()
            .map(|pattern| parse_alternative(pattern, literal_case))
            .collect();
        Self::from_alternatives(negations % 2 == 1, alternatives)
    }

    /// npm-packlist's `!/<path>` strict rule for a package-relative path,
    /// except that `path` matches only itself, with exact case.
    pub(super) fn reinclude_path(path: &str) -> Self {
        let mut raw = Vec::new();
        split_on_slash_runs_into(path, LeadingSlash::Add, &mut raw);
        let segments = raw
            .into_iter()
            .map(SegmentPattern::exact)
            .map(Segment::Pattern)
            .collect();
        let alternative = Alternative { segments, needs_memo: false };
        Self::from_alternatives(true, vec![alternative])
    }

    fn from_alternatives(negate: bool, alternatives: Vec<Alternative>) -> Self {
        let is_relative = alternatives.iter().any(|alt| is_relative_segments(&alt.segments));
        IgnoreRule { negate, alternatives, is_relative }
    }

    /// Whether some alternative is a single segment, optionally followed by
    /// a trailing `/`.
    pub(super) fn is_relative(&self) -> bool {
        self.is_relative
    }

    /// With `partial`, a path that ends before the rule does still matches,
    /// so a directory whose contents the rule may match passes.
    #[cfg(test)]
    pub(super) fn matches(&self, path: &str, partial: bool) -> bool {
        let mut scratch = MatchScratch::default();
        let mut segments = Vec::new();
        split_on_slash_runs_into(path, LeadingSlash::Keep, &mut segments);
        self.matches_raw_segments(&segments, partial, &mut scratch)
    }

    /// Matches `path` as either `/<path>` or `<path>` without `partial`.
    pub(super) fn matches_path_base(&self, path: &str, scratch: &mut MatchScratch) -> bool {
        let mut segments = Vec::with_capacity(8);
        split_on_slash_runs_into(path, LeadingSlash::Add, &mut segments);
        if self.matches_raw_segments(&segments, false, scratch) {
            return true;
        }
        split_on_slash_runs_into(path, LeadingSlash::Keep, &mut segments);
        self.matches_raw_segments(&segments, false, scratch)
    }

    /// Matches a non-empty slice of non-empty path segments as either `/<entry>`
    /// or `<entry>` (optionally with a trailing slash), with `partial = false`.
    pub(super) fn matches_segments_base(
        &self,
        middle: &[&str],
        suffix: PathSuffix,
        scratch: &mut MatchScratch,
    ) -> bool {
        let trailing_empty = matches!(suffix, PathSuffix::TrailingSlash);
        let basename = middle.last().copied().unwrap_or("");
        self.alternatives
            .iter()
            .any(|alt| {
                if let [single] = alt.segments.as_slice() {
                    return match_single(single, basename, &mut scratch.chars);
                }
                let anchored = FileSegments { leading_empty: true, middle, trailing_empty };
                let unanchored = FileSegments { leading_empty: false, middle, trailing_empty };
                (can_match_leading_empty(&alt.segments[0])
                    && match_alt(alt, anchored, false, scratch))
                    || (can_match_non_empty_first(&alt.segments[0])
                        && match_alt(alt, unanchored, false, scratch))
            })
    }

    /// Directory-only portion of `rule_matches` (called after
    /// [`Self::matches_segments_base`] returned `false`).
    pub(super) fn matches_segments_as_dir(
        &self,
        middle: &[&str],
        scratch: &mut MatchScratch,
    ) -> bool {
        self.alternatives
            .iter()
            .filter(|alt| alt.segments.len() >= 2)
            .any(|alt| {
                let first = &alt.segments[0];
                let anchored = FileSegments { leading_empty: true, middle, trailing_empty: true };
                let unanchored =
                    FileSegments { leading_empty: false, middle, trailing_empty: true };
                let allow_empty_first = can_match_leading_empty(first);
                let allow_non_empty_first = can_match_non_empty_first(first);
                if (allow_empty_first && match_alt(alt, anchored, false, scratch))
                    || (allow_non_empty_first && match_alt(alt, unanchored, false, scratch))
                {
                    return true;
                }
                if !self.negate {
                    return false;
                }
                let anchored_partial =
                    FileSegments { leading_empty: true, middle, trailing_empty: false };
                let unanchored_partial =
                    FileSegments { leading_empty: false, middle, trailing_empty: false };
                (allow_empty_first && match_alt(alt, anchored_partial, true, scratch))
                    || (allow_non_empty_first && match_alt(alt, unanchored_partial, true, scratch))
            })
    }

    fn matches_raw_segments(
        &self,
        raw: &[&str],
        partial: bool,
        scratch: &mut MatchScratch,
    ) -> bool {
        let basename = raw
            .iter()
            .rev()
            .find(|segment| !segment.is_empty())
            .copied()
            .unwrap_or("");
        self.alternatives
            .iter()
            .any(|alt| {
                let middle = if alt.segments.len() == 1 { &[basename][..] } else { raw };
                let file = FileSegments { leading_empty: false, middle, trailing_empty: false };
                match_alt(alt, file, partial, scratch)
            })
    }
}

fn is_relative_segments(segments: &[Segment]) -> bool {
    match segments {
        [_] => true,
        [_, Segment::Pattern(last)] => last.is_empty(),
        _ => false,
    }
}

fn can_match_leading_empty(first: &Segment) -> bool {
    match first {
        Segment::Globstar => true,
        Segment::Pattern(pattern) => pattern.matches_empty(),
    }
}

fn can_match_non_empty_first(first: &Segment) -> bool {
    match first {
        Segment::Globstar => true,
        Segment::Pattern(pattern) => !pattern.is_empty(),
    }
}

fn parse_alternative(pattern: &str, literal_case: LiteralCase) -> Alternative {
    let mut raw = Vec::new();
    split_on_slash_runs_into(pattern, LeadingSlash::Keep, &mut raw);
    let mut segments: Vec<Segment> = Vec::with_capacity(raw.len());
    for segment in raw {
        if segment == "**" {
            if !matches!(segments.last(), Some(Segment::Globstar)) {
                segments.push(Segment::Globstar);
            }
            continue;
        }
        segments.push(Segment::Pattern(SegmentPattern::parse(segment, literal_case)));
    }
    let interior_globstars = segments
        .iter()
        .enumerate()
        .filter(|&(index, segment)| {
            matches!(segment, Segment::Globstar) && index + 1 < segments.len()
        })
        .count();
    Alternative { segments, needs_memo: interior_globstars >= 2 }
}

#[derive(Clone, Copy)]
struct FileSegments<'a> {
    leading_empty: bool,
    middle: &'a [&'a str],
    trailing_empty: bool,
}

impl<'a> FileSegments<'a> {
    fn len(self) -> usize {
        usize::from(self.leading_empty) + self.middle.len() + usize::from(self.trailing_empty)
    }

    fn get(self, mut index: usize) -> Option<&'a str> {
        if self.leading_empty {
            if index == 0 {
                return Some("");
            }
            index -= 1;
        }
        if let Some(&segment) = self.middle.get(index) {
            return Some(segment);
        }
        index -= self.middle.len();
        if self.trailing_empty && index == 0 {
            return Some("");
        }
        None
    }

    fn advance(mut self, mut count: usize) -> Self {
        if self.leading_empty && count > 0 {
            self.leading_empty = false;
            count -= 1;
        }
        let take_mid = count.min(self.middle.len());
        self.middle = &self.middle[take_mid..];
        count -= take_mid;
        if self.trailing_empty && count > 0 {
            self.trailing_empty = false;
        }
        self
    }

    fn has_traversal(self) -> bool {
        self.middle
            .iter()
            .any(|&segment| segment == "." || segment == "..")
    }
}

enum Memo<'a> {
    None,
    Dense { stamps: &'a mut [u32], cols: usize, generation: u32 },
    Sparse(&'a mut HashSet<(usize, usize)>),
}

impl Memo<'_> {
    fn is_failed(&self, suffix_len: usize, rest_len: usize) -> bool {
        match self {
            Self::None => false,
            Self::Dense { stamps, cols, generation } => {
                let index = (suffix_len - 1) * *cols + (rest_len - 1);
                stamps
                    .get(index)
                    .is_some_and(|stamp| *stamp == *generation)
            }
            Self::Sparse(set) => set.contains(&(suffix_len, rest_len)),
        }
    }

    fn mark_failed(&mut self, suffix_len: usize, rest_len: usize) {
        match self {
            Self::None => {}
            Self::Dense { stamps, cols, generation } => {
                let index = (suffix_len - 1) * *cols + (rest_len - 1);
                if let Some(slot) = stamps.get_mut(index) {
                    *slot = *generation;
                }
            }
            Self::Sparse(set) => {
                set.insert((suffix_len, rest_len));
            }
        }
    }
}

fn match_single(segment: &Segment, name: &str, chars_buf: &mut Vec<char>) -> bool {
    match segment {
        Segment::Globstar => name != "." && name != "..",
        Segment::Pattern(pattern) => pattern.matches_with(name, chars_buf),
    }
}

fn match_alt(
    alt: &Alternative,
    file: FileSegments<'_>,
    partial: bool,
    scratch: &mut MatchScratch,
) -> bool {
    let mut memo = if alt.needs_memo {
        scratch.memo.begin(file.len(), alt.segments.len())
    } else {
        Memo::None
    };
    match_segments(file, &alt.segments, partial, &mut scratch.chars, &mut memo)
}

fn match_segments(
    file: FileSegments<'_>,
    pattern: &[Segment],
    partial: bool,
    chars_buf: &mut Vec<char>,
    memo: &mut Memo<'_>,
) -> bool {
    for (index, segment) in pattern.iter().enumerate() {
        let Some(name) = file.get(index) else {
            return partial;
        };
        match segment {
            Segment::Globstar => {
                return match_globstar(
                    file.advance(index),
                    &pattern[index + 1..],
                    partial,
                    chars_buf,
                    memo,
                );
            }
            Segment::Pattern(segment_pattern) if !segment_pattern.matches_with(name, chars_buf) => {
                return false;
            }
            Segment::Pattern(_) => {}
        }
    }
    let rest = file.advance(pattern.len());
    rest.len() == 0 || (rest.len() == 1 && rest.get(0) == Some(""))
}

/// `**` swallows zero or more segments, but never `.` or `..`.
fn match_globstar(
    file: FileSegments<'_>,
    rest: &[Segment],
    partial: bool,
    chars_buf: &mut Vec<char>,
    memo: &mut Memo<'_>,
) -> bool {
    if rest.is_empty() {
        return !file.has_traversal();
    }
    let mut suffix = file;
    let total = file.len();
    for start in 0..total {
        let suffix_len = total - start;
        if !memo.is_failed(suffix_len, rest.len()) {
            if match_segments(suffix, rest, partial, chars_buf, memo) {
                return true;
            }
            memo.mark_failed(suffix_len, rest.len());
        }
        if matches!(suffix.get(0), Some("." | "..")) {
            return false;
        }
        suffix = suffix.advance(1);
    }
    partial
}
