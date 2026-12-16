use node_semver::{
    Identifier,
    Version,
};

/// Parse `raw` as node-semver's strict `semver.valid` does: surrounding
/// whitespace and one leading `v` are dropped, and the version before any
/// `+build` must already be in normal form. [`Version::parse`] alone also
/// accepts loose input such as `1.2.3foo` or `01.2.3` and normalizes it into
/// a different version. Build metadata is exempt because its numeric
/// identifiers may keep leading zeros, which [`Version`] drops when it
/// prints them. Returns the version text as given, without the `v`, and the
/// parsed version.
#[must_use]
pub fn parse_exact_version(raw: &str) -> Option<(&str, Version)> {
    let trimmed = raw.trim();
    let text = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let core = text
        .split_once('+')
        .map(|(core, _build)| core)
        .unwrap_or(text);
    let version = Version::parse(text).ok()?;
    // A numeric prerelease identifier too large for `u64` is kept as text, so
    // printing it back does not drop its leading zero.
    let overflowed_leading_zero = version.pre_release
        .iter()
        .any(|id| {
            matches!(id, Identifier::AlphaNumeric(id)
            if id.len() > 1 && id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit()))
        });
    if overflowed_leading_zero {
        return None;
    }
    let printed_core = Version { build: Vec::new(), ..version.clone() }.to_string();
    (printed_core == core).then_some((text, version))
}

#[cfg(test)]
mod tests;
