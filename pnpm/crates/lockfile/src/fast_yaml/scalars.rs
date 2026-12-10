//! Scalar typing and quoted/flow scalar parsing for the fast path.

use super::scan::{
    Bail,
    Node,
    PResult,
    key_hash,
};
use std::borrow::Cow;

/// A plain scalar ends at a ` #` comment.
pub(crate) fn strip_comment(text: &str) -> &str {
    if let Some(at) = text.find(" #") { &text[..at] } else { text }
}

/// Type a plain scalar the way YAML's core schema resolves it.
pub(crate) fn resolve_plain(text: &str) -> Node<'_> {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Node::Null,
        _ => {}
    }
    // serde_saphyr resolves YAML 1.1 booleans, case-insensitively.
    if let Some(boolean) = parse_yaml11_bool(text) {
        return Node::Bool(boolean);
    }
    if let Some(int) = resolve_int(text) {
        return int;
    }
    // A leading-zero decimal (`081`) is not an int; like js-yaml, it
    // resolves as a float.
    let unsigned = text
        .strip_prefix(['-', '+'])
        .unwrap_or(text);
    if unsigned.len() > 1
        && unsigned.starts_with('0')
        && unsigned.bytes().all(|byte| byte.is_ascii_digit())
        && let Ok(float) = text.parse::<f64>()
    {
        return Node::Float(float);
    }
    if resolves_float(text)
        && let Ok(float) = text.parse::<f64>()
    {
        return Node::Float(float);
    }
    Node::Str(Cow::Borrowed(text))
}

fn resolve_int(text: &str) -> Option<Node<'_>> {
    let negative = text.starts_with('-');
    let unsigned = text
        .strip_prefix(['-', '+'])
        .unwrap_or(text);
    let (radix, digits) = split_int_radix(unsigned);
    // A decimal with a leading zero (`081`) is not an int.
    if radix == 10 && digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    if !is_int_digits(digits, radix) {
        return None;
    }
    let cleaned: String = digits
        .chars()
        .filter(|&c| c != '_')
        .collect();
    let magnitude = u64::from_str_radix(&cleaned, radix).ok()?;
    if negative {
        return Some(match i64::try_from(magnitude) {
            Ok(int) => Node::Int(-int),
            Err(_) => Node::Float(-(magnitude as f64)),
        });
    }
    Some(match i64::try_from(magnitude) {
        Ok(int) => Node::Int(int),
        Err(_) => Node::UInt(magnitude),
    })
}

/// The YAML 1.1 boolean literals `serde_saphyr` resolves, case-insensitive.
fn parse_yaml11_bool(text: &str) -> Option<bool> {
    if text.eq_ignore_ascii_case("true")
        || text.eq_ignore_ascii_case("yes")
        || text.eq_ignore_ascii_case("y")
        || text.eq_ignore_ascii_case("on")
    {
        Some(true)
    } else if text.eq_ignore_ascii_case("false")
        || text.eq_ignore_ascii_case("no")
        || text.eq_ignore_ascii_case("n")
        || text.eq_ignore_ascii_case("off")
    {
        Some(false)
    } else {
        None
    }
}

fn split_int_radix(unsigned: &str) -> (u32, &str) {
    if let Some(hex) = unsigned.strip_prefix("0x") {
        (16, hex)
    } else if let Some(oct) = unsigned.strip_prefix("0o") {
        (8, oct)
    } else if let Some(bin) = unsigned.strip_prefix("0b") {
        (2, bin)
    } else {
        (10, unsigned)
    }
}

fn is_int_digits(digits: &str, radix: u32) -> bool {
    let digit = |byte: u8| match radix {
        16 => byte.is_ascii_hexdigit(),
        8 => matches!(byte, b'0'..=b'7'),
        2 => matches!(byte, b'0' | b'1'),
        _ => byte.is_ascii_digit(),
    };
    !digits.is_empty()
        && digits
            .bytes()
            .all(|byte| digit(byte) || byte == b'_')
}

/// Whether a plain scalar resolves as a float under the core schema.
fn resolves_float(text: &str) -> bool {
    let unsigned = text
        .strip_prefix(['-', '+'])
        .unwrap_or(text);
    if matches!(unsigned, ".inf" | ".Inf" | ".INF" | ".nan" | ".NaN" | ".NAN") {
        return true;
    }
    unsigned
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_digit() || byte == b'.')
        && unsigned.contains(['.', 'e', 'E'])
        && unsigned
            .bytes()
            .all(|byte| {
                byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E' | b'+' | b'-' | b'_')
            })
}

/// A single-quoted scalar's text and how many bytes it spans in `text`,
/// which starts after the opening quote. The closing quote must be on the
/// same line.
pub(crate) fn parse_single_quoted(text: &str) -> PResult<'_, (Cow<'_, str>, usize)> {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut out: Option<String> = None;
    // Start of the plain run not yet copied into `out`.
    let mut plain_start = 0;
    while index < bytes.len() {
        if bytes[index] != b'\'' {
            index += 1;
            continue;
        }
        if bytes.get(index + 1) == Some(&b'\'') {
            let out = out.get_or_insert_with(String::new);
            out.push_str(&text[plain_start..index]);
            out.push('\'');
            index += 2;
            plain_start = index;
        } else {
            let value = match out {
                Some(mut owned) => {
                    owned.push_str(&text[plain_start..index]);
                    Cow::Owned(owned)
                }
                None => Cow::Borrowed(&text[..index]),
            };
            return Ok((value, index + 1));
        }
    }
    Err(Bail)
}

/// A double-quoted scalar's text and how many bytes it spans in `text`,
/// which starts after the opening quote. The closing quote must be on the
/// same line.
pub(crate) fn parse_double_quoted(text: &str) -> PResult<'_, (Cow<'_, str>, usize)> {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut out: Option<String> = None;
    // Start of the plain run not yet copied into `out`.
    let mut plain_start = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                return Ok((
                    match out {
                        Some(mut owned) => {
                            owned.push_str(&text[plain_start..index]);
                            Cow::Owned(owned)
                        }
                        None => Cow::Borrowed(&text[..index]),
                    },
                    index + 1,
                ));
            }
            b'\\' => {
                index = parse_escape(text, index, &mut out, &mut plain_start)?;
            }
            _ => index += 1,
        }
    }
    Err(Bail)
}

/// Handles the escape at `backslash` in `text`, appending to `out`; returns
/// the index past the escape.
fn parse_escape(
    text: &str,
    backslash: usize,
    out: &mut Option<String>,
    plain_start: &mut usize,
) -> Result<usize, Bail> {
    let out = out.get_or_insert_with(String::new);
    out.push_str(&text[*plain_start..backslash]);
    let bytes = text.as_bytes();
    let Some(&escape) = bytes.get(backslash + 1) else {
        return Err(Bail);
    };
    let (character, index) = resolve_escape(text, escape, backslash + 2)?;
    out.push(character);
    *plain_start = index;
    Ok(index)
}

/// The character an escape sequence stands for, and the index past it.
fn resolve_escape(text: &str, escape: u8, index: usize) -> PResult<'_, (char, usize)> {
    if let Some(character) = simple_escape(escape) {
        return Ok((character, index));
    }
    let width = match escape {
        b'x' => 2,
        b'u' => 4,
        b'U' => 8,
        _ => return Err(Bail),
    };
    let digits = text
        .as_bytes()
        .get(index..index + width)
        .ok_or(Bail)?;
    let code = std::str::from_utf8(digits)
        .ok()
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .ok_or(Bail)?;
    char::from_u32(code)
        .map(|character| (character, index + width))
        .ok_or(Bail)
}

/// The single-character escapes, `None` for the width-prefixed ones.
fn simple_escape(escape: u8) -> Option<char> {
    match escape {
        b'0' => Some('\0'),
        b'a' => Some('\x07'),
        b'b' => Some('\x08'),
        b't' => Some('\t'),
        b'n' => Some('\n'),
        b'v' => Some('\x0b'),
        b'f' => Some('\x0c'),
        b'r' => Some('\r'),
        b'e' => Some('\x1b'),
        b'"' => Some('"'),
        b'/' => Some('/'),
        b'\\' => Some('\\'),
        b'N' => Some('\u{85}'),
        b'_' => Some('\u{a0}'),
        b'L' => Some('\u{2028}'),
        b'P' => Some('\u{2029}'),
        _ => None,
    }
}

/// A quoted-scalar parser: the text after the opening quote, returning the
/// scalar and how many bytes it spans.
pub(crate) type QuotedParser<'a> = fn(&'a str) -> PResult<'a, (Cow<'a, str>, usize)>;

pub(crate) fn skip_flow_spaces(text: &str, cursor: &mut usize) {
    while text.as_bytes().get(*cursor) == Some(&b' ') {
        *cursor += 1;
    }
}

/// The nesting depth the recursive parsers allow before bailing to
/// `serde_saphyr`, whose own limits then apply. Without a cap, a deeply
/// nested value could exhaust the native stack before any budget runs.
pub(crate) const MAX_NESTING_DEPTH: usize = 100;

/// A flow collection value at `*cursor`, which must stay on one line.
pub(crate) fn parse_flow_value<'a>(
    text: &'a str,
    cursor: &mut usize,
    depth: usize,
) -> PResult<'a, Node<'a>> {
    if depth > MAX_NESTING_DEPTH {
        return Err(Bail);
    }
    skip_flow_spaces(text, cursor);
    let bytes = text.as_bytes();
    match *bytes.get(*cursor).ok_or(Bail)? {
        b'{' => parse_flow_map(text, cursor, depth),
        b'[' => parse_flow_seq(text, cursor, depth),
        b'\'' => parse_flow_quoted(text, cursor, parse_single_quoted),
        b'"' => parse_flow_quoted(text, cursor, parse_double_quoted),
        // A flow plain scalar cannot start with `-`.
        b'|' | b'>' | b'&' | b'*' | b'!' | b'%' | b'@' | b'`' | b'#' | b'-' => Err(Bail),
        _ => parse_flow_plain(text, cursor),
    }
}

fn parse_flow_map<'a>(text: &'a str, cursor: &mut usize, depth: usize) -> PResult<'a, Node<'a>> {
    *cursor += 1;
    let mut entries = Vec::new();
    let mut seen = rustc_hash::FxHashSet::default();
    loop {
        skip_flow_spaces(text, cursor);
        if text.as_bytes().get(*cursor) == Some(&b'}') {
            *cursor += 1;
            return Ok(Node::Map(entries));
        }
        let key = parse_flow_key(text, cursor)?;
        if !seen.insert(key_hash(&key)) {
            return Err(Bail);
        }
        skip_flow_spaces(text, cursor);
        if text.as_bytes().get(*cursor) != Some(&b':') {
            return Err(Bail);
        }
        *cursor += 1;
        let value = parse_flow_value(text, cursor, depth + 1)?;
        entries.push((key, value));
        if !flow_separator(text, cursor, b'}')? {
            continue;
        }
        *cursor += 1;
        return Ok(Node::Map(entries));
    }
}

fn parse_flow_seq<'a>(text: &'a str, cursor: &mut usize, depth: usize) -> PResult<'a, Node<'a>> {
    *cursor += 1;
    let mut items = Vec::new();
    loop {
        skip_flow_spaces(text, cursor);
        if text.as_bytes().get(*cursor) == Some(&b']') {
            *cursor += 1;
            return Ok(Node::Seq(items));
        }
        // An empty entry (`[, 2]`, `[: 2]`) or a `- ` pseudo-entry is
        // invalid flow YAML.
        if matches!(text.as_bytes().get(*cursor), Some(b',' | b':'))
            || (text.as_bytes().get(*cursor) == Some(&b'-')
                && text.as_bytes().get(*cursor + 1) == Some(&b' '))
        {
            return Err(Bail);
        }
        items.push(parse_flow_value(text, cursor, depth + 1)?);
        if !flow_separator(text, cursor, b']')? {
            continue;
        }
        *cursor += 1;
        return Ok(Node::Seq(items));
    }
}

/// After a flow entry: a `,` continues, the collection's own closing bracket
/// ends it. Any other bracket is malformed and bails to `serde_saphyr`.
fn flow_separator(text: &str, cursor: &mut usize, closer: u8) -> Result<bool, Bail> {
    skip_flow_spaces(text, cursor);
    match text.as_bytes().get(*cursor) {
        Some(b',') => {
            *cursor += 1;
            Ok(false)
        }
        Some(&byte) if byte == closer => Ok(true),
        _ => Err(Bail),
    }
}

fn parse_flow_quoted<'a>(
    text: &'a str,
    cursor: &mut usize,
    parse_quoted: QuotedParser<'a>,
) -> PResult<'a, Node<'a>> {
    *cursor += 1;
    let (value, consumed) = parse_quoted(&text[*cursor..])?;
    *cursor += consumed;
    Ok(Node::Str(value))
}

/// A plain scalar inside a flow collection: runs to `,`, `}`, `]`, a `:`
/// that ends a key, a comment, or the line's end. `[` and `{` cannot appear
/// in a flow plain scalar, so they bail.
fn parse_flow_plain<'a>(text: &'a str, cursor: &mut usize) -> PResult<'a, Node<'a>> {
    let bytes = text.as_bytes();
    let start = *cursor;
    while let Some(&byte) = bytes.get(*cursor) {
        // `[`, `{`, and tab cannot appear in a flow plain scalar.
        if matches!(byte, b'[' | b'{' | b'\t') {
            return Err(Bail);
        }
        if flow_plain_ends(bytes, *cursor, byte) {
            break;
        }
        *cursor += 1;
    }
    Ok(resolve_plain(text[start..*cursor].trim_end_matches(' ')))
}

/// Whether the flow plain scalar at `at` ends before this byte: a separator,
/// a `:` that ends a key, a comment, or the line's end.
fn flow_plain_ends(bytes: &[u8], at: usize, byte: u8) -> bool {
    let next = bytes.get(at + 1);
    matches!(byte, b',' | b'}' | b']' | b'\n')
        || (byte == b':' && matches!(next, Some(b' ' | b',' | b']' | b'}') | None))
        || (byte == b' ' && next == Some(&b'#'))
}

/// A flow mapping's key: plain up to `:`, or quoted. Keys obey the same
/// simple-key cap `serde_saphyr` enforces for block keys.
fn parse_flow_key<'a>(text: &'a str, cursor: &mut usize) -> PResult<'a, Cow<'a, str>> {
    skip_flow_spaces(text, cursor);
    let Some(&quote) = text.as_bytes().get(*cursor) else {
        return Err(Bail);
    };
    if quote == b'\'' || quote == b'"' {
        let parse = if quote == b'\'' { parse_single_quoted } else { parse_double_quoted };
        *cursor += 1;
        let (key, consumed) = parse(&text[*cursor..])?;
        *cursor += consumed;
        return check_key_cap(key);
    }
    if matches!(quote, b'{' | b'[' | b'&' | b'*' | b'!' | b'#' | b',' | b'}' | b']') {
        return Err(Bail);
    }
    scan_flow_plain_key(text, cursor)
}

/// The simple-key cap, shared with the block-key paths: a longer key bails
/// to `serde_saphyr` so its error is reported.
fn check_key_cap(key: Cow<'_, str>) -> PResult<'_, Cow<'_, str>> {
    if key.len() > crate::yaml_limits::YAML_SIMPLE_KEY_MAX_LOOKAHEAD {
        return Err(Bail);
    }
    Ok(key)
}

/// A plain flow key: runs to a `:` that ends a key (followed by a space or
/// a flow indicator), a separator, or the line's end. A `:` inside the key
/// does not end it, matching `serde_saphyr`.
fn scan_flow_plain_key<'a>(text: &'a str, cursor: &mut usize) -> PResult<'a, Cow<'a, str>> {
    let start = *cursor;
    let bytes = text.as_bytes();
    for (offset, &byte) in bytes[start..].iter().enumerate() {
        // Indicators that cannot appear in a plain flow key.
        if matches!(byte, b'[' | b'{' | b']' | b'|' | b'>' | b'-' | b'\t') {
            return Err(Bail);
        }
        if flow_key_ends_at(bytes, start + offset) {
            let key = text[start..start + offset].trim_end_matches(' ');
            if key.is_empty() {
                return Err(Bail);
            }
            *cursor = start + offset;
            return check_key_cap(Cow::Borrowed(key));
        }
    }
    Err(Bail)
}

/// Whether the plain flow key ends at `at`: a `:` that ends the key (followed
/// by a space or a flow indicator), a comment, a separator, or the line's end.
fn flow_key_ends_at(bytes: &[u8], at: usize) -> bool {
    let byte = bytes[at];
    let next = bytes.get(at + 1);
    (byte == b':' && matches!(next, Some(b' ' | b',' | b'}' | b']') | None))
        || (byte == b' ' && next == Some(&b'#'))
        || byte == b'\n'
        || matches!(byte, b',' | b'}')
}
