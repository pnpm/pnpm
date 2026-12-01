//! Splitting a template action into tokens.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Token {
    /// A function name.
    Word(String),
    /// A field, without its leading dot: `Version`, `Vars.channel`.
    Field(String),
    Text(String),
    Pipe,
    OpenParen,
    CloseParen,
}

/// `None` when `action` holds a character or an unfinished string that no
/// supported action has.
pub(super) fn tokenize(action: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut rest = action.trim_start();
    while !rest.is_empty() {
        let (token, length) = next_token(rest)?;
        tokens.push(token);
        rest = rest[length..].trim_start();
    }
    Some(tokens)
}

fn next_token(rest: &str) -> Option<(Token, usize)> {
    let symbols = [("|", Token::Pipe), ("(", Token::OpenParen), (")", Token::CloseParen)];
    if let Some((symbol, token)) = symbols
        .into_iter()
        .find(|(symbol, _)| rest.starts_with(symbol))
    {
        return Some((token, symbol.len()));
    }
    if let Some(text) = rest.strip_prefix('"') {
        let length = text.find('"')?;
        return Some((Token::Text(text[..length].to_string()), length + 2));
    }
    let is_field = rest.starts_with('.');
    let name = if is_field { &rest[1..] } else { rest };
    let length = name
        .find(|character: char| {
            !character.is_ascii_alphanumeric()
                && character != '_'
                && !(is_field && character == '.')
        })
        .unwrap_or(name.len());
    if length == 0 {
        return None;
    }
    let name = name[..length].to_string();
    Some(if is_field { (Token::Field(name), length + 1) } else { (Token::Word(name), length) })
}
