//! Token rewrites that line `node_semver` up with npm before a subset check
//! parses a comparator.

/// Removes the whitespace an operator may carry before its version, so
/// `>= 1.2` stays one comparator instead of splitting into two tokens.
pub(super) fn glue_operators_to_versions(alternative: &str) -> String {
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

/// npm reads a `<` bound whose version omits a component as excluding
/// every prerelease of the version it stops at: `<18` is `<18.0.0-0`.
/// `node_semver` reads it as `<18.0.0`, which admits `18.0.0-rc.1` once
/// the eligibility rule is dropped, so `<` is rewritten before it sees
/// it. Returns `None` for every other token, `<=` included: its X-Range
/// expansion is one `node_semver` already agrees on.
pub(super) fn npm_upper_bound(token: &str) -> Option<String> {
    let version = token.strip_prefix('<')?;
    if version.starts_with('=') || version.contains(['-', '+']) {
        return None;
    }
    let mut components = version.trim_start_matches('v').split('.');
    let major: u64 = components.next()?.parse().ok()?;
    let minor = parse_optional_component(components.next())?;
    let patch = parse_optional_component(components.next())?;
    if components.next().is_some() {
        return None;
    }
    match (minor, patch) {
        (Some(_), Some(_)) => None,
        (None, _) => Some(format!("<{major}.0.0-0")),
        (Some(minor), None) => Some(format!("<{major}.{minor}.0-0")),
    }
}

#[expect(
    clippy::option_option,
    reason = "outer `None` rejects the token, inner `None` is a wildcard or absent component"
)]
fn parse_optional_component(part: Option<&str>) -> Option<Option<u64>> {
    match part {
        None | Some("x" | "X" | "*") => Some(None),
        Some(digits) => digits.parse::<u64>().ok().map(Some),
    }
}
