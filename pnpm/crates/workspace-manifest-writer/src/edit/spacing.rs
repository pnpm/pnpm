use super::scanning::{
    Line,
    lines,
    structural_indent,
    top_level_key_line,
};
use std::ops::Range;

/// Start of the separator run of blank lines that ends at `line_start`: the
/// blank run minus any line the block scalar open above it holds as content,
/// such as a whitespace line indented past the scalar's body.
pub(super) fn separator_run_start(text: &str, line_start: usize) -> usize {
    let run_start = blank_run_start(text, line_start);
    let Some((lines_above, mut active)) = open_scalar_at(text, line_start) else {
        return run_start;
    };
    lines_above
        .iter()
        .filter(|line| matches!(active.classify(line.content(text)), ScalarLine::Owned))
        .fold(run_start, |owned_end, line| owned_end.max(line.end))
}

/// Whether the block scalar open above `start` would take any line of
/// `text[start..end]` into its value: every blank line for a keep-chomped
/// scalar, a whitespace line indented past the body for any scalar.
fn blanks_join_open_scalar(text: &str, start: usize, end: usize) -> bool {
    let Some((lines_above, mut active)) = open_scalar_at(text, start) else {
        return false;
    };
    for line in &lines_above {
        active.classify(line.content(text));
    }
    let tail = &text[start..end];
    lines(tail)
        .iter()
        .any(|line| matches!(active.classify(line.content(tail)), ScalarLine::Owned))
}

/// The block scalar still open at `line_start`, with the lines between its
/// header and `line_start` left for the caller to classify.
fn open_scalar_at(text: &str, line_start: usize) -> Option<(Vec<Line>, ActiveBlockScalar)> {
    let mut all = lines(&text[..line_start]);
    let header_idx = enclosing_block_scalar(text, &all)?;
    let header = all[header_idx].content(text);
    let active = ActiveBlockScalar::open(indent_width(header), header)?;
    all.drain(..=header_idx);
    Some((all, active))
}

/// Index of the header of the block scalar still open at the end of `all`.
/// When header-like lines nest, the outermost open one is the header: an open
/// scalar turns every header-like line inside it into text.
fn enclosing_block_scalar(text: &str, all: &[Line]) -> Option<usize> {
    // A header is less indented than every line of its body, so only lines
    // that climb out past everything below them are candidates. A top-level
    // line ends the walk, a scalar's body is always indented past its key.
    let mut enclosing_indent = usize::MAX;
    let mut found = None;
    for (idx, line) in all
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, line)| !is_blank(line.content(text)))
    {
        let indent = indent_width(line.content(text));
        if indent >= enclosing_indent {
            continue;
        }
        if scalar_active_through(text, &all[idx..], indent) {
            found = Some(idx);
        }
        if indent == 0 {
            break;
        }
        enclosing_indent = indent;
    }
    found
}

/// Whether `content` holds only YAML whitespace. A non-breaking space is
/// text to YAML, so Unicode-aware trimming would misread such a line.
fn is_blank(content: &str) -> bool {
    content
        .trim_matches([' ', '\t', '\r'])
        .is_empty()
}

/// Whether the block scalar opened on `slice[0]` at `header_indent` is still
/// active after walking every remaining line in `slice`.
fn scalar_active_through(text: &str, slice: &[Line], header_indent: usize) -> bool {
    let Some(mut active) = ActiveBlockScalar::open(header_indent, slice[0].content(text)) else {
        return false;
    };
    slice[1..]
        .iter()
        .all(|line| !matches!(active.classify(line.content(text)), ScalarLine::Ended))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Chomping {
    Keep,
    Other,
}

#[derive(Clone, Copy)]
struct BlockScalarHeader {
    explicit_indent: Option<usize>,
    chomping: Chomping,
}

pub(super) enum ScalarLine {
    Owned,
    BlankUnowned,
    Ended,
}

pub(super) struct ActiveBlockScalar {
    header_indent: usize,
    body_indent: Option<usize>,
    chomping: Chomping,
}

impl ActiveBlockScalar {
    pub(super) fn open(header_indent: usize, content: &str) -> Option<Self> {
        let header = parse_block_scalar_header(content)?;
        let body_indent = header.explicit_indent.map(|offset| header_indent + offset);
        Some(Self { header_indent, body_indent, chomping: header.chomping })
    }

    pub(super) fn classify(&mut self, content: &str) -> ScalarLine {
        let line = content.strip_suffix('\r').unwrap_or(content);
        let spaces = indent_width(line);
        if spaces == line.len() {
            let is_content = self.body_indent.is_some_and(|min| spaces > min);
            return if is_content || self.chomping == Chomping::Keep {
                ScalarLine::Owned
            } else {
                ScalarLine::BlankUnowned
            };
        }
        if self.body_indent.is_none() && spaces > self.header_indent {
            self.body_indent = Some(spaces);
        }
        match self.body_indent {
            Some(min) if spaces >= min => ScalarLine::Owned,
            _ => ScalarLine::Ended,
        }
    }
}

/// Parse a YAML block-scalar header (`|`, `>`, with optional chomping `-`/`+`
/// and explicit indentation digit `1..=9`) in value position on `content`.
/// A header inside an ordinary scalar, a comment, or a quoted key is text.
fn parse_block_scalar_header(content: &str) -> Option<BlockScalarHeader> {
    let mut line = content.trim_start();
    while let Some(item) = line.strip_prefix("- ") {
        line = item.trim_start();
    }
    parse_block_scalar_value(line).or_else(|| line_value(line).and_then(parse_block_scalar_value))
}

/// The value of a `key: value` line, or `None` when the line declares none.
/// The delimiter is the first `:` that ends the line or is followed by
/// whitespace *outside* a quoted scalar and before any comment, so neither a
/// quoted key holding `: ` nor a comment holding one is mistaken for it.
fn line_value(line: &str) -> Option<&str> {
    let mut quote = None;
    let mut escaped = false;
    for (index, char) in line.char_indices() {
        if escaped {
            escaped = false;
        } else if let Some(open) = quote {
            escaped = escapes_next(line, index, char, open);
            quote = (escaped || char != open).then_some(open);
        } else {
            match scan_outside_scalar(line, index, char) {
                Scan::OpensScalar => quote = Some(char),
                Scan::Comment => return None,
                Scan::Value(value) => return Some(value),
                Scan::Keep => {}
            }
        }
    }
    None
}

/// Whether the character escapes the next one inside an open scalar: a
/// backslash in a double-quoted scalar, or the first of a doubled quote in a
/// single-quoted one.
fn escapes_next(line: &str, index: usize, char: char, open: char) -> bool {
    match open {
        '"' => char == '\\',
        _ => char == '\'' && line[index + 1..].starts_with('\''),
    }
}

/// What one character means outside a quoted scalar.
enum Scan<'a> {
    OpensScalar,
    /// The rest of the line is a comment, so the line declares no value.
    Comment,
    /// The `key:` delimiter, with the value that follows it.
    Value(&'a str),
    /// Part of the key.
    Keep,
}

fn scan_outside_scalar(line: &str, index: usize, char: char) -> Scan<'_> {
    match char {
        // A quote only opens a scalar at the start of a token: the
        // apostrophe in a plain key like `it's` is part of the key.
        '\'' | '"'
            if index == 0 || line[..index].ends_with([' ', '\t', ':', '-', '[', '{', ',']) =>
        {
            Scan::OpensScalar
        }
        '#' if index == 0 || line[..index].ends_with([' ', '\t']) => Scan::Comment,
        ':' => {
            let value = &line[index + 1..];
            if value.is_empty() || value.starts_with([' ', '\t']) {
                return Scan::Value(value.trim_start());
            }
            Scan::Keep
        }
        _ => Scan::Keep,
    }
}

/// Parse a block scalar header (`|` or `>`) with optional chomping (`+`/`-`)
/// and explicit indentation digit (`1..=9`), in either order, with or without a
/// trailing `#` comment. Any anchor and tag properties in front of the header
/// (`&notes |+`, `!!str >+`) are skipped.
fn parse_block_scalar_value(value: &str) -> Option<BlockScalarHeader> {
    let mut value = value.trim();
    while value.starts_with(['&', '!']) {
        let (_, rest) = value.split_once([' ', '\t'])?;
        value = rest.trim_start();
    }
    let after_style = value.strip_prefix(['|', '>'])?;
    let (indicators, trailing) = match after_style.find([' ', '\t']) {
        Some(pos) => (&after_style[..pos], after_style[pos..].trim_start()),
        None => (after_style, ""),
    };
    if !trailing.is_empty() && !trailing.starts_with('#') {
        return None;
    }
    let mut explicit_indent = None;
    let mut chomping = None;
    for ch in indicators.chars() {
        match ch {
            '+' if chomping.is_none() => chomping = Some(Chomping::Keep),
            '-' if chomping.is_none() => chomping = Some(Chomping::Other),
            '1'..='9' if explicit_indent.is_none() => {
                explicit_indent = Some((ch as u8 - b'0') as usize);
            }
            _ => return None,
        }
    }
    let chomping = chomping.unwrap_or(Chomping::Other);
    Some(BlockScalarHeader { explicit_indent, chomping })
}

/// Leading-space count of `content`, whatever the line holds, unlike
/// [`structural_indent`], which reads a comment or a blank as unindented.
/// Block scalar bodies can hold both.
fn indent_width(content: &str) -> usize {
    content.len() - content.trim_start_matches(' ').len()
}

/// Start of the run of blank lines immediately preceding `line_start`, or
/// `line_start` itself when the preceding line is not blank.
pub(super) fn blank_run_start(text: &str, line_start: usize) -> usize {
    let mut start = line_start;
    let prefix = &text[..line_start];
    for line in lines(prefix).iter().rev() {
        if !is_blank(line.content(prefix)) {
            break;
        }
        start = line.start;
    }
    start
}

/// Whether every original non-first top-level key has a blank line before it.
/// Judged once, on the document as parsed: an edit that drops a key must not
/// change how the surviving blocks are separated.
pub(crate) fn uses_blank_line_style(text: &str, top_level_keys: &[String]) -> bool {
    if top_level_keys.len() < 2 {
        return false;
    }
    let all = lines(text);
    let mut non_first = 0;
    let mut non_first_with_blank = 0;
    for key in &top_level_keys[1..] {
        let Some(idx) = top_level_key_line(text, &all, key) else {
            continue;
        };
        non_first += 1;
        if has_blank_before(text, &all, idx) {
            non_first_with_blank += 1;
        }
    }
    non_first > 0 && non_first == non_first_with_blank
}

/// Whether `text`'s final line is blank, by the same [`is_blank`] test
/// [`blank_run_start`] uses, so a whitespace-only separator counts as one too.
pub(super) fn ends_with_blank_line(text: &str) -> bool {
    lines(text)
        .last()
        .is_some_and(|line| is_blank(line.content(text)))
}

/// Blank lines left without a role once a mapping entry indented by
/// `entry_indent` is cut out at `start`:
///
/// - the blanks below the cut, when the line above it is blank or the
///   mapping's own key, so the neighbours keep a single separator and the
///   mapping does not open with a blank;
/// - the blanks below the cut, when the block scalar above would take any of
///   them into its value;
/// - every blank around the cut, when nothing but blanks follows it, except
///   the lines a block scalar above holds as content.
pub(super) fn orphaned_separator(text: &str, start: usize, entry_indent: usize) -> Range<usize> {
    let blank_end = leading_blank_end(text, start);
    if blank_end == text.len() {
        return separator_run_start(text, start)..blank_end;
    }
    if blank_end == start {
        return start..start;
    }
    let prefix = &text[..start];
    let opens_gap = lines(prefix)
        .last()
        .is_none_or(|line| {
            let content = line.content(prefix);
            is_blank(content)
                || structural_indent(content).is_some_and(|indent| indent < entry_indent)
        });
    if opens_gap || blanks_join_open_scalar(text, start, blank_end) {
        start..blank_end
    } else {
        start..start
    }
}

/// Byte offset after any blank lines starting at `start`.
fn leading_blank_end(text: &str, start: usize) -> usize {
    let mut offset = start;
    for line in text[start..].split_inclusive('\n') {
        if !is_blank(line.strip_suffix('\n').unwrap_or(line)) {
            break;
        }
        offset += line.len();
    }
    offset
}

/// Whether a blank line precedes the key at `idx`, looking past the key's own
/// leading comment lines.
fn has_blank_before(text: &str, all: &[Line], idx: usize) -> bool {
    let mut cursor = idx;
    while cursor > 0 {
        let prev = &all[cursor - 1];
        let trimmed = prev.content(text).trim_start();
        if trimmed.is_empty() {
            return true;
        }
        if trimmed.starts_with('#') {
            cursor -= 1;
            continue;
        }
        return false;
    }
    false
}
