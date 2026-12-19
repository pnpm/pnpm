//! Comparator tokenizing for range parsers that read one `||` alternative
//! as a whitespace-separated comparator set.

use crate::semver_range::is_semver_whitespace;

/// The tokens of one `||` alternative, split on every character npm treats
/// as whitespace. An operator keeps the version that follows it, so
/// `>= 1.2` is one token, not two.
#[must_use]
pub fn split_comparators(alternative: &str) -> Vec<String> {
    glue_operators_to_versions(alternative)
        .split(is_semver_whitespace)
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect()
}

fn glue_operators_to_versions(alternative: &str) -> String {
    let mut glued = String::with_capacity(alternative.len());
    let mut chars = alternative.chars().peekable();
    while let Some(char) = chars.next() {
        glued.push(char);
        if matches!(char, '<' | '>' | '=' | '~' | '^') {
            while chars
                .peek()
                .copied()
                .is_some_and(is_semver_whitespace)
            {
                chars.next();
            }
        }
    }
    glued
}
