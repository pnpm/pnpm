//! One `/`-free segment of an ignore rule: minimatch's wildcards, character
//! classes, and extglobs, matched case-insensitively, or a literal name
//! matched with exact case.

mod parser;

use parser::Parser;
use std::cell::Cell;

/// A parsed segment.
#[derive(Debug)]
pub(super) struct SegmentPattern {
    kind: PatternKind,
    matches_empty: bool,
}

#[derive(Debug)]
enum PatternKind {
    Empty,
    AnyRun,
    Literal { case: LiteralCase, text: Box<str> },
    Prefix { case: LiteralCase, text: Box<str> },
    Suffix { case: LiteralCase, text: Box<str> },
    Wildcard(Vec<Node>),
    Extglob(Vec<Node>),
}

/// How a pattern's literal characters match a name's characters.
#[derive(Debug, Clone, Copy)]
pub(super) enum LiteralCase {
    /// Equal after Unicode lowercasing, so U+212A (Kelvin sign) matches `k`.
    Unicode,
    /// Equal ignoring ASCII case only.
    Ascii,
    /// Equal byte-for-byte / char-for-char.
    Exact,
}

#[derive(Debug)]
enum Node {
    Literal(char),
    AsciiLiteral(char),
    AnyChar,
    AnyRun,
    Class(CharClass),
    Extglob(ExtglobKind, Vec<Vec<Node>>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtglobKind {
    /// `@(…)`
    One,
    /// `?(…)`
    ZeroOrOne,
    /// `+(…)`
    OneOrMore,
    /// `*(…)`
    ZeroOrMore,
    /// `!(…)`
    Not,
}

#[derive(Debug)]
struct CharClass {
    negated: bool,
    items: Vec<ClassItem>,
}

#[derive(Debug)]
enum ClassItem {
    Range(char, char),
    Posix(PosixClass),
}

type PosixClass = fn(char) -> bool;

type Continuation<'a> = &'a dyn Fn(usize) -> bool;

/// The work an extglob match may take before the name counts as not
/// matching. Ignore files of git dependencies are untrusted, and extglob
/// backtracking is otherwise exponential in the worst case.
const MAX_MATCH_STEPS: usize = 1_000_000;

/// The nesting of backtracking calls a match may reach, for the same reason.
const MAX_MATCH_DEPTH: usize = 256;

impl SegmentPattern {
    pub(super) fn parse(segment: &str, literal_case: LiteralCase) -> Self {
        let chars: Vec<char> = segment.chars().collect();
        let mut parser = Parser::new(&chars, literal_case);
        let nodes = parser.parse_sequence(false);
        let has_extglob = nodes
            .iter()
            .any(|node| matches!(node, Node::Extglob(..)));
        let kind = classify_kind(nodes, has_extglob, literal_case);
        let matches_empty = match &kind {
            PatternKind::Empty => true,
            PatternKind::Extglob(nodes) => match_extglob(nodes, "", &mut Vec::new()),
            _ => false,
        };
        SegmentPattern { kind, matches_empty }
    }

    /// Matches `segment` itself, with exact case and no glob syntax.
    pub(super) fn exact(segment: &str) -> Self {
        if segment.is_empty() {
            Self { kind: PatternKind::Empty, matches_empty: true }
        } else {
            Self {
                kind: PatternKind::Literal { case: LiteralCase::Exact, text: segment.into() },
                matches_empty: false,
            }
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        matches!(self.kind, PatternKind::Empty)
    }

    pub(super) fn matches_empty(&self) -> bool {
        self.matches_empty
    }

    /// minimatch requires a segment that is a lone `*` to match at least one
    /// character, while `*` beside anything else may match none.
    pub(super) fn matches_with(&self, name: &str, chars_buf: &mut Vec<char>) -> bool {
        match &self.kind {
            PatternKind::Empty => name.is_empty(),
            PatternKind::AnyRun => !name.is_empty(),
            PatternKind::Literal { case, text } => match_literal(*case, name, text),
            PatternKind::Prefix { case, text } => match_prefix(*case, name, text),
            PatternKind::Suffix { case, text } => match_suffix(*case, name, text),
            PatternKind::Wildcard(nodes) => wildcard_str(nodes, name),
            PatternKind::Extglob(nodes) => match_extglob(nodes, name, chars_buf),
        }
    }
}

fn classify_kind(nodes: Vec<Node>, has_extglob: bool, case: LiteralCase) -> PatternKind {
    if has_extglob {
        return PatternKind::Extglob(nodes);
    }
    if nodes.is_empty() {
        return PatternKind::Empty;
    }
    if matches!(nodes.as_slice(), [Node::AnyRun]) {
        return PatternKind::AnyRun;
    }
    if let Some(text) = collect_literal_text(&nodes) {
        return PatternKind::Literal { case, text };
    }
    if matches!(nodes.first(), Some(Node::AnyRun))
        && let Some(text) = collect_literal_text(&nodes[1..])
    {
        return PatternKind::Suffix { case, text };
    }
    if matches!(nodes.last(), Some(Node::AnyRun))
        && let Some(text) = collect_literal_text(&nodes[..nodes.len() - 1])
    {
        return PatternKind::Prefix { case, text };
    }
    PatternKind::Wildcard(nodes)
}

fn collect_literal_text(nodes: &[Node]) -> Option<Box<str>> {
    let mut text = String::with_capacity(nodes.len());
    for node in nodes {
        match node {
            Node::Literal(ch) | Node::AsciiLiteral(ch) => text.push(*ch),
            _ => return None,
        }
    }
    Some(text.into_boxed_str())
}

struct Matcher<'a> {
    chars: &'a [char],
    steps: Cell<usize>,
    depth: Cell<usize>,
    /// Set once the match exceeds [`MAX_MATCH_STEPS`] or [`MAX_MATCH_DEPTH`].
    exhausted: Cell<bool>,
}

impl Matcher<'_> {
    /// Whether `nodes` match from `pos` with `rest` accepting where they end.
    fn sequence(&self, nodes: &[Node], pos: usize, rest: Continuation<'_>) -> bool {
        let steps = self.steps.get() + 1;
        self.steps.set(steps);
        if steps > MAX_MATCH_STEPS || self.depth.get() >= MAX_MATCH_DEPTH {
            self.exhausted.set(true);
        }
        if self.exhausted.get() {
            return false;
        }
        self.depth.set(self.depth.get() + 1);
        let matched = self.backtrack(nodes, pos, rest);
        self.depth.set(self.depth.get() - 1);
        matched
    }

    /// Consumes leading single-character nodes in a loop, so only `*` and
    /// extglobs nest calls.
    fn backtrack(&self, nodes: &[Node], mut pos: usize, rest: Continuation<'_>) -> bool {
        let mut remaining = nodes;
        while let Some((node, tail)) = remaining.split_first() {
            let tail_then_rest = |end: usize| self.sequence(tail, end, rest);
            match node {
                Node::AnyRun => return (pos..=self.chars.len()).any(tail_then_rest),
                Node::Extglob(kind, alternatives) => {
                    return self.extglob(*kind, alternatives, pos, &tail_then_rest);
                }
                single
                    if self
                        .char_at(pos)
                        .is_some_and(|current| single.matches_char(current)) =>
                {
                    pos += 1;
                    remaining = tail;
                }
                _ => return false,
            }
        }
        rest(pos)
    }

    /// `!(…)` follows minimatch: it fails when an alternative followed by the
    /// rest of the segment matches here, and otherwise matches any run.
    fn extglob(
        &self,
        kind: ExtglobKind,
        alternatives: &[Vec<Node>],
        pos: usize,
        rest: Continuation<'_>,
    ) -> bool {
        match kind {
            ExtglobKind::One => self.any_alternative(alternatives, pos, rest),
            ExtglobKind::ZeroOrOne => rest(pos) || self.any_alternative(alternatives, pos, rest),
            ExtglobKind::OneOrMore => self.repeat(alternatives, pos, rest),
            ExtglobKind::ZeroOrMore => rest(pos) || self.repeat(alternatives, pos, rest),
            ExtglobKind::Not => {
                !self.any_alternative(alternatives, pos, rest)
                    && (pos..=self.chars.len()).any(rest)
            }
        }
    }

    fn any_alternative(
        &self,
        alternatives: &[Vec<Node>],
        pos: usize,
        rest: Continuation<'_>,
    ) -> bool {
        alternatives
            .iter()
            .any(|alternative| self.sequence(alternative, pos, rest))
    }

    /// One or more alternatives in a row. A repetition must consume input, so
    /// an alternative that matches the empty string cannot loop forever.
    fn repeat(&self, alternatives: &[Vec<Node>], pos: usize, rest: Continuation<'_>) -> bool {
        self.any_alternative(alternatives, pos, &|end| {
            rest(end) || (end > pos && self.repeat(alternatives, end, rest))
        })
    }

    fn char_at(&self, pos: usize) -> Option<char> {
        self.chars.get(pos).copied()
    }
}

impl Node {
    /// Whether a node that consumes exactly one character accepts `current`.
    fn matches_char(&self, current: char) -> bool {
        match self {
            Node::Literal(literal) => chars_eq_ignoring_case(current, *literal),
            Node::AsciiLiteral(literal) => current.eq_ignore_ascii_case(literal),
            Node::AnyChar => true,
            Node::Class(class) => class.matches(current),
            Node::AnyRun | Node::Extglob(..) => false,
        }
    }
}

fn match_extglob(nodes: &[Node], name: &str, chars_buf: &mut Vec<char>) -> bool {
    chars_buf.clear();
    chars_buf.extend(name.chars());
    let matcher = Matcher {
        chars: chars_buf,
        steps: Cell::new(0),
        depth: Cell::new(0),
        exhausted: Cell::new(false),
    };
    let matched = matcher.sequence(nodes, 0, &|end| end == chars_buf.len());
    matched && !matcher.exhausted.get()
}

/// Matches nodes without extglobs directly against UTF-8 `name`. Only the
/// latest `*` is retried, keeping work proportional to `name.len() * nodes.len()`.
fn wildcard_str(nodes: &[Node], name: &str) -> bool {
    let (mut node_index, mut byte_pos) = (0, 0);
    let mut retry: Option<(usize, usize)> = None;
    while byte_pos < name.len() {
        let current = next_char(name, byte_pos);
        match nodes.get(node_index) {
            Some(Node::AnyRun) => {
                retry = Some((node_index, byte_pos));
                node_index += 1;
                continue;
            }
            Some(node) if node.matches_char(current) => {
                node_index += 1;
                byte_pos += current.len_utf8();
                continue;
            }
            _ => {}
        }
        let Some((star_index, star_pos)) = retry else { return false };
        let next_pos = star_pos + next_char(name, star_pos).len_utf8();
        retry = Some((star_index, next_pos));
        node_index = star_index + 1;
        byte_pos = next_pos;
    }
    nodes[node_index..]
        .iter()
        .all(|node| matches!(node, Node::AnyRun))
}

fn next_char(text: &str, byte_pos: usize) -> char {
    let byte = text.as_bytes()[byte_pos];
    if byte.is_ascii() {
        char::from(byte)
    } else {
        // `byte_pos` advances by `char::len_utf8` from 0 while `< text.len()`.
        text[byte_pos..].chars().next().unwrap()
    }
}

fn match_literal(case: LiteralCase, name: &str, text: &str) -> bool {
    match case {
        LiteralCase::Exact => name == text,
        LiteralCase::Ascii => name.eq_ignore_ascii_case(text),
        LiteralCase::Unicode if name.is_ascii() && text.is_ascii() => {
            name.eq_ignore_ascii_case(text)
        }
        LiteralCase::Unicode => chars_eq_ignoring_case_str(name, text),
    }
}

fn match_prefix(case: LiteralCase, name: &str, text: &str) -> bool {
    match case {
        LiteralCase::Exact => name.starts_with(text),
        LiteralCase::Ascii => {
            name.len() >= text.len()
                && name.as_bytes()[..text.len()].eq_ignore_ascii_case(text.as_bytes())
        }
        LiteralCase::Unicode if name.is_ascii() && text.is_ascii() => {
            name.len() >= text.len()
                && name.as_bytes()[..text.len()].eq_ignore_ascii_case(text.as_bytes())
        }
        LiteralCase::Unicode => iter_chars_match_prefix(name.chars(), text.chars()),
    }
}

fn match_suffix(case: LiteralCase, name: &str, text: &str) -> bool {
    match case {
        LiteralCase::Exact => name.ends_with(text),
        LiteralCase::Ascii => {
            name.len() >= text.len()
                && name.as_bytes()[name.len() - text.len()..].eq_ignore_ascii_case(text.as_bytes())
        }
        LiteralCase::Unicode if name.is_ascii() && text.is_ascii() => {
            name.len() >= text.len()
                && name.as_bytes()[name.len() - text.len()..].eq_ignore_ascii_case(text.as_bytes())
        }
        LiteralCase::Unicode => iter_chars_match_prefix(name.chars().rev(), text.chars().rev()),
    }
}

fn iter_chars_match_prefix(
    mut name_chars: impl Iterator<Item = char>,
    pattern_chars: impl Iterator<Item = char>,
) -> bool {
    for pat in pattern_chars {
        let Some(cur) = name_chars.next() else { return false };
        if !chars_eq_ignoring_case(cur, pat) {
            return false;
        }
    }
    true
}

fn chars_eq_ignoring_case_str(left: &str, right: &str) -> bool {
    let mut left_chars = left.chars();
    let mut right_chars = right.chars();
    loop {
        match (left_chars.next(), right_chars.next()) {
            (Some(left_char), Some(right_char))
                if chars_eq_ignoring_case(left_char, right_char) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

impl CharClass {
    fn matches(&self, current: char) -> bool {
        let lower = current
            .to_lowercase()
            .next()
            .unwrap_or(current);
        let upper = current
            .to_uppercase()
            .next()
            .unwrap_or(current);
        let found = self.items
            .iter()
            .any(|item| match item {
                ClassItem::Range(low, high) => [current, lower, upper]
                    .iter()
                    .any(|candidate| (low..=high).contains(&candidate)),
                ClassItem::Posix(class) => class(current),
            });
        found != self.negated
    }
}

fn chars_eq_ignoring_case(left: char, right: char) -> bool {
    left == right || left.to_lowercase().eq(right.to_lowercase())
}
