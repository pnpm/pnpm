//! Bare-specifier parsing for the npm resolver.
//!
//! Routes a raw bare specifier (`"^1.0.0"`, `"latest"`,
//! `"npm:lodash@^4"`, `"https://registry.npmjs.org/foo/-/foo-1.0.0.tgz"`)
//! to a [`RegistryPackageSpec`] the npm picker can consume, or `None`
//! when no npm-shaped interpretation applies; that's the signal to the
//! resolver chain to try the next resolver in the chain.
//!
//! The sibling [`parse_jsr_specifier_to_registry_package_spec`] routes
//! `jsr:` specifiers the same way: parser-package output through the
//! version-selector classifier, then folded into an npm-shaped spec
//! the picker can drive against the `@jsr` registry.

use std::collections::HashSet;

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use node_semver::{
    Range,
    Version,
};
use pnpm_package_name::is_valid_old_npm_package_name;
use pnpm_resolving_jsr_specifier_parser::{
    ParseJsrSpecifierError,
    parse_jsr_specifier,
};
use pnpm_resolving_resolver_base::{
    ANY_VERSION_RANGE,
    is_any_version_range,
    is_valid_semver_range,
};
use reqwest::Url;

use crate::pick_package_from_meta::{
    RegistryPackageSpec,
    RegistryPackageSpecType,
    RegistryRevisionSelector,
};

/// Discriminator + normalized form produced by [`get_version_selector_type`].
pub(crate) struct VersionSelectorMatch {
    pub(crate) spec_type: RegistryPackageSpecType,
    pub(crate) normalized: String,
}

/// Parse an npm-style `(bare_specifier, alias, default_tag, registry)`
/// into a [`RegistryPackageSpec`].
///
/// Returns `None` for any specifier the npm resolver doesn't claim
/// (git URLs, workspace protocol, catalog protocol, etc.), so the
/// resolver chain falls through to the next entry.
pub fn parse_bare_specifier(
    bare_specifier: &str,
    alias: Option<&str>,
    default_tag: &str,
    registry: &str,
) -> Option<RegistryPackageSpec> {
    let (name, bare) = match bare_specifier.strip_prefix("npm:") {
        Some(aliased) => split_npm_alias(aliased, alias, default_tag),
        None => (alias.map(str::to_string), bare_specifier.to_string()),
    };

    if let Some(name) = name.as_ref()
        && !name.is_empty()
        && !first_member_has_colon(&bare)
        && let Some(selector) = get_version_selector_type(&bare)
    {
        return Some(RegistryPackageSpec {
            name: name.clone(),
            fetch_spec: selector.normalized,
            spec_type: selector.spec_type,
            revision: parse_revision_selector(selector.spec_type, &bare),
            normalized_bare_specifier: None,
        });
    }

    if bare.starts_with(registry)
        && let Some(pkg) = parse_npm_tarball_url(&bare, registry)
    {
        return Some(RegistryPackageSpec {
            name: pkg.name,
            fetch_spec: pkg.version,
            spec_type: RegistryPackageSpecType::Version,
            revision: None,
            normalized_bare_specifier: Some(bare),
        });
    }

    None
}

/// Whether the first member of a version selector contains a colon, as a
/// protocol-prefixed selector like `runtime:^22.0.0 || ^24.0.0` does. No npm
/// version, range, or dist-tag contains one.
///
/// The range parser drops a union member it cannot parse, so it reads that
/// example as the npm range `^24.0.0`. A colon in a later member does not
/// count, because merged peer ranges are joined with `||` and
/// `^1.0.0 || workspace:^2.0.0` still resolves `^1.0.0` from the registry.
fn first_member_has_colon(selector: &str) -> bool {
    selector
        .split_once(':')
        .is_some_and(|(head, _)| !head.contains('|') && !head.contains(char::is_whitespace))
}

/// The name and range an `npm:` specifier carries, given the text after the
/// `npm:` prefix. A specifier that is a bare range keeps the caller's alias
/// as the name; otherwise the last `@` discriminates `name@version`, and a
/// specifier with no version takes the default tag.
#[must_use]
pub fn split_npm_alias(
    aliased: &str,
    alias: Option<&str>,
    default_tag: &str,
) -> (Option<String>, String) {
    if let Some(alias) = alias.filter(|alias| !alias.is_empty())
        && is_valid_semver_range(aliased)
    {
        return (Some(alias.to_string()), aliased.to_string());
    }
    match aliased.rfind('@') {
        Some(index) if index >= 1 => {
            (Some(aliased[..index].to_string()), aliased[index + 1..].to_string())
        }
        _ => (Some(aliased.to_string()), default_tag.to_string()),
    }
}

/// JSR-specifier counterpart of [`RegistryPackageSpec`]. Carries the
/// JSR-style scoped name alongside the npm-shaped fields so the
/// resolver can record the dependency under its JSR alias while
/// driving the picker against the `@jsr` registry.
#[derive(Debug, Clone)]
pub struct JsrRegistryPackageSpec {
    pub spec: RegistryPackageSpec,
    pub jsr_pkg_name: String,
}

/// Parse a `jsr:` specifier into a picker-ready
/// [`JsrRegistryPackageSpec`].
///
/// Defers the `jsr:` syntax to the
/// [`pnpm_resolving_jsr_specifier_parser`] crate, then runs the
/// version-selector classifier on the parsed selector (falling back
/// to `default_tag` when the specifier omits one). Returns
/// `Ok(None)` for any non-`jsr:` specifier so the caller can fall
/// through to the npm bare-specifier parser.
pub fn parse_jsr_specifier_to_registry_package_spec(
    raw_specifier: &str,
    alias: Option<&str>,
    default_tag: &str,
) -> Result<Option<JsrRegistryPackageSpec>, ParseJsrSpecifierError> {
    let Some(spec) = parse_jsr_specifier(raw_specifier, alias)? else {
        return Ok(None);
    };

    let selector_input = spec.version_selector.as_deref().unwrap_or(default_tag);
    let Some(selector) = get_version_selector_type(selector_input) else {
        return Ok(None);
    };

    Ok(Some(JsrRegistryPackageSpec {
        spec: RegistryPackageSpec {
            name: spec.npm_pkg_name,
            fetch_spec: selector.normalized,
            spec_type: selector.spec_type,
            revision: parse_revision_selector(selector.spec_type, selector_input),
            normalized_bare_specifier: None,
        },
        jsr_pkg_name: spec.jsr_pkg_name,
    }))
}

/// Named-registry counterpart of [`RegistryPackageSpec`]. Carries the
/// matched alias alongside the npm-shaped fields so the resolver can
/// route the metadata fetch to the configured registry URL while still
/// driving the picker against an npm-shaped spec.
#[derive(Debug, Clone)]
pub struct NamedRegistryPackageSpec {
    pub spec: RegistryPackageSpec,
    /// The alias that was matched (e.g. `gh`, or a user-defined name).
    /// Reported back to the caller so the resolver can look the URL up
    /// in its merged named-registries map.
    pub registry_name: String,
}

/// Failure from [`parse_named_registry_specifier_to_registry_package_spec`],
/// surfaced with the `ERR_PNPM_INVALID_NAMED_REGISTRY_PACKAGE_NAME`
/// code.
#[derive(Debug, Display, Error, Diagnostic, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseNamedRegistrySpecifierError {
    /// Package name that is not a valid npm package name, a missing
    /// or empty scope/name segment, path separators inside the name,
    /// or anything else `validate-npm-package-name` rejects. Always a
    /// configuration bug, refused so the user gets an immediate,
    /// actionable error instead of a confusing downstream 404 (or a
    /// name that escapes into registry URL paths and metadata cache
    /// file paths).
    #[display("The package name '{pkg_name}' in named registry '{registry_name}:' is invalid")]
    #[diagnostic(code(ERR_PNPM_INVALID_NAMED_REGISTRY_PACKAGE_NAME))]
    InvalidPackageName {
        registry_name: String,
        #[error(not(source))]
        pkg_name: String,
    },
}

/// Parse a named-registry specifier of the shape `<alias>:<body>` into
/// a [`NamedRegistryPackageSpec`].
///
/// Returns `Ok(None)` for any specifier that does not use one of the
/// configured aliases (no colon, alias unknown, body unparsable) so
/// the caller can fall through to other resolvers. Errors when the
/// alias matches but the package name is malformed (see
/// [`ParseNamedRegistrySpecifierError::InvalidPackageName`]).
///
/// Supported shapes:
/// - `<alias>:[@<owner>/]<name>[@<version_selector>]`
/// - `<alias>:<version_selector>` paired with a package alias
pub fn parse_named_registry_specifier_to_registry_package_spec(
    raw_specifier: &str,
    known_registry_names: &HashSet<String>,
    package_alias: Option<&str>,
    default_tag: &str,
) -> Result<Option<NamedRegistryPackageSpec>, ParseNamedRegistrySpecifierError> {
    let Some(colon) = raw_specifier.find(':') else {
        return Ok(None);
    };
    if colon == 0 {
        return Ok(None);
    }
    let registry_name = &raw_specifier[..colon];
    if !known_registry_names.contains(registry_name) {
        return Ok(None);
    }

    let body = &raw_specifier[colon + 1..];
    let Some((pkg_name, version_selector)) = split_named_registry_body(body, package_alias) else {
        return Ok(None);
    };

    // The name is used in registry URLs and metadata cache file paths, so
    // anything that is not a valid npm package name must never make it
    // through.
    if !is_valid_old_npm_package_name(&pkg_name) {
        return Err(ParseNamedRegistrySpecifierError::InvalidPackageName {
            registry_name: registry_name.to_string(),
            pkg_name,
        });
    }

    let selector_input = version_selector.as_deref().unwrap_or(default_tag);
    let Some(selector) = get_version_selector_type(selector_input) else {
        return Ok(None);
    };

    Ok(Some(NamedRegistryPackageSpec {
        spec: RegistryPackageSpec {
            name: pkg_name,
            fetch_spec: selector.normalized,
            spec_type: selector.spec_type,
            revision: parse_revision_selector(selector.spec_type, selector_input),
            normalized_bare_specifier: None,
        },
        registry_name: registry_name.to_string(),
    }))
}

/// The package name and version selector a named-registry specifier's body
/// carries.
fn split_named_registry_body(
    body: &str,
    package_alias: Option<&str>,
) -> Option<(String, Option<String>)> {
    // A bare range names no package of its own, so the alias must.
    if is_valid_semver_range(body) {
        let alias = package_alias.filter(|alias| !alias.is_empty())?;
        return Some((alias.to_string(), Some(body.to_string())));
    }
    // `<alias>:@<owner>/<name>[@<version_selector>]`: scoped package.
    if body.starts_with('@') {
        let last_at = body.rfind('@').expect("body starts with '@'");
        if last_at == 0 {
            return Some((body.to_string(), None));
        }
        return Some((body[..last_at].to_string(), Some(body[last_at + 1..].to_string())));
    }
    // `<alias>:<tag>` paired with a scoped alias, body is a version
    // selector (tag/dist-tag). Mirrors GitHub Packages, where the package is
    // always scoped and a bare body is a tag.
    if let Some(alias) = package_alias.filter(|alias| alias.starts_with('@')) {
        return Some((alias.to_string(), Some(body.to_string())));
    }
    // `<alias>:<name>[@<version_selector>]`: unscoped package in body.
    match body.rfind('@') {
        Some(index) if index >= 1 => {
            Some((body[..index].to_string(), Some(body[index + 1..].to_string())))
        }
        _ if body.is_empty() => None,
        _ => Some((body.to_string(), None)),
    }
}

/// Discriminate between an exact version, a semver range, and a
/// dist-tag, returning the normalized form alongside the discriminator:
/// version first, range second, tag last. An exact version normalizes
/// without its build metadata, since npm strips build metadata off a
/// version when it publishes it. Returns `None` only when the selector
/// contains characters that `encodeURIComponent` would escape (i.e. not
/// a valid npm tag).
pub(crate) fn get_version_selector_type(selector: &str) -> Option<VersionSelectorMatch> {
    if is_any_version_range(selector) {
        return Some(VersionSelectorMatch {
            spec_type: RegistryPackageSpecType::Range,
            normalized: ANY_VERSION_RANGE.to_string(),
        });
    }
    if let Ok(mut version) = Version::parse(selector) {
        version.build.clear();
        return Some(VersionSelectorMatch {
            spec_type: RegistryPackageSpecType::Version,
            normalized: version.to_string(),
        });
    }
    if Range::parse(selector).is_ok() {
        return Some(VersionSelectorMatch {
            spec_type: RegistryPackageSpecType::Range,
            normalized: selector.to_string(),
        });
    }
    if is_valid_dist_tag(selector) {
        return Some(VersionSelectorMatch {
            spec_type: RegistryPackageSpecType::Tag,
            normalized: selector.to_string(),
        });
    }
    None
}

fn parse_revision_selector(
    spec_type: RegistryPackageSpecType,
    raw_selector: &str,
) -> Option<RegistryRevisionSelector> {
    if spec_type != RegistryPackageSpecType::Version {
        return None;
    }
    let normalized = raw_selector.trim();
    let (_, build) = normalized.split_once('+')?;
    let digits = build.strip_prefix('r')?;
    if digits.is_empty()
        || digits.contains('.')
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return Some(RegistryRevisionSelector::Invalid(raw_selector.to_string()));
    }
    match digits.parse::<u64>() {
        Ok(revision) if revision <= pnpm_lockfile::MAX_TARBALL_REVISION => {
            Some(RegistryRevisionSelector::Valid(revision))
        }
        _ => Some(RegistryRevisionSelector::Invalid(raw_selector.to_string())),
    }
}

/// Mirrors JS's `encodeURIComponent(s) === s` check, rejecting
/// anything not safe to embed in a URL segment. The unreserved
/// set is `A-Z a-z 0-9 - _ . ! ~ * ' ( )`; anything else (including
/// `/`, `:`, spaces) bumps the candidate out of the tag bucket so
/// protocol-prefixed specifiers fall through to the next resolver.
#[must_use]
pub fn is_valid_dist_tag(selector: &str) -> bool {
    selector
        .bytes()
        .all(|byte| {
            matches!(byte,
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')')
        })
}

struct NpmTarballUrl {
    name: String,
    version: String,
}

/// Extract `(name, version)` from an npm tarball URL like
/// `https://registry.npmjs.org/foo/-/foo-1.0.0.tgz`. The name is read
/// from the path after the path of `registry`, so a registry served
/// under a path such as `https://example.com/npm/` adds nothing to the
/// name. Returns `None` when the URL doesn't fit the npm tarball layout
/// under `registry` or the trailing version segment isn't valid semver.
fn parse_npm_tarball_url(url: &str, registry: &str) -> Option<NpmTarballUrl> {
    let parsed = Url::parse(url).ok()?;
    parsed.host_str()?;
    let registry = Url::parse(registry).ok()?;
    let registry_path = registry.path().trim_end_matches('/');
    let path = parsed.path().strip_prefix(registry_path)?;
    let parts: Vec<&str> = path.split("/-/").collect();
    if parts.len() != 2 {
        return None;
    }
    let raw_name = parts[0].strip_prefix('/')?;
    if raw_name.is_empty() {
        return None;
    }
    let name = decode_uri_component(raw_name)?;
    if name.is_empty() {
        return None;
    }
    let path_with_no_ext = parts[1]
        .strip_suffix(".tgz")
        .unwrap_or(parts[1]);
    // The tarball filename always starts with the scopeless name
    // followed by `-`. Anchor on that prefix instead of slicing by
    // length so a registry that returns `foo/-/bar-1.0.0.tgz` (name
    // mismatch) doesn't get accepted and mapped to the wrong package.
    let scopeless_name = name
        .rsplit('/')
        .next()
        .unwrap_or(name.as_str());
    let version = path_with_no_ext
        .strip_prefix(scopeless_name)
        .and_then(|rest| rest.strip_prefix('-'))?;
    Version::parse(version).ok()?;
    Some(NpmTarballUrl { name, version: version.to_string() })
}

/// Decode `text` the way JavaScript's `decodeURIComponent` does, which pnpm v11
/// uses here: a malformed escape or a non-UTF-8 result is a failure, not
/// something to pass through.
fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%' {
            let hex = bytes.get(idx + 1..idx + 3)?;
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            decoded.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            idx += 3;
        } else {
            decoded.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests;
