//! Path glob matcher for directory selectors, covering the
//! `micromatch.isMatch(dir, pattern, { format })` call upstream uses for
//! `useGlobDirFiltering` selections.
//!
//! Four wildcards are supported: `*` matches any run of characters within
//! a single path segment, `**` matches any number of whole segments
//! (including zero), `?` matches exactly one character, and `[abc]` /
//! `[a-c]` matches one character from a set. A leading `^` negates a set;
//! a leading `!` does not, because micromatch's picomatch backend reads it
//! as an ordinary member. A candidate equal to the pattern always matches,
//! which is how picomatch keeps a directory whose name contains `[`, `{`
//! or another metacharacter selectable by its own path.
//!
//! `{a,b}` selects either alternative. Alternatives nest, may span `/`,
//! and combine with the wildcards above. Braces holding no top-level comma
//! are literal, except `{x..y}`, which picomatch turns into the character
//! class `[x-y]` rather than expanding a range. A `..` anywhere in a group
//! makes the whole of it one class: every endpoint joins, and so does each
//! comma, as a member of its own. Only single characters are read that way,
//! so `{foo..bar}` stays text where upstream reads `{ab..cd}` as a class.
//! An alternative opening with `**` is matched as an ordinary globstar
//! segment; picomatch drops its leading-dot guard and its match-nothing
//! case in that one position.
//!
//! A wildcard does not match a segment's leading `.`, matching micromatch's
//! default `dot: false`. A character class is exempt, as it is upstream:
//! `[.]hidden` and `[a-z.]hidden` select `.hidden`, `?hidden` does not.
//! Upstream drops that guard for a wildcard written inside a brace
//! alternative, so `{*,x}` selects `.hidden` there and not here. A project
//! directory whose name begins with a dot is outside what workspace globs
//! pick up anyway.
//!
//! Both the pattern and the candidate are normalized the same way before
//! matching: backslashes become `/` and a trailing `/` is stripped. This
//! mirrors upstream's pattern `replace(/\\/g, '/')` together with
//! micromatch's separator handling, which treats `\` in the candidate as a
//! path separator too, so a Windows `ProjectRootDir` rendered with
//! backslashes by [`PathBuf::to_string_lossy`](std::path::PathBuf) still
//! matches.

use braces::{
    bracket_end,
    expand_braces,
    has_unmatched_open_brace,
    next_close_brackets,
};
use std::{
    borrow::Cow,
    ops::Range,
};

/// A directory glob parsed once and matched against many candidate paths.
/// The [module documentation](self) describes the syntax it accepts.
pub struct DirGlob {
    normalized: String,
    /// One segment list per brace alternative, so `{a,b}` is matched as
    /// the two patterns it stands for.
    alternatives: Vec<Alternative>,
}

struct Alternative {
    segments: Vec<Segment>,
    /// Indices of the first and last `**` segment after collapsing adjacent
    /// globstars, used to match fixed prefixes and suffixes in one pass.
    globstar_bounds: Option<(usize, usize)>,
}

impl Alternative {
    fn parse(pattern: &str) -> Self {
        let mut segments = Vec::new();
        let mut first_globstar = None;
        let mut last_globstar = None;
        for raw in pattern.split('/') {
            let segment = Segment::parse(raw);
            if matches!(segment, Segment::Globstar) {
                if matches!(segments.last(), Some(Segment::Globstar)) {
                    continue;
                }
                let index = segments.len();
                first_globstar.get_or_insert(index);
                last_globstar = Some(index);
            }
            segments.push(segment);
        }
        Self { segments, globstar_bounds: first_globstar.zip(last_globstar) }
    }

    fn matches(
        &self,
        candidate: &str,
        segments_buf: &mut Vec<Range<usize>>,
        segments_prepared: &mut bool,
        dp_buf: &mut Vec<bool>,
    ) -> bool {
        let Some((first_globstar, last_globstar)) = self.globstar_bounds else {
            return match_no_globstar(&self.segments, candidate);
        };
        if !*segments_prepared {
            fill_segment_ranges(candidate, segments_buf);
            *segments_prepared = true;
        }
        match_with_globstar(
            &self.segments,
            first_globstar,
            last_globstar,
            candidate,
            segments_buf,
            dp_buf,
        )
    }
}

impl DirGlob {
    pub fn new(pattern: &str) -> Self {
        let normalized = normalize(pattern).into_owned();
        let alternatives = if has_unmatched_open_brace(&normalized) {
            Vec::new()
        } else {
            expand_braces(&normalized)
                .iter()
                .map(|alternative| Alternative::parse(alternative))
                .collect()
        };
        DirGlob { normalized, alternatives }
    }

    /// Whether `candidate` matches this glob.
    pub fn is_match(&self, candidate: &str) -> bool {
        let candidate = normalize(candidate);
        let mut segments_buf = Vec::new();
        let mut dp_buf = Vec::new();
        self.is_match_normalized(&candidate, &mut segments_buf, &mut dp_buf)
    }

    pub(crate) fn is_match_normalized(
        &self,
        candidate: &str,
        segments_buf: &mut Vec<Range<usize>>,
        dp_buf: &mut Vec<bool>,
    ) -> bool {
        if candidate == self.normalized {
            return true;
        }
        let mut segments_prepared = false;
        self.alternatives
            .iter()
            .any(|alternative| {
                alternative.matches(candidate, segments_buf, &mut segments_prepared, dp_buf)
            })
    }
}

/// Normalize a glob pattern or candidate path: backslashes to `/`, then
/// a single trailing `/` stripped.
pub(crate) fn normalize(path: &str) -> Cow<'_, str> {
    if !path.contains('\\') {
        return Cow::Borrowed(path.strip_suffix('/').unwrap_or(path));
    }
    let stripped = path
        .strip_suffix(['/', '\\'])
        .unwrap_or(path);
    if !stripped.contains('\\') {
        return Cow::Borrowed(stripped);
    }
    Cow::Owned(stripped.replace('\\', "/"))
}

/// Normalize `path` into `buf` when backslashes remain after trimming the
/// trailing separator, borrowing `path` otherwise.
pub(crate) fn normalize_with_buf<'a>(path: &'a str, buf: &'a mut String) -> &'a str {
    if !path.contains('\\') {
        return path.strip_suffix('/').unwrap_or(path);
    }
    let stripped = path
        .strip_suffix(['/', '\\'])
        .unwrap_or(path);
    if !stripped.contains('\\') {
        return stripped;
    }
    buf.clear();
    for (index, segment) in stripped.split('\\').enumerate() {
        if index > 0 {
            buf.push('/');
        }
        buf.push_str(segment);
    }
    buf.as_str()
}

/// One `/`-delimited part of a pattern.
enum Segment {
    /// `**`, which spans whole segments rather than characters.
    Globstar,
    /// A segment with no wildcards or character classes.
    Literal(String),
    Tokens(Vec<Token>),
}

impl Segment {
    fn parse(segment: &str) -> Self {
        if segment == "**" {
            return Segment::Globstar;
        }
        if !segment.contains(['*', '?', '[']) {
            return Segment::Literal(segment.to_string());
        }
        let chars: Vec<char> = segment.chars().collect();
        let brackets = next_close_brackets(&chars);
        let mut tokens = Vec::with_capacity(chars.len());
        let mut index = 0;
        while let Some(&character) = chars.get(index) {
            index += 1;
            tokens.push(match character {
                '*' => Token::Star,
                '?' => Token::Char(CharPattern::Any),
                '[' => match CharClass::parse(&chars, &brackets, index) {
                    Some((class, next)) => {
                        index = next;
                        Token::Char(CharPattern::Class(class))
                    }
                    None => Token::Char(CharPattern::Literal('[')),
                },
                literal => Token::Char(CharPattern::Literal(literal)),
            });
        }
        Segment::Tokens(tokens)
    }

    fn matches_non_globstar(&self, text: &str) -> bool {
        match self {
            Segment::Literal(literal) => literal == text,
            Segment::Tokens(tokens) => segment_match(tokens, text),
            Segment::Globstar => false,
        }
    }
}

/// One element of a parsed pattern segment.
enum Token {
    /// `*`: any (possibly empty) run of characters.
    Star,
    Char(CharPattern),
}

/// A pattern element that consumes exactly one character.
enum CharPattern {
    /// `?`
    Any,
    Literal(char),
    Class(CharClass),
}

impl CharPattern {
    fn matches(&self, character: char) -> bool {
        match self {
            CharPattern::Any => true,
            CharPattern::Literal(literal) => *literal == character,
            CharPattern::Class(class) => class.matches(character),
        }
    }
}

/// A `[...]` bracket expression.
struct CharClass {
    negated: bool,
    members: Vec<ClassMember>,
}

enum ClassMember {
    Char(char),
    Range(char, char),
}

impl CharClass {
    /// Parse the bracket expression whose `[` sits just before `start`,
    /// returning it with the index past its `]`. An unterminated `[` has no
    /// class, and picomatch then treats the `[` as a literal character.
    fn parse(
        chars: &[char],
        next_close_bracket: &[Option<usize>],
        start: usize,
    ) -> Option<(Self, usize)> {
        let past_close = bracket_end(chars, next_close_bracket, start)?;
        let close = past_close - 1;
        let mut index = start;
        let negated = chars[index] == '^';
        if negated {
            index += 1;
        }
        let mut members = Vec::new();
        // A `]` in the first position is a member, not the terminator.
        if chars[index] == ']' {
            members.push(ClassMember::Char(']'));
            index += 1;
        }
        while index < close {
            // `a-c` is a range; a `-` that ends the expression is a member.
            match chars.get(index + 1) {
                Some('-') if index + 2 < close => {
                    members.push(ClassMember::Range(chars[index], chars[index + 2]));
                    index += 3;
                }
                _ => {
                    members.push(ClassMember::Char(chars[index]));
                    index += 1;
                }
            }
        }
        Some((CharClass { negated, members }, past_close))
    }

    fn matches(&self, character: char) -> bool {
        let contains = self.members
            .iter()
            .any(|member| match *member {
                ClassMember::Char(member) => member == character,
                ClassMember::Range(start, end) => (start..=end).contains(&character),
            });
        contains != self.negated
    }
}

fn match_no_globstar(pattern: &[Segment], candidate: &str) -> bool {
    let mut candidate_segments = candidate.split('/');
    for segment in pattern {
        let Some(candidate_segment) = candidate_segments.next() else {
            return false;
        };
        if !segment.matches_non_globstar(candidate_segment) {
            return false;
        }
    }
    candidate_segments.next().is_none()
}

fn fill_segment_ranges(candidate: &str, ranges: &mut Vec<Range<usize>>) {
    ranges.clear();
    let mut start = 0;
    for (idx, &byte) in candidate.as_bytes().iter().enumerate() {
        if byte == b'/' {
            ranges.push(start..idx);
            start = idx + 1;
        }
    }
    ranges.push(start..candidate.len());
}

fn match_with_globstar(
    pattern: &[Segment],
    first_globstar: usize,
    last_globstar: usize,
    candidate: &str,
    ranges: &[Range<usize>],
    dp: &mut Vec<bool>,
) -> bool {
    let prefix = &pattern[..first_globstar];
    let suffix = &pattern[last_globstar + 1..];
    if ranges.len() < prefix.len() + suffix.len() {
        return false;
    }
    if !prefix
        .iter()
        .zip(&ranges[..prefix.len()])
        .all(|(pat, range)| pat.matches_non_globstar(&candidate[range.clone()]))
    {
        return false;
    }
    let middle_end = ranges.len() - suffix.len();
    if !suffix
        .iter()
        .zip(&ranges[middle_end..])
        .all(|(pat, range)| pat.matches_non_globstar(&candidate[range.clone()]))
    {
        return false;
    }
    let middle_ranges = &ranges[prefix.len()..middle_end];
    if first_globstar == last_globstar {
        return !middle_ranges
            .iter()
            .any(|range| candidate[range.clone()].starts_with('.'));
    }
    match_with_globstar_dp(&pattern[first_globstar..=last_globstar], candidate, middle_ranges, dp)
}

fn match_with_globstar_dp(
    pattern: &[Segment],
    candidate: &str,
    ranges: &[Range<usize>],
    dp: &mut Vec<bool>,
) -> bool {
    let cand_len = ranges.len();
    dp.clear();
    dp.resize(cand_len + 1, false);
    dp[cand_len] = true;

    for segment in pattern.iter().rev() {
        match segment {
            Segment::Globstar => step_globstar(dp, candidate, ranges),
            Segment::Literal(_) | Segment::Tokens(_) => {
                if !step_segment(dp, segment, candidate, ranges) {
                    return false;
                }
            }
        }
    }
    dp[0]
}

fn step_globstar(dp: &mut [bool], candidate: &str, ranges: &[Range<usize>]) {
    for cand_idx in (0..ranges.len()).rev() {
        if !dp[cand_idx] && !candidate[ranges[cand_idx].clone()].starts_with('.') {
            dp[cand_idx] = dp[cand_idx + 1];
        }
    }
}

fn step_segment(
    dp: &mut [bool],
    segment: &Segment,
    candidate: &str,
    ranges: &[Range<usize>],
) -> bool {
    let cand_len = ranges.len();
    let mut any_matched = false;
    for cand_idx in 0..cand_len {
        let matched =
            dp[cand_idx + 1] && segment.matches_non_globstar(&candidate[ranges[cand_idx].clone()]);
        dp[cand_idx] = matched;
        any_matched |= matched;
    }
    dp[cand_len] = false;
    any_matched
}

/// Match a single pattern segment against a single candidate segment. Uses
/// the classic iterative wildcard match with backtracking so multiple `*`
/// in one segment (`a*b*c`) match correctly.
fn segment_match(pattern: &[Token], text: &str) -> bool {
    let leading_wildcard =
        matches!(pattern.first(), Some(Token::Star | Token::Char(CharPattern::Any)));
    if leading_wildcard && text.starts_with('.') {
        return false;
    }
    if text.is_ascii() {
        let bytes = text.as_bytes();
        return segment_match_chars(pattern, bytes.len(), |index| bytes[index] as char);
    }
    let chars: Vec<char> = text.chars().collect();
    segment_match_chars(pattern, chars.len(), |index| chars[index])
}

fn segment_match_chars(
    pattern: &[Token],
    text_len: usize,
    char_at: impl Fn(usize) -> char,
) -> bool {
    let (mut pat, mut txt) = (0usize, 0usize);
    // The last `*` seen and the text position it was matched against, so
    // a failed match can backtrack and let the `*` consume one more char.
    let mut backtrack: Option<(usize, usize)> = None;

    while txt < text_len {
        match pattern.get(pat) {
            Some(Token::Star) => {
                backtrack = Some((pat, txt));
                pat += 1;
            }
            Some(Token::Char(char_pattern)) if char_pattern.matches(char_at(txt)) => {
                pat += 1;
                txt += 1;
            }
            _ => match backtrack {
                Some((star_pat, star_txt)) => {
                    pat = star_pat + 1;
                    txt = star_txt + 1;
                    backtrack = Some((star_pat, txt));
                }
                None => return false,
            },
        }
    }
    while matches!(pattern.get(pat), Some(Token::Star)) {
        pat += 1;
    }
    pat == pattern.len()
}

mod braces;

#[cfg(test)]
mod tests;
