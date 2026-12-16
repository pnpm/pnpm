use pnpm_pkg_name_split::split_name_suffix;
use pnpm_semver_include_prerelease::parse_exact_version;

/// Result of parsing a `patchedDependencies` key.
///
/// Patched-dependency keys never carry peer-graph or patch-hash
/// suffixes, so only the name and version slots are parsed out.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ParsedKey<'a> {
    pub name: Option<&'a str>,
    /// A strict semver version, without the leading `v` or the build metadata
    /// it may be written with.
    pub version: Option<&'a str>,
    pub non_semver_version: Option<&'a str>,
}

/// Parse a `patchedDependencies` key.
///
/// Returns `ParsedKey::default()` (all `None`) when the input has no
/// `@` separator at index ≥ 1. Callers handle that case by treating
/// the entire key as a bare package name (wildcard match).
#[must_use]
pub fn parse_key(input: &str) -> ParsedKey<'_> {
    let Ok((name, version)) = split_name_suffix(input) else {
        return ParsedKey::default();
    };
    let name = name.as_str();
    if version.is_empty() {
        return ParsedKey::default();
    }

    match parse_exact_version(version) {
        Some((exact, _)) => ParsedKey {
            name: Some(name),
            version: Some(without_build_metadata(exact)),
            non_semver_version: None,
        },
        None => ParsedKey { name: Some(name), version: None, non_semver_version: Some(version) },
    }
}

/// `version` without its `+build` suffix. Semver ignores build metadata when
/// comparing versions, and npm's `semver.valid` drops it.
pub(crate) fn without_build_metadata(version: &str) -> &str {
    version.split_once('+').map_or(version, |(core, _build)| core)
}

#[cfg(test)]
mod tests;
