//! Parse `<name>[@<version>[||<version>...]]` specs from
//! `pnpm-workspace.yaml`'s `allowBuilds`, `minimumReleaseAgeExclude`,
//! `trustPolicyExclude`, and similar policy keys.
//!
//! What this module supports:
//!
//! - Bare name → `foo`, `@scope/foo`.
//! - Exact version → `foo@1.0.0`, `@scope/foo@1.0.0`.
//! - Exact-version union → `foo@1.0.0 || 2.0.0`. Each version is
//!   parsed strictly (like the `semver` npm package's `valid`);
//!   whitespace around `||` and within versions is trimmed.
//! - Name patterns, optionally versioned within a literal scope for exclusion policies.

mod compile;

use compile::{
    CRATE_PREFIX,
    compile_rules,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use node_semver::{
    Version,
    npm,
};
use pnpm_matcher::Matcher;
use pnpm_pkg_name_split::split_name_suffix;
use std::{
    cmp::Ordering,
    collections::HashSet,
};

/// Error from [`expand_package_version_specs`] or
/// [`create_package_version_policy`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum VersionPolicyError {
    /// One of the versions in a `||` union didn't parse as a valid
    /// exact semver. Surfaced as `ERR_PNPM_INVALID_VERSION_UNION`.
    #[display("Invalid versions union. Found: \"{pattern}\". Use exact versions only.")]
    #[diagnostic(code(ERR_PNPM_INVALID_VERSION_UNION))]
    InvalidVersionUnion {
        #[error(not(source))]
        pattern: String,
    },

    /// The versioned rule contains a wildcard outside the allowed name pattern.
    #[display("Unsupported package name pattern in versioned rule: \"{pattern}\"")]
    #[diagnostic(code(ERR_PNPM_NAME_PATTERN_IN_VERSION_UNION))]
    NamePatternInVersionUnion {
        #[error(not(source))]
        pattern: String,
    },

    /// A `crate:` rule whose rest is not a crate name, such as
    /// `crate:foo@1.0.0`.
    #[display(
        "Invalid crate rule: \"{pattern}\". Use \"crate:<name>\" for every version of a crate, or \"<name>@crate:<version>\" for one."
    )]
    #[diagnostic(code(ERR_PNPM_INVALID_CRATE_RULE))]
    InvalidCrateRule {
        #[error(not(source))]
        pattern: String,
    },

    /// A `crate:` rule with a leading `!`, before or after the prefix. A
    /// negated rule can match every other name, so it could exempt them all.
    #[display("A crate rule cannot be negated: \"{pattern}\". List the crates to exempt instead.")]
    #[diagnostic(code(ERR_PNPM_NEGATED_CRATE_RULE))]
    NegatedCrateRule {
        #[error(not(source))]
        pattern: String,
    },

    /// A `!` rule with versions, such as `!lodash@4.17.21`. A negated rule
    /// covers every version of a package.
    #[display("A negated rule cannot list versions: \"{pattern}\". Negate the package name only.")]
    #[diagnostic(code(ERR_PNPM_NEGATED_VERSION_RULE))]
    NegatedVersionRule {
        #[error(not(source))]
        pattern: String,
    },
}

/// The version key for policy comparisons. Opaque dependency sources stay exact.
/// A version either parser accepts loses its build metadata, so an exact denial
/// also covers a lockfile version whose build only [`node_semver::Version`] reads.
#[must_use]
pub fn policy_version_key(version: &str) -> &str {
    match version.split_once('+') {
        Some((base, _)) if npm::parse(version).is_some() || Version::parse(version).is_ok() => base,
        _ => version,
    }
}

/// Whether a registry version matches one of the normalized exact policy versions.
#[must_use]
pub fn lists_policy_version(versions: &[String], version: &str) -> bool {
    let key = policy_version_key(version);
    versions
        .iter()
        .any(|exact| exact == key)
}

/// Expand one spec into its `name` / `name@version` literal strings.
///
/// A pattern like `is-*` lands in the output as a literal string and never
/// matches a real package name. A spec with no `||` union expands to one
/// string.
pub fn expand_package_version_spec(spec: &str) -> Result<Vec<String>, VersionPolicyError> {
    VersionedNames::Literal.expand_spec(spec)
}

/// Expand each spec into one or more `name` / `name@version` literal
/// strings.
///
/// Callers feed the result into a `HashSet::contains` check, so a
/// pattern like `is-*` lands in the set as a literal string and never
/// matches a real package name.
pub fn expand_package_version_specs<Iter, Spec>(
    specs: Iter,
) -> Result<HashSet<String>, VersionPolicyError>
where
    Iter: IntoIterator<Item = Spec>,
    Spec: AsRef<str>,
{
    VersionedNames::Literal.expand_specs(specs)
}

/// Expand exclusion rules into name patterns with at most one exact version each.
pub fn expand_package_version_exclusions<Iter, Spec>(
    specs: Iter,
) -> Result<HashSet<String>, VersionPolicyError>
where
    Iter: IntoIterator<Item = Spec>,
    Spec: AsRef<str>,
{
    VersionedNames::LiteralOrScopedPattern.expand_specs(specs)
}

/// Merge a list of package-version-policy specs into one canonical entry per
/// package, preserving first-seen package order. Specs for the same package
/// are combined: a bare name/pattern absorbs any version-specific specs for
/// that package (every version excluded); otherwise the exact versions are
/// deduplicated, sorted by semver, and joined into a single `name@v1 || v2`
/// entry. Keeps `minimumReleaseAgeExclude` canonical when `pnpm audit --fix`
/// appends patched versions. Beside a `!` entry, which may take the bare name
/// back out, versions stay a separate entry.
pub fn merge_package_version_specs<Iter, Spec>(
    specs: Iter,
) -> Result<Vec<String>, VersionPolicyError>
where
    Iter: IntoIterator<Item = Spec>,
    Spec: AsRef<str>,
{
    let specs: Vec<Spec> = specs.into_iter().collect();
    let absorbs = !has_negated_entry(&specs);
    // The key's flag marks a versioned spec that a bare one must not absorb.
    // `None` => a bare name/pattern matched (every version); `Some(vec)` =>
    // the accumulated exact versions in first-seen order.
    let mut by_package: MergedSpecs = indexmap::IndexMap::new();
    for spec in &specs {
        let parsed =
            parse_version_policy_rule(spec.as_ref(), VersionedNames::LiteralOrScopedPattern)?;
        let separate = !absorbs && !parsed.exact_versions.is_empty();
        let key = (parsed.package_name.to_string(), separate);
        absorb_spec(&mut by_package, key, parsed.exact_versions);
    }
    Ok(by_package
        .into_iter()
        .map(|((name, _), versions)| render_merged_spec(name, versions))
        .collect())
}

type MergedSpecs = indexmap::IndexMap<(String, bool), Option<Vec<String>>>;

fn has_negated_entry(specs: &[impl AsRef<str>]) -> bool {
    specs
        .iter()
        .map(AsRef::as_ref)
        .any(|spec| spec.starts_with('!'))
}

/// Fold one parsed spec into the accumulator.
fn absorb_spec(by_package: &mut MergedSpecs, key: (String, bool), exact_versions: Vec<String>) {
    let Some(slot) = by_package.get_mut(&key) else {
        let versions = (!exact_versions.is_empty()).then_some(exact_versions);
        by_package.insert(key, versions);
        return;
    };
    if exact_versions.is_empty() {
        *slot = None;
        return;
    }
    let Some(existing) = slot else { return };
    existing.extend(exact_versions);
}

/// One package's canonical entry: the bare name, or `name@v1 || v2` with the
/// versions in semver order.
fn render_merged_spec(name: String, versions: Option<Vec<String>>) -> String {
    let Some(mut versions) = versions else { return name };
    versions.sort_by(|left, right| {
        npm::compare(left, right, false)
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.cmp(right))
    });
    versions.dedup();
    format!("{name}@{}", versions.join(" || "))
}

/// Package name → the exact versions the freshly resolved lockfile
/// records for it. A package resolved only from a non-semver source
/// (git, tarball, `file:`) maps to an empty set: its presence can still
/// be confirmed, but no exact version can. Input of
/// [`drop_unresolved_package_version_specs`].
pub type ResolvedPackageVersions =
    std::collections::BTreeMap<String, std::collections::BTreeSet<String>>;

/// The `minimumReleaseAgeExcludePrune` pass over a
/// `minimumReleaseAgeExclude` list: prune every spec against `resolved`,
/// the versions the lockfile written by the just-finished install
/// records. Entry order is preserved.
///
/// - `name@v1 || v2` keeps the resolved versions only; a narrowed entry
///   is rewritten in semver order with ` || ` between versions.
///   An emptied entry is dropped.
/// - A bare `name` (no version part, no `*`) is dropped when the
///   lockfile no longer resolves the package at all.
/// - A list with a `!` entry keeps its bare names. Without them, the `!`
///   entry would cover every other package.
/// - Name patterns and specs that fail parsing are kept
///   verbatim, the pass never rejects a hand-written entry.
#[must_use]
pub fn drop_unresolved_package_version_specs(
    specs: &[String],
    resolved: &ResolvedPackageVersions,
) -> Vec<String> {
    prune_package_version_specs(specs, resolved)
        .into_iter()
        .flatten()
        .collect()
}

/// The result of [`drop_unresolved_package_version_specs`] for each spec, with
/// `None` for a dropped one.
#[must_use]
pub fn prune_package_version_specs(
    specs: &[String],
    resolved: &ResolvedPackageVersions,
) -> Vec<Option<String>> {
    let keep_names = has_negated_entry(specs);
    specs
        .iter()
        .map(|spec| drop_unresolved_spec(spec, resolved, keep_names))
        .collect()
}

/// Prune against one project's lockfile while allowing other projects to
/// account for entries retained in a workspace-wide policy.
#[must_use]
pub fn prune_project_version_specs(
    recorded: &[String],
    retained: &[String],
    resolved: &ResolvedPackageVersions,
) -> Vec<String> {
    let mut possible = resolved.clone();
    for spec in retained {
        let Ok(rule) = parse_version_policy_rule(spec, VersionedNames::LiteralOrScopedPattern)
        else {
            continue;
        };
        possible
            .entry(rule.package_name.to_string())
            .or_default()
            .extend(rule.exact_versions);
    }
    drop_unresolved_package_version_specs(recorded, &possible)
}

/// Selectors that pruning would drop or narrow.
pub fn unused_package_version_specs<'a>(
    specs: &'a [String],
    resolved: &ResolvedPackageVersions,
) -> impl Iterator<Item = &'a str> {
    specs
        .iter()
        .zip(prune_package_version_specs(specs, resolved))
        .filter(|(spec, pruned)| pruned.as_ref() != Some(*spec))
        .map(|(spec, _)| spec.as_str())
}

fn drop_unresolved_spec(
    spec: &str,
    resolved: &ResolvedPackageVersions,
    keep_names: bool,
) -> Option<String> {
    let Ok(parsed) = parse_version_policy_rule(spec, VersionedNames::LiteralOrScopedPattern) else {
        return Some(spec.to_string());
    };
    let is_kept_name = keep_names && parsed.exact_versions.is_empty();
    let is_pattern =
        parsed.package_name.starts_with('!') || parsed.package_name.contains(['*', '?']);
    if is_kept_name || is_pattern {
        return Some(spec.to_string());
    }
    let resolved_versions = resolved.get(parsed.package_name)?;
    if parsed.exact_versions.is_empty() {
        return Some(spec.to_string());
    }
    let mut kept = parsed.exact_versions;
    let original_len = kept.len();
    kept.retain(|version| {
        if resolved_versions.contains(version) {
            return true;
        }
        let prefix = format!("{version}+");
        resolved_versions
            .range(prefix.clone()..)
            .take_while(|resolved| resolved.starts_with(&prefix))
            .any(|resolved| policy_version_key(resolved) == version)
    });
    if kept.is_empty() {
        return None;
    }
    if kept.len() == original_len {
        return Some(spec.to_string());
    }
    Some(render_merged_spec(parsed.package_name.to_string(), Some(kept)))
}

/// Decision a [`PackageVersionPolicy`] reaches for a given package name.
///
/// - [`PolicyMatch::No`], no rule matched the name.
/// - [`PolicyMatch::AnyVersion`], a bare-name rule matched. Every
///   version of the package is covered.
/// - [`PolicyMatch::ExactVersions`], a name+version rule matched. Only
///   the listed versions are covered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyMatch {
    No,
    AnyVersion,
    ExactVersions(Vec<String>),
}

/// Matcher-based version policy built from a list of
/// `<name-pattern>[@<version>||<version>...]` rules. See
/// [`PackageVersionPolicy::matches`] for the evaluation semantics.
///
/// Used by `minimumReleaseAgeExclude` and `trustPolicyExclude`, both
/// of which need wildcard name patterns (`is-*`, `@scope/*`) AND
/// exact version unions (`lodash@4.17.21 || 4.17.22`), different from
/// `allowBuilds`, which lands as a literal set via
/// [`expand_package_version_specs`].
#[derive(Clone)]
pub struct PackageVersionPolicy {
    rules: Vec<VersionPolicyRule>,
}

impl std::fmt::Debug for PackageVersionPolicy {
    // `Matcher` doesn't expose its compiled pattern set, so the
    // most useful thing the debug rendering can show is the rule
    // count and each rule's exact-versions list.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackageVersionPolicy")
            .field(
                "rules",
                &self.rules
                    .iter()
                    .map(|rule| &rule.exact_versions)
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

#[derive(Clone)]
struct VersionPolicyRule {
    name_matcher: Matcher,
    exact_versions: Vec<String>,
}

impl PackageVersionPolicy {
    /// Whether a bare-name, wildcard, or exact-version rule covers this release.
    #[must_use]
    pub fn matches_version(&self, name: &str, version: &str) -> bool {
        let key = policy_version_key(version);
        self.rules
            .iter()
            .any(|rule| {
                rule.name_matcher.matches(name)
                    && (rule.exact_versions.is_empty()
                        || rule.exact_versions
                            .iter()
                            .any(|exact| exact == key))
            })
    }

    /// Evaluate the policy against a package name, merging the exact
    /// versions of all matching `name@version[...]` rules.
    ///
    /// A bare-name or wildcard rule matches every version.
    #[must_use]
    pub fn matches(&self, pkg_name: &str) -> PolicyMatch {
        self.matches_any(&[pkg_name])
    }

    /// [`Self::matches`] for one item that goes by several names. A `!` rule
    /// that matches any of them takes the item out.
    #[must_use]
    pub fn matches_any(&self, names: &[&str]) -> PolicyMatch {
        let matching = self.rules
            .iter()
            .filter(|rule| rule.name_matcher.matches_any(names));
        let mut merged: Option<(Vec<String>, HashSet<String>)> = None;
        for rule in matching {
            if rule.exact_versions.is_empty() {
                return PolicyMatch::AnyVersion;
            }
            let (versions, seen) = merged.get_or_insert_with(|| (Vec::new(), HashSet::new()));
            versions.extend(
                rule.exact_versions
                    .iter()
                    .filter(|version| seen.insert((*version).clone()))
                    .cloned(),
            );
        }
        match merged {
            Some((versions, _)) => PolicyMatch::ExactVersions(versions),
            None => PolicyMatch::No,
        }
    }

    /// Whether a bare-name or wildcard rule matches `pkg_name`, so the
    /// policy covers every version of it. Equivalent to
    /// `matches(pkg_name) == PolicyMatch::AnyVersion` without merging the
    /// exact versions of the other matching rules.
    #[must_use]
    pub fn covers_every_version(&self, pkg_name: &str) -> bool {
        self.rules
            .iter()
            .any(|rule| rule.exact_versions.is_empty() && rule.name_matcher.matches(pkg_name))
    }
}

/// Compile a list of `<name-pattern>[@<version>||<version>...]` rules
/// into a [`PackageVersionPolicy`].
pub fn create_package_version_policy<Iter, Spec>(
    patterns: Iter,
) -> Result<PackageVersionPolicy, VersionPolicyError>
where
    Iter: IntoIterator<Item = Spec>,
    Spec: AsRef<str>,
{
    let patterns: Vec<Spec> = patterns.into_iter().collect();
    let mut rules = Vec::new();
    let mut negated = Vec::new();
    for pattern in &patterns {
        let pattern = pattern.as_ref();
        if is_negated_crate_rule(pattern) {
            return Err(VersionPolicyError::NegatedCrateRule { pattern: pattern.to_string() });
        }
        let name = pattern.strip_prefix('!');
        let parsed = parse_version_policy_rule(
            name.unwrap_or(pattern),
            VersionedNames::LiteralOrScopedPattern,
        )?;
        if name.is_none() {
            rules.push(parsed);
        } else if parsed.exact_versions.is_empty() {
            negated.push(pattern.to_string());
        } else {
            return Err(VersionPolicyError::NegatedVersionRule { pattern: pattern.to_string() });
        }
    }
    Ok(PackageVersionPolicy { rules: compile_rules(rules, &negated) })
}

fn is_negated_crate_rule(rule: &str) -> bool {
    rule.strip_prefix('!')
        .is_some_and(|rest| rest.starts_with(CRATE_PREFIX))
        || rule
            .strip_prefix(CRATE_PREFIX)
            .is_some_and(|rest| rest.starts_with('!'))
}

#[derive(Clone, Copy)]
enum VersionedNames {
    Literal,
    LiteralOrScopedPattern,
}

struct ParsedRule<'a> {
    package_name: &'a str,
    exact_versions: Vec<String>,
}

fn parse_version_policy_rule(
    pattern: &str,
    versioned_names: VersionedNames,
) -> Result<ParsedRule<'_>, VersionPolicyError> {
    if versioned_names.is_negated_scoped_name(pattern) {
        return Ok(ParsedRule { package_name: pattern, exact_versions: Vec::new() });
    }
    let Ok((package_name, versions_part)) = split_name_suffix(pattern) else {
        return Ok(ParsedRule { package_name: pattern, exact_versions: Vec::new() });
    };
    let package_name = package_name.as_str();

    let exact_versions = parse_exact_versions_union(versions_part)
        .ok_or_else(|| VersionPolicyError::InvalidVersionUnion { pattern: pattern.to_string() })?;

    if !versioned_names.allows(package_name) {
        return Err(VersionPolicyError::NamePatternInVersionUnion { pattern: pattern.to_string() });
    }

    Ok(ParsedRule { package_name, exact_versions })
}

impl VersionedNames {
    fn expand_spec(self, spec: &str) -> Result<Vec<String>, VersionPolicyError> {
        let parsed = parse_version_policy_rule(spec, self)?;
        if parsed.exact_versions.is_empty() {
            Ok(vec![parsed.package_name.to_string()])
        } else {
            Ok(parsed.exact_versions
                .iter()
                .map(|version| format!("{}@{}", parsed.package_name, version))
                .collect())
        }
    }

    fn expand_specs<Iter, Spec>(self, specs: Iter) -> Result<HashSet<String>, VersionPolicyError>
    where
        Iter: IntoIterator<Item = Spec>,
        Spec: AsRef<str>,
    {
        Ok(specs
            .into_iter()
            .map(|spec| self.expand_spec(spec.as_ref()))
            .collect::<Result<Vec<_>, VersionPolicyError>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    /// Whether `rule` is an exclusion such as `!@scope/foo`, whose only `@`
    /// opens the scope.
    fn is_negated_scoped_name(self, rule: &str) -> bool {
        matches!(self, Self::LiteralOrScopedPattern)
            && rule
                .strip_prefix("!@")
                .is_some_and(|name| !name.contains('@'))
    }

    fn allows(self, name: &str) -> bool {
        if !name.contains(['*', '?']) {
            return true;
        }
        match self {
            Self::Literal => false,
            Self::LiteralOrScopedPattern => {
                let Some((scope, basename)) = name
                    .strip_prefix('@')
                    .and_then(|name| name.split_once('/'))
                else {
                    return false;
                };
                !scope.is_empty() && !scope.contains(['*', '?']) && !basename.contains('/')
            }
        }
    }
}

/// Parse `v1 || v2 || …` into the [`npm::valid`] form of each
/// version. Returns `None` if any component is invalid, the caller surfaces
/// that as `ERR_PNPM_INVALID_VERSION_UNION`.
fn parse_exact_versions_union(versions_str: &str) -> Option<Vec<String>> {
    versions_str
        .split("||")
        .map(npm::valid)
        .collect()
}

#[cfg(test)]
mod tests;
