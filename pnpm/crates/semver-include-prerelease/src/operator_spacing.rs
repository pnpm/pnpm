//! Comparator tokenizing for range parsers that split a comparator set on
//! whitespace.

/// Removes the whitespace an operator may carry before its version, so
/// `>= 1.2` stays one comparator instead of splitting into two tokens.
#[must_use]
pub fn glue_operators_to_versions(alternative: &str) -> String {
    let mut glued = String::with_capacity(alternative.len());
    let mut chars = alternative.chars().peekable();
    while let Some(char) = chars.next() {
        glued.push(char);
        if matches!(char, '<' | '>' | '=' | '~' | '^') {
            while chars.peek().is_some_and(char::is_ascii_whitespace) {
                chars.next();
            }
        }
    }
    glued
}
