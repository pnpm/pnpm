/// The most alternatives a pattern may expand to. Past this cap the braces
/// stay literal, which bounds both the patterns held at once and the work a
/// selector such as `{a,b}{a,b}{a,b}...` can ask for.
const MAX_ALTERNATIVES: usize = 1024;

/// The deepest brace nesting a pattern may use before its braces are taken
/// as literal text. Real selectors nest a level or two; the limit keeps
/// [`expand_braces`] from recursing arbitrarily deep on a malformed one.
const MAX_BRACE_DEPTH: usize = 32;

/// Whether a `{` in `pattern` is left open. picomatch compiles such a
/// pattern to a regex that matches nothing, so the exact-text shortcut in
/// [`super::DirGlob::is_match`] is all that is left of it: no alternative it
/// could expand to says the same thing.
pub(super) fn has_unmatched_open_brace(pattern: &str) -> bool {
    pattern.contains('{') && brace_spans(&pattern.chars().collect::<Vec<_>>()).unmatched_open
}

/// Expand `{a,b}` alternatives into the patterns they stand for. A pattern
/// without an expandable group, or one whose expansion is refused by
/// [`expand_alternatives`], yields itself.
pub(super) fn expand_braces(pattern: &str) -> Vec<String> {
    expand_alternatives(pattern).unwrap_or_else(|| vec![pattern.to_string()])
}

/// The patterns `pattern` stands for, or `None` when expanding it would
/// pass [`MAX_ALTERNATIVES`] or [`MAX_BRACE_DEPTH`]. Refusal propagates out
/// of a nested group, so an alternative too wide to expand takes the whole
/// pattern with it rather than leaving its siblings selectable.
///
/// One left-to-right pass carries a growing set of prefixes, so the pattern
/// is scanned once however many groups it holds. Rescanning it per group
/// would be quadratic, and a single-branch group such as `{a..c}` would
/// never reach the cap that otherwise bounds the work.
fn expand_alternatives(pattern: &str) -> Option<Vec<String>> {
    if !pattern.contains('{') {
        return Some(vec![pattern.to_string()]);
    }
    let chars: Vec<char> = pattern.chars().collect();
    let spans = brace_spans(&chars);
    if spans.max_depth > MAX_BRACE_DEPTH {
        return None;
    }

    let mut expanded = vec![String::new()];
    let mut literal_start = 0;
    while let Some(group) = next_brace_group(&chars, &spans, literal_start) {
        let mut branches = Vec::new();
        for alternative in &group.alternatives {
            // An alternative may hold groups of its own. Nesting is capped
            // above, so this recursion is bounded.
            branches.extend(expand_alternatives(alternative)?);
            // Applying the cap as the branches accumulate refuses a group of
            // many wide alternatives before it holds every one of them.
            if expanded.len() * branches.len() > MAX_ALTERNATIVES {
                return None;
            }
        }
        let literal: String = chars[literal_start..group.start].iter().collect();
        expanded = join_branches(&expanded, &literal, &branches);
        literal_start = group.close + 1;
    }

    let tail: String = chars[literal_start..].iter().collect();
    for alternative in &mut expanded {
        alternative.push_str(&tail);
    }
    Some(expanded)
}

/// A brace group that stands for something other than its own text.
struct BraceGroup {
    start: usize,
    close: usize,
    alternatives: Vec<String>,
}

/// The first expandable group at or after `from`. Braces inside a bracket
/// expression, braces left open, and braces holding no top-level comma are
/// all ordinary text, so the scan continues past them.
fn next_brace_group(chars: &[char], spans: &BraceSpans, from: usize) -> Option<BraceGroup> {
    let mut index = from;
    while index < chars.len() {
        if chars[index] == '[' {
            index = bracket_end(chars, &spans.next_close_bracket, index + 1).unwrap_or(index + 1);
            continue;
        }
        let Some(close) = (chars[index] == '{')
            .then(|| spans.closes[index])
            .flatten()
        else {
            index += 1;
            continue;
        };
        let content: String = chars[index + 1..close].iter().collect();
        if let Some(alternatives) = brace_alternatives(&content) {
            return Some(BraceGroup { start: index, close, alternatives });
        }
        // The braces are literal, but a group nested inside them still
        // expands: picomatch reads `{{a,b}}` as a literal `{`, the group,
        // and a literal `}`.
        index += 1;
    }
    None
}

/// Every prefix, followed by `literal` and one of `branches`.
fn join_branches(prefixes: &[String], literal: &str, branches: &[String]) -> Vec<String> {
    let mut joined = Vec::with_capacity(prefixes.len() * branches.len());
    for prefix in prefixes {
        for branch in branches {
            joined.push(format!("{prefix}{literal}{branch}"));
        }
    }
    joined
}

/// What a brace group's `content` stands for, or `None` when it is
/// ordinary text.
fn brace_alternatives(content: &str) -> Option<Vec<String>> {
    let alternatives = split_top_level(content, &[',']);
    if !content.contains("..") || split_top_level(content, &['.', '.']).len() < 2 {
        return (alternatives.len() > 1).then_some(alternatives);
    }
    // A `..` anywhere makes the whole group one character class, and each
    // comma joins it as a member of its own rather than separating
    // alternatives.
    let mut members = vec![",".to_string(); alternatives.len() - 1];
    for alternative in &alternatives {
        let endpoints = split_top_level(alternative, &['.', '.']);
        members.extend(
            endpoints
                .into_iter()
                .filter(|endpoint| !endpoint.is_empty()),
        );
    }
    // picomatch builds the class only from members it can order. One of
    // several characters would leave the rest as stray members of a class
    // that selects them one at a time, so it keeps the group as text, as
    // does a group naming no member at all.
    if members.is_empty()
        || members
            .iter()
            .any(|member| member.chars().count() != 1)
    {
        return None;
    }
    members.sort();
    // A `^` first in the class would negate it and a `]` would close it
    // early. picomatch escapes both and keeps them members; this syntax has
    // no escape, so leave the group as text rather than misread it.
    if members[0] == "^"
        || members
            .iter()
            .any(|member| member == "]")
    {
        return None;
    }
    Some(vec![format!("[{}]", members.join("-"))])
}

/// Split `content` on every `separator` outside a nested brace group or a
/// bracket expression. A separator within a nested group belongs to that
/// group, so `{{a,b}}` holds one alternative rather than two.
fn split_top_level(content: &str, separator: &[char]) -> Vec<String> {
    let chars: Vec<char> = content.chars().collect();
    let spans = brace_spans(&chars);
    let brackets = &spans.next_close_bracket;
    let mut parts = Vec::new();
    let mut part_start = 0;
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '[' => index = bracket_end(&chars, brackets, index + 1).unwrap_or(index + 1),
            '{' => {
                index = spans.closes[index]
                    .map(|close| close + 1)
                    .unwrap_or(index + 1);
            }
            _ if chars[index..].starts_with(separator) => {
                parts.push(chars[part_start..index].iter().collect());
                index += separator.len();
                part_start = index;
            }
            _ => index += 1,
        }
    }
    parts.push(chars[part_start..].iter().collect());
    parts
}

/// Where a pattern's brace groups begin and end.
struct BraceSpans {
    /// For each `{`, the index of the `}` that closes it.
    closes: Vec<Option<usize>>,
    /// The [`next_close_brackets`] table for the whole pattern.
    next_close_bracket: Vec<Option<usize>>,
    /// Whether any `{` is left open.
    unmatched_open: bool,
    /// The deepest nesting any group reaches.
    max_depth: usize,
}

/// Locate every brace group in one pass. Scanning once keeps a pattern of
/// many unterminated `{` or `[` linear rather than rescanning the tail for
/// each of them, and leaves no recursion for a deeply nested selector to
/// overflow.
fn brace_spans(chars: &[char]) -> BraceSpans {
    let next_close_bracket = next_close_brackets(chars);
    let mut closes = vec![None; chars.len()];
    let mut open = Vec::new();
    let mut max_depth = 0;
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '[' => {
                index = bracket_end(chars, &next_close_bracket, index + 1).unwrap_or(index + 1);
                continue;
            }
            '{' => {
                open.push(index);
                max_depth = max_depth.max(open.len());
            }
            '}' => {
                if let Some(start) = open.pop() {
                    closes[start] = Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    BraceSpans { closes, next_close_bracket, unmatched_open: !open.is_empty(), max_depth }
}

/// For each index, the next `]` at or after it, so the end of a bracket
/// expression is a lookup rather than a scan of the tail.
pub(super) fn next_close_brackets(chars: &[char]) -> Vec<Option<usize>> {
    let mut table = vec![None; chars.len()];
    let mut next = None;
    for index in (0..chars.len()).rev() {
        if chars[index] == ']' {
            next = Some(index);
        }
        table[index] = next;
    }
    table
}

/// The index just past the `]` closing the bracket expression opened just
/// before `start`, or `None` when it is unterminated. A `^` and then a `]`
/// right after the `[` are part of the expression rather than its end.
/// `next_close_bracket` is a [`next_close_brackets`] table, which makes this
/// a lookup rather than a scan.
pub(super) fn bracket_end(
    chars: &[char],
    next_close_bracket: &[Option<usize>],
    start: usize,
) -> Option<usize> {
    let mut index = start;
    if chars.get(index) == Some(&'^') {
        index += 1;
    }
    if chars.get(index) == Some(&']') {
        index += 1;
    }
    next_close_bracket
        .get(index)
        .copied()
        .flatten()
        .map(|close| close + 1)
}
