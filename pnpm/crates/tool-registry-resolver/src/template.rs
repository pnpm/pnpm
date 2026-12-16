//! The templates of the tool registry's `asset`, `url`, `path`, and file
//! `src` fields.
//!
//! The registry writes them as Go templates. This module renders the actions
//! the registry uses and reports any other as
//! [`TemplateError::Unsupported`]. It never renders a guess.

use std::collections::BTreeMap;

use derive_more::{
    Display,
    Error,
};

use crate::go_version::GoVersion;
use tokens::{
    Token,
    tokenize,
};

mod tokens;

/// Why a template has no rendering.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum TemplateError {
    /// The template uses an action, a function, or a field this module does
    /// not render.
    #[display("unsupported template: {_0}")]
    Unsupported(#[error(not(source))] String),
}

/// The values a template reads, by field name without the leading dot.
pub type Fields<'a> = BTreeMap<&'a str, String>;

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Text(String),
    Version(GoVersion),
}

/// Render `template` with `fields`.
pub fn render(template: &str, fields: &Fields<'_>) -> Result<String, TemplateError> {
    let unsupported = || TemplateError::Unsupported(template.to_string());
    let mut output = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let end = rest[start..].find("}}").ok_or_else(unsupported)? + start;
        let (literal, action) = (&rest[..start], &rest[start + 2..end]);
        rest = &rest[end + 2..];
        // `{{- ` takes the whitespace before the action with it, and ` -}}`
        // the whitespace after.
        let leading = action
            .strip_prefix('-')
            .filter(|rest| rest.starts_with(char::is_whitespace));
        output.push_str(if leading.is_some() { literal.trim_end() } else { literal });
        let action = leading.unwrap_or(action);
        let trailing = action
            .strip_suffix('-')
            .filter(|rest| rest.ends_with(char::is_whitespace));
        if trailing.is_some() {
            rest = rest.trim_start();
        }
        let action = trailing.unwrap_or(action).trim();
        output.push_str(&render_action(action, fields).ok_or_else(unsupported)?);
    }
    output.push_str(rest);
    Ok(output)
}

fn render_action(action: &str, fields: &Fields<'_>) -> Option<String> {
    let tokens = tokenize(action)?;
    let mut parser = Parser { tokens: &tokens, position: 0, fields };
    let value = parser.pipeline()?;
    if parser.position != tokens.len() {
        return None;
    }
    match value {
        Value::Text(text) => Some(text),
        Value::Version(_) => None,
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    position: usize,
    fields: &'a Fields<'a>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    fn take(&mut self, token: &Token) -> bool {
        let found = self.peek() == Some(token);
        if found {
            self.position += 1;
        }
        found
    }

    /// `a | f x` passes the value of `a` to `f` as its last argument.
    fn pipeline(&mut self) -> Option<Value> {
        let mut value = self.first_command()?;
        while self.take(&Token::Pipe) {
            value = self.piped_command(value)?;
        }
        Some(value)
    }

    fn first_command(&mut self) -> Option<Value> {
        let Some(function) = self.function_name() else {
            return self.term();
        };
        let arguments = self.arguments()?;
        call(&function, arguments)
    }

    fn piped_command(&mut self, piped: Value) -> Option<Value> {
        let function = self.function_name()?;
        let mut arguments = self.arguments()?;
        arguments.push(piped);
        call(&function, arguments)
    }

    fn function_name(&mut self) -> Option<String> {
        let Some(Token::Word(function)) = self.peek().cloned() else {
            return None;
        };
        self.position += 1;
        Some(function)
    }

    fn arguments(&mut self) -> Option<Vec<Value>> {
        let mut arguments = Vec::new();
        while !matches!(self.peek(), None | Some(Token::Pipe | Token::CloseParen)) {
            arguments.push(self.term()?);
        }
        Some(arguments)
    }

    fn term(&mut self) -> Option<Value> {
        let token = self.peek().cloned()?;
        self.position += 1;
        match token {
            Token::Text(text) => Some(Value::Text(text)),
            Token::Field(name) => self.fields
                .get(name.as_str())
                .cloned()
                .map(Value::Text),
            Token::OpenParen => {
                let value = self.pipeline()?;
                if !self.take(&Token::CloseParen) {
                    return None;
                }
                self.member(value)
            }
            Token::Word(_) | Token::Pipe | Token::CloseParen => None,
        }
    }

    /// `(semver .Version).Major` reads the major, minor, or patch number of
    /// the version in the parentheses.
    fn member(&mut self, value: Value) -> Option<Value> {
        let Some(Token::Field(name)) = self.peek().cloned() else {
            return Some(value);
        };
        self.position += 1;
        let Value::Version(version) = value else {
            return None;
        };
        let index = ["Major", "Minor", "Patch"]
            .iter()
            .position(|member| *member == name)?;
        Some(Value::Text(version.segment(index).to_string()))
    }
}

fn call(function: &str, arguments: Vec<Value>) -> Option<Value> {
    let texts = arguments
        .into_iter()
        .map(|argument| match argument {
            Value::Text(text) => Some(text),
            Value::Version(_) => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let texts: Vec<&str> = texts
        .iter()
        .map(String::as_str)
        .collect();
    match (function, texts.as_slice()) {
        ("trimV", [text]) => Some(Value::Text(
            text.strip_prefix('v')
                .unwrap_or(text)
                .to_string(),
        )),
        ("trimPrefix", [prefix, text]) => Some(Value::Text(
            text.strip_prefix(prefix)
                .unwrap_or(text)
                .to_string(),
        )),
        ("trimSuffix", [suffix, text]) => Some(Value::Text(
            text.strip_suffix(suffix)
                .unwrap_or(text)
                .to_string(),
        )),
        ("replace", [old, new, text]) => Some(Value::Text(text.replace(old, new))),
        ("title", [text]) => Some(Value::Text(title(text))),
        ("semver", [text]) => GoVersion::parse(text).map(Value::Version),
        _ => None,
    }
}

fn title(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first
            .to_uppercase()
            .chain(characters)
            .collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests;
