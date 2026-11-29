//! The values of a manifest's `env` map: text in which `${<package>}` stands
//! for the store path of a package.

use derive_more::{
    Display,
    Error,
};

const OPENING: &str = "${";
const CLOSING: char = '}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment<'template> {
    Text(&'template str),
    /// The name between `${` and `}`.
    Package(&'template str),
}

#[derive(Debug, Display, Error, Clone, Copy, PartialEq, Eq)]
#[display("a `${{` has no closing `}}`")]
pub struct UnterminatedPlaceholderError;

/// Splits `template` into its text and its placeholders, in order.
pub fn segments(template: &str) -> Result<Vec<Segment<'_>>, UnterminatedPlaceholderError> {
    let mut segments = Vec::new();
    let mut rest = template;
    while let Some((text, tail)) = rest.split_once(OPENING) {
        let (name, after) = tail.split_once(CLOSING).ok_or(UnterminatedPlaceholderError)?;
        segments.extend([Segment::Text(text), Segment::Package(name)]);
        rest = after;
    }
    segments.push(Segment::Text(rest));
    Ok(segments)
}

#[cfg(test)]
mod tests;
