//! The expressions of the tool registry's `version_constraint` and
//! `version_filter` fields.
//!
//! The registry writes them in [expr](https://expr-lang.org/). This module
//! reads the forms the registry uses and reports any other as
//! [`ExpressionError::Unsupported`]. It never guesses a result.

use derive_more::{
    Display,
    Error,
};

use crate::go_version::{
    Constraint,
    GoVersion,
};
use tokens::{
    Token,
    tokenize,
};

mod tokens;

/// Why an expression has no result.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum ExpressionError {
    /// The expression uses a form this module does not read.
    #[display("unsupported expression: {_0}")]
    Unsupported(#[error(not(source))] String),
}

/// The version an expression is evaluated for.
#[derive(Debug, Clone, Copy)]
pub struct VersionContext<'a> {
    /// The release tag, as `Version`.
    pub version: &'a str,
    /// The tag without the entry's `version_prefix`, as `SemVer`.
    pub semver: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Bool(bool),
    Text(String),
    List(Vec<String>),
}

/// Evaluate `expression` to a boolean for `context`.
pub fn evaluate(expression: &str, context: VersionContext<'_>) -> Result<bool, ExpressionError> {
    let tokens = tokenize(expression).ok_or_else(|| unsupported(expression.to_string()))?;
    let mut parser = Parser {
        tokens: &tokens,
        position: 0,
        context,
        source: expression,
        variables: Vec::new(),
        item: None,
    };
    parser.bindings()?;
    let value = parser.disjunction()?;
    if parser.position != tokens.len() {
        return Err(unsupported(expression.to_string()));
    }
    match value {
        Value::Bool(result) => Ok(result),
        Value::Text(_) | Value::List(_) => Err(unsupported(expression.to_string())),
    }
}

fn unsupported(expression: String) -> ExpressionError {
    ExpressionError::Unsupported(expression)
}

struct Parser<'a> {
    tokens: &'a [Token],
    position: usize,
    context: VersionContext<'a>,
    source: &'a str,
    /// What `let` named before the expression.
    variables: Vec<(String, Value)>,
    /// What `#` stands for inside `any`.
    item: Option<String>,
}

impl Parser<'_> {
    fn fail<Output>(&self) -> Result<Output, ExpressionError> {
        Err(unsupported(self.source.to_string()))
    }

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

    fn take_word(&mut self, words: &[&str]) -> bool {
        let found =
            matches!(self.peek(), Some(Token::Word(word)) if words.contains(&word.as_str()));
        if found {
            self.position += 1;
        }
        found
    }

    fn expect(&mut self, token: &Token) -> Result<(), ExpressionError> {
        if self.take(token) { Ok(()) } else { self.fail() }
    }

    fn bool(&self, value: &Value) -> Result<bool, ExpressionError> {
        match value {
            Value::Bool(result) => Ok(*result),
            Value::Text(_) | Value::List(_) => self.fail(),
        }
    }

    fn text(&self, value: Value) -> Result<String, ExpressionError> {
        match value {
            Value::Text(text) => Ok(text),
            Value::Bool(_) | Value::List(_) => self.fail(),
        }
    }

    /// `let <name> = <value>;`, any number of times before the expression.
    fn bindings(&mut self) -> Result<(), ExpressionError> {
        while self.take_word(&["let"]) {
            let Some(Token::Word(name)) = self.peek().cloned() else {
                return self.fail();
            };
            self.position += 1;
            self.expect(&Token::Assign)?;
            let value = self.disjunction()?;
            self.expect(&Token::Semicolon)?;
            self.variables.push((name, value));
        }
        Ok(())
    }

    /// `any(<list>, {<test of #>})`: whether the test holds for an item of
    /// the list. The test of an empty list is read once to find its end.
    fn any(&mut self) -> Result<Value, ExpressionError> {
        self.expect(&Token::OpenParen)?;
        let Value::List(items) = self.disjunction()? else {
            return self.fail();
        };
        self.expect(&Token::Comma)?;
        self.expect(&Token::OpenBrace)?;
        let start = self.position;
        let probes = if items.is_empty() { vec![String::new()] } else { items.clone() };
        let enclosing = self.item.take();
        let mut holds = false;
        for item in probes {
            self.position = start;
            self.item = Some(item);
            let value = self.disjunction()?;
            holds |= self.bool(&value)?;
        }
        self.item = enclosing;
        self.expect(&Token::CloseBrace)?;
        self.expect(&Token::CloseParen)?;
        Ok(Value::Bool(holds && !items.is_empty()))
    }

    fn disjunction(&mut self) -> Result<Value, ExpressionError> {
        let mut value = self.conjunction()?;
        while self.take(&Token::Or) || self.take_word(&["or"]) {
            let right = self.conjunction()?;
            value = Value::Bool(self.bool(&value)? | self.bool(&right)?);
        }
        Ok(value)
    }

    fn conjunction(&mut self) -> Result<Value, ExpressionError> {
        let mut value = self.negation()?;
        while self.take(&Token::And) || self.take_word(&["and"]) {
            let right = self.negation()?;
            value = Value::Bool(self.bool(&value)? & self.bool(&right)?);
        }
        Ok(value)
    }

    fn negation(&mut self) -> Result<Value, ExpressionError> {
        if self.take(&Token::Not) || self.take_word(&["not"]) {
            let value = self.negation()?;
            return Ok(Value::Bool(!self.bool(&value)?));
        }
        self.comparison()
    }

    fn comparison(&mut self) -> Result<Value, ExpressionError> {
        let left = self.operand()?;
        if self.take(&Token::Equal) {
            let right = self.operand()?;
            return Ok(Value::Bool(self.text(left)? == self.text(right)?));
        }
        if self.take(&Token::NotEqual) {
            let right = self.operand()?;
            return Ok(Value::Bool(self.text(left)? != self.text(right)?));
        }
        let Some(Token::Word(word)) = self.peek().cloned() else {
            return Ok(left);
        };
        if !matches!(word.as_str(), "in" | "startsWith" | "endsWith" | "contains" | "matches") {
            return Ok(left);
        }
        self.position += 1;
        let right = self.operand()?;
        self.text_test(&word, left, right)
    }

    fn text_test(&self, word: &str, left: Value, right: Value) -> Result<Value, ExpressionError> {
        let left = self.text(left)?;
        if word == "in" {
            let Value::List(items) = right else {
                return self.fail();
            };
            return Ok(Value::Bool(items.contains(&left)));
        }
        let right = self.text(right)?;
        let result = match word {
            "startsWith" => left.starts_with(&right),
            "endsWith" => left.ends_with(&right),
            "contains" => left.contains(&right),
            _ => regex::Regex::new(&right).or_else(|_| self.fail())?.is_match(&left),
        };
        Ok(Value::Bool(result))
    }

    fn operand(&mut self) -> Result<Value, ExpressionError> {
        let Some(token) = self.peek().cloned() else {
            return self.fail();
        };
        self.position += 1;
        match token {
            Token::Text(text) => Ok(Value::Text(text)),
            Token::OpenParen => {
                let value = self.disjunction()?;
                self.expect(&Token::CloseParen)?;
                Ok(value)
            }
            Token::OpenBracket => self.list(),
            Token::Word(word) => self.word(&word),
            Token::Item => match self.item.clone() {
                Some(item) => Ok(Value::Text(item)),
                None => self.fail(),
            },
            _ => self.fail(),
        }
    }

    fn list(&mut self) -> Result<Value, ExpressionError> {
        let mut items = Vec::new();
        while !self.take(&Token::CloseBracket) {
            let Some(Token::Text(text)) = self.peek().cloned() else {
                return self.fail();
            };
            self.position += 1;
            items.push(text);
            if !self.take(&Token::Comma) && self.peek() != Some(&Token::CloseBracket) {
                return self.fail();
            }
        }
        Ok(Value::List(items))
    }

    fn word(&mut self, word: &str) -> Result<Value, ExpressionError> {
        match word {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            "Version" => Ok(Value::Text(self.context.version.to_string())),
            "SemVer" => Ok(Value::Text(self.context.semver.to_string())),
            "semver" | "semverWithVersion" | "trimPrefix" => self.call(word),
            "any" => self.any(),
            _ => {
                let variable = self.variables
                    .iter()
                    .find(|(name, _)| name == word);
                match variable {
                    Some((_, value)) => Ok(value.clone()),
                    None => self.fail(),
                }
            }
        }
    }

    fn call(&mut self, function: &str) -> Result<Value, ExpressionError> {
        self.expect(&Token::OpenParen)?;
        let first = self.disjunction()?;
        let first = self.text(first)?;
        if function == "semver" {
            self.expect(&Token::CloseParen)?;
            return self.version_check(&first, self.context.semver);
        }
        self.expect(&Token::Comma)?;
        let second = self.disjunction()?;
        let second = self.text(second)?;
        self.expect(&Token::CloseParen)?;
        if function == "semverWithVersion" {
            return self.version_check(&first, &second);
        }
        let trimmed = first.strip_prefix(second.as_str()).unwrap_or(&first);
        Ok(Value::Text(trimmed.to_string()))
    }

    /// A version the registry's comparison cannot read satisfies nothing.
    /// The constraint is read first, so that one pnpm cannot read fails
    /// whatever the version is.
    fn version_check(&self, constraint: &str, version: &str) -> Result<Value, ExpressionError> {
        let Ok(constraint) = Constraint::parse(constraint) else {
            return self.fail();
        };
        let version = GoVersion::parse(version);
        Ok(Value::Bool(version.is_some_and(|version| constraint.admits(&version))))
    }
}

#[cfg(test)]
mod tests;
