//! Parser for the property-path mini-language of `pnpm config` and `pnpm pkg`.
//!
//! Parses paths for config and package manifest commands and resolves values by path.
//!
//! Grammar:
//! `foo.bar.baz`, `.foo.bar`, `foo.bar["baz"]`, `foo['bar'].baz`,
//! `["foo"].bar`, `foo[123]`, `foo.@scope/bar`, `foo.bar:baz`.

use derive_more::{
    Display,
    Error,
};
use serde_json::Value;

/// One parsed property-path segment. A numeric literal keeps its numeric
/// identity (it is the only form that may index into an array).
#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    Key(String),
    Index(f64),
}

/// The first property name that a write through a JavaScript object must reject.
#[must_use]
pub fn unsafe_key(segments: &[Segment]) -> Option<&str> {
    segments
        .iter()
        .find_map(|segment| match segment {
            Segment::Key(key)
                if matches!(key.as_str(), "__proto__" | "constructor" | "prototype") =>
            {
                Some(key.as_str())
            }
            _ => None,
        })
}

/// Error raised while parsing a property path. The error codes are part
/// of the public contract.
#[derive(Debug, Display, Error, PartialEq)]
#[non_exhaustive]
pub enum ParsePropertyPathError {
    #[display("Unexpected token {token:?} in property path")]
    UnexpectedToken { token: String },

    #[display("Unexpected identifier {token} in property path")]
    UnexpectedIdentifier { token: String },

    #[display("Unexpected literal {token:?} in property path")]
    UnexpectedLiteral { token: String },

    #[display("The property path does not end properly")]
    UnexpectedEndOfInput,

    #[display("Numeric suffix {suffix:?} is not supported")]
    UnsupportedNumericSuffix { suffix: String },

    #[display("pnpm's string literal doesn't support {sequence:?}")]
    UnsupportedEscapeSequence { sequence: String },

    #[display("Input ends without closing quote ({quote})")]
    IncompleteStringLiteral { quote: char },
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Dot,
    OpenBracket,
    CloseBracket,
    Identifier(String),
    NumericLiteral(f64),
    StringLiteral(String),
    Whitespace,
    Unexpected(String),
}

/// Tokenize `source`, returning the token stream or the first parse error.
fn tokenize(source: &str) -> Result<Vec<Token>, ParsePropertyPathError> {
    let mut tokens = Vec::new();
    let mut rest = source;
    while !rest.is_empty() {
        let (token, remaining) = parse_token(rest)?;
        tokens.push(token);
        rest = remaining;
    }
    Ok(tokens)
}

fn parse_token(source: &str) -> Result<(Token, &str), ParsePropertyPathError> {
    if let Some(result) = parse_exact(source) {
        return Ok(result);
    }
    if let Some(result) = parse_identifier(source) {
        return Ok(result);
    }
    if let Some(result) = parse_numeric_literal(source)? {
        return Ok(result);
    }
    if let Some(result) = parse_string_literal(source)? {
        return Ok(result);
    }
    if let Some(result) = parse_whitespace(source) {
        return Ok(result);
    }
    // Unexpected: a single (char-boundary-safe) unit.
    let mut indices = source.char_indices();
    indices.next();
    let split = indices
        .next()
        .map(|(i, _)| i)
        .unwrap_or(source.len());
    let (head, tail) = source.split_at(split);
    Ok((Token::Unexpected(head.to_string()), tail))
}

fn parse_exact(source: &str) -> Option<(Token, &str)> {
    for (prefix, token) in
        [('.', Token::Dot), ('[', Token::OpenBracket), (']', Token::CloseBracket)]
    {
        if let Some(rest) = source.strip_prefix(prefix) {
            return Some((token, rest));
        }
    }
    None
}

fn parse_identifier(source: &str) -> Option<(Token, &str)> {
    let mut chars = source.char_indices();
    let (_, first) = chars.next()?;
    if !(first.is_ascii_alphabetic() || matches!(first, '_' | '@')) {
        return None;
    }
    let mut end = first.len_utf8();
    for (i, c) in chars {
        // The punctuation of package names (`@scope/foo-bar`) and script names
        // (`build:prod`), which `npm pkg` reads without brackets.
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '@' | '/' | ':') {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    let (content, rest) = source.split_at(end);
    Some((Token::Identifier(content.to_string()), rest))
}

fn parse_numeric_literal(source: &str) -> Result<Option<(Token, &str)>, ParsePropertyPathError> {
    let mut chars = source.char_indices();
    let Some((_, first)) = chars.next() else {
        return Ok(None);
    };
    if !first.is_ascii_digit() {
        return Ok(None);
    }
    let mut end = 1;
    for (i, c) in chars {
        if c.is_ascii_digit() || c == '.' {
            end = i + c.len_utf8();
        } else if c.is_ascii_alphabetic() {
            // Forbid `0x1A`, `1e20`, `123n`, ...
            return Err(ParsePropertyPathError::UnsupportedNumericSuffix { suffix: c.to_string() });
        } else {
            break;
        }
    }
    let (number_string, rest) = source.split_at(end);
    let number: f64 = number_string.parse().unwrap_or(f64::NAN);
    Ok(Some((Token::NumericLiteral(number), rest)))
}

fn parse_string_literal(source: &str) -> Result<Option<(Token, &str)>, ParsePropertyPathError> {
    let quote = match source.chars().next() {
        Some('"') => '"',
        Some('\'') => '\'',
        _ => return Ok(None),
    };
    let mut content = String::new();
    let mut escaped = false;
    let mut chars = source.char_indices();
    chars.next(); // consume opening quote
    for (index, char) in chars {
        if escaped {
            escaped = false;
            content.push(unescape(char)?);
        } else if char == quote {
            return Ok(Some((Token::StringLiteral(content), &source[index + char.len_utf8()..])));
        } else if char == '\\' {
            escaped = true;
        } else {
            content.push(char);
        }
    }
    Err(ParsePropertyPathError::IncompleteStringLiteral { quote })
}

/// The character a backslash escape stands for.
fn unescape(char: char) -> Result<char, ParsePropertyPathError> {
    match char {
        '\\' => Ok('\\'),
        '\'' => Ok('\''),
        '"' => Ok('"'),
        'b' => Ok('\u{08}'),
        'n' => Ok('\n'),
        'r' => Ok('\r'),
        't' => Ok('\t'),
        other => {
            Err(ParsePropertyPathError::UnsupportedEscapeSequence { sequence: other.to_string() })
        }
    }
}

fn parse_whitespace(source: &str) -> Option<(Token, &str)> {
    let trimmed = source.trim_start();
    if trimmed.len() == source.len() { None } else { Some((Token::Whitespace, trimmed)) }
}

/// The parser's one-slot shift stack: what has been read but not yet
/// reduced into a segment.
enum Stack {
    Dot,
    OpenBracket,
    Bracketed(Token),
}

/// Parse a property path string into its segments.
///
/// A shift/reduce loop over a leading or inter-segment `.`, bracketed
/// string/number literals, and bare identifiers.
pub fn parse_property_path(property_path: &str) -> Result<Vec<Segment>, ParsePropertyPathError> {
    let mut stack: Option<Stack> = None;
    let mut segments = Vec::new();

    let tokens = tokenize(property_path)?;
    reject_unquoted_key_with_space(&tokens)?;
    for token in tokens {
        stack = shift(token, stack, &mut segments)?;
    }

    if stack.is_some() {
        return Err(ParsePropertyPathError::UnexpectedEndOfInput);
    }
    Ok(segments)
}

/// Without this, `foo bar` would address the same value as `foo.bar`.
fn reject_unquoted_key_with_space(tokens: &[Token]) -> Result<(), ParsePropertyPathError> {
    for window in tokens.windows(3) {
        if let [Token::Identifier(_), Token::Whitespace, Token::Identifier(token)] = window {
            return Err(ParsePropertyPathError::UnexpectedIdentifier { token: token.clone() });
        }
    }
    Ok(())
}

/// Shift one token onto the parser stack, reducing a completed segment onto
/// `segments`, and return the stack state that follows it.
fn shift(
    token: Token,
    stack: Option<Stack>,
    segments: &mut Vec<Segment>,
) -> Result<Option<Stack>, ParsePropertyPathError> {
    match token {
        Token::Dot if stack.is_none() => Ok(Some(Stack::Dot)),
        Token::OpenBracket if stack.is_none() => Ok(Some(Stack::OpenBracket)),
        Token::CloseBracket => {
            let Some(Stack::Bracketed(literal)) = stack else {
                return Err(unexpected(&Token::CloseBracket));
            };
            segments.push(literal_to_segment(literal));
            Ok(None)
        }
        Token::Identifier(content) => {
            if !matches!(stack, None | Some(Stack::Dot)) {
                return Err(ParsePropertyPathError::UnexpectedIdentifier { token: content });
            }
            segments.push(Segment::Key(content));
            Ok(None)
        }
        Token::NumericLiteral(_) | Token::StringLiteral(_) => {
            if !matches!(stack, Some(Stack::OpenBracket)) {
                return Err(unexpected_literal(&token));
            }
            Ok(Some(Stack::Bracketed(token)))
        }
        Token::Whitespace => Ok(stack),
        Token::Unexpected(content) => {
            Err(ParsePropertyPathError::UnexpectedToken { token: content })
        }
        Token::Dot | Token::OpenBracket => Err(unexpected(&token)),
    }
}

fn literal_to_segment(token: Token) -> Segment {
    match token {
        Token::NumericLiteral(n) => Segment::Index(n),
        Token::StringLiteral(s) => Segment::Key(s),
        _ => unreachable!("only literal tokens are pushed onto the bracket stack"),
    }
}

fn unexpected(token: &Token) -> ParsePropertyPathError {
    ParsePropertyPathError::UnexpectedToken { token: token_content(token) }
}

fn unexpected_literal(token: &Token) -> ParsePropertyPathError {
    ParsePropertyPathError::UnexpectedLiteral { token: token_content(token) }
}

fn token_content(token: &Token) -> String {
    match token {
        Token::Dot => ".".to_string(),
        Token::OpenBracket => "[".to_string(),
        Token::CloseBracket => "]".to_string(),
        Token::Identifier(s) | Token::StringLiteral(s) | Token::Unexpected(s) => s.clone(),
        Token::NumericLiteral(n) => number_to_property_key(*n),
        Token::Whitespace => " ".to_string(),
    }
}

/// Walk `value` along `property_path`, returning the value found there, or
/// `None` if any step meets a non-object/array, a missing key, or a
/// non-numeric segment indexing an array.
#[must_use]
pub fn get_object_value_by_property_path<'a>(
    value: &'a Value,
    property_path: &[Segment],
) -> Option<&'a Value> {
    let mut current = value;
    for segment in property_path {
        match current {
            Value::Object(map) => {
                let key = match segment {
                    Segment::Key(key) => key.clone(),
                    Segment::Index(n) => number_to_property_key(*n),
                };
                current = map.get(&key)?;
            }
            Value::Array(items) => {
                // On an array, a non-numeric segment yields `undefined`
                // (`typeof name !== 'number'`).
                let Segment::Index(n) = segment else {
                    return None;
                };
                let index = array_index(*n)?;
                current = items.get(index)?;
            }
            _ => return None,
        }
    }
    Some(current)
}

/// The property key JavaScript's `String(number)` gives a numeric segment,
/// such as `1e+21` for `1000000000000000000000`.
#[must_use]
pub fn number_to_property_key(value: f64) -> String {
    ryu_js::Buffer::new().format(value).to_owned()
}

/// Convert a numeric segment to a valid array index, or `None` when it is not
/// a non-negative integer (`Object.hasOwn(array, name)` is false otherwise).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the guard admits only non-negative whole numbers, and one that saturates is past any array's end"
)]
fn array_index(value: f64) -> Option<usize> {
    if value.fract() != 0.0 || value.is_sign_negative() || !value.is_finite() {
        return None;
    }
    Some(value as usize)
}

#[cfg(test)]
mod tests;
