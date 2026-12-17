use node_semver::Version;

/// Version-slot prefixes with a fixed meaning in dep paths, resolution ids,
/// or dependency specifiers (`foo@file:...`, `node@runtime:...`, `npm:`, ...).
/// A named-registry alias may not shadow any of them: the registry-qualified
/// dep path form `<name>@<alias>:<version>` would otherwise be ambiguous.
pub const RESERVED_VERSION_PREFIXES: &[&str] = &[
    "aqua",
    "bitbucket",
    "catalog",
    "crate",
    "custom",
    "file",
    "gh-release",
    "git",
    "github",
    "gitlab",
    "http",
    "https",
    "jsr",
    "link",
    "npm",
    "pkg",
    "pypi",
    "runtime",
    "ssh",
    "tool",
    "workspace",
];

/// Whether `name` is one of [`RESERVED_VERSION_PREFIXES`].
#[must_use]
pub fn is_reserved_version_prefix(name: &str) -> bool {
    RESERVED_VERSION_PREFIXES.contains(&name)
}

/// The reserved prefixes a selector may spell in any case, because the
/// notation they are read as is case-insensitive.
const CASE_INSENSITIVE_PREFIXES: &[&str] = &["pkg"];

/// Whether `name` would shadow a reserved prefix if a named registry were
/// called that.
///
/// A prefix pnpm writes itself is read back exactly
/// ([`is_reserved_version_prefix`]), so an alias shadows one only by
/// spelling it exactly. A Package URL's `pkg` is a URL scheme, and a URL
/// scheme is case-insensitive, so `PKG:npm/lodash` is a purl and an alias
/// may not spell that one in any case either.
#[must_use]
pub fn shadows_reserved_version_prefix(name: &str) -> bool {
    is_reserved_version_prefix(name)
        || CASE_INSENSITIVE_PREFIXES
            .iter()
            .any(|prefix| prefix.eq_ignore_ascii_case(name))
}

/// Whether `name` is syntactically usable as a named-registry alias in a
/// registry-qualified dep path. Does not check the reserved list;
/// see [`shadows_reserved_version_prefix`] for that.
#[must_use]
pub fn is_well_formed_registry_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphabetic())
        && chars.all(|char| char.is_ascii_alphanumeric() || matches!(char, '.' | '_' | '-'))
}

/// Parse the version slot of a registry-qualified dep path
/// (`<registryName>:<version>`, e.g. `work:1.0.0`), the form used for
/// packages resolved from a named registry since lockfile format 12.0.
/// Returns `None` for every other version form (plain semver, `file:`,
/// `runtime:`, git/tarball URLs, ...).
#[must_use]
pub fn parse_registry_qualified_version(version: &str) -> Option<(&str, Version)> {
    let colon = version.find(':')?;
    let registry_name = &version[..colon];
    if registry_name.is_empty()
        || is_reserved_version_prefix(registry_name)
        || !is_well_formed_registry_name(registry_name)
    {
        return None;
    }
    let qualified_version = version[colon + 1..].parse::<Version>().ok()?;
    Some((registry_name, qualified_version))
}

#[cfg(test)]
mod tests;
