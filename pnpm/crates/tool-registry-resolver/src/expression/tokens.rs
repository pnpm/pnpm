//! Splitting an expression into tokens.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Token {
    Word(String),
    Text(String),
    OpenParen,
    CloseParen,
    OpenBracket,
    CloseBracket,
    Comma,
    Equal,
    NotEqual,
    And,
    Or,
    Not,
    Assign,
    Semicolon,
    OpenBrace,
    CloseBrace,
    /// `#`, the item a test inside `any` is applied to.
    Item,
}

/// `None` when `expression` holds a character or an unfinished string that
/// no supported form has.
pub(super) fn tokenize(expression: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut rest = expression.trim_start();
    while !rest.is_empty() {
        let (token, length) = next_token(rest)?;
        tokens.push(token);
        rest = rest[length..].trim_start();
    }
    Some(tokens)
}

fn next_token(rest: &str) -> Option<(Token, usize)> {
    let symbols = [
        ("==", Token::Equal),
        ("!=", Token::NotEqual),
        ("&&", Token::And),
        ("||", Token::Or),
        ("!", Token::Not),
        ("(", Token::OpenParen),
        (")", Token::CloseParen),
        ("[", Token::OpenBracket),
        ("]", Token::CloseBracket),
        (",", Token::Comma),
        ("=", Token::Assign),
        (";", Token::Semicolon),
        ("{", Token::OpenBrace),
        ("}", Token::CloseBrace),
        ("#", Token::Item),
    ];
    if let Some((symbol, token)) = symbols
        .into_iter()
        .find(|(symbol, _)| rest.starts_with(symbol))
    {
        return Some((token, symbol.len()));
    }
    if rest.starts_with('"') {
        return text_token(rest);
    }
    let length = rest
        .find(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .unwrap_or(rest.len());
    (length > 0).then(|| (Token::Word(rest[..length].to_string()), length))
}

/// A double-quoted string. A backslash escapes a quote or a backslash, and
/// no other escape is read.
fn text_token(rest: &str) -> Option<(Token, usize)> {
    let mut text = String::new();
    let mut characters = rest.char_indices().skip(1);
    while let Some((index, character)) = characters.next() {
        match character {
            '"' => return Some((Token::Text(text), index + 1)),
            '\\' => match characters.next()?.1 {
                escaped @ ('"' | '\\') => text.push(escaped),
                _ => return None,
            },
            other => text.push(other),
        }
    }
    None
}
