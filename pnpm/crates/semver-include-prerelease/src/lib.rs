//! npm `semver` version and range semantics, built on `node_semver`.

pub use exact_version::parse_exact_version;
pub use semver_range::{
    ANY_VERSION_RANGE,
    is_any_version_range,
    is_valid_semver_range,
    parse_strict_semver_range,
};
pub use subset::{
    ParsedSemverRange,
    is_semver_subset,
};
pub use version_change::{
    VersionChange,
    classify_version_change,
    split_at_changed_field,
};

use std::borrow::Cow;

use node_semver::{
    Range,
    Version,
};

mod exact_version;
mod semver_range;
mod subset;
mod version_change;

/// A semver range evaluated the way npm's `semver` does with
/// `includePrerelease: true`.
///
/// The option does two things, and only the first is what its name
/// suggests. It drops the rule that a prerelease is eligible only for
/// comparators carrying a prerelease of the same `major.minor.patch`.
/// Separately, it lowers a bound npm itself synthesized for an omitted
/// component to that version's `-0` prerelease: `^18.x` becomes
/// `>=18.0.0-0`, while the explicit `^18.0.0` stays `>=18.0.0` and goes
/// on rejecting `18.0.0-rc.1`.
///
/// [`Range::satisfies`] hardcodes the eligibility rule and exposes no
/// options, so neither half can be reached through it.
pub struct IncludePrereleaseRange {
    /// The `||`-separated alternatives. A version satisfies the range
    /// when it satisfies every comparator of any one alternative; an
    /// alternative with no comparators is npm's `*`.
    alternatives: Vec<Vec<Comparator>>,
}

impl IncludePrereleaseRange {
    /// Parses `range`, dropping comparators `node_semver` rejects the
    /// way its own parser drops unparsable simples. An alternative that
    /// is nothing but such comparators is dropped whole, so a range no
    /// parser accepts is satisfied by nothing rather than by everything.
    #[must_use]
    pub fn parse(range: &str) -> Self {
        IncludePrereleaseRange {
            alternatives: range
                .split("||")
                .filter_map(comparators)
                .collect(),
        }
    }

    /// Whether `version` lies inside any one of the range's
    /// `||`-separated alternatives.
    ///
    /// A prerelease is eligible wherever its own release would be, and
    /// clears a lower bound npm synthesized for an omitted component
    /// exactly when that release clears it, the two halves of
    /// `includePrerelease` [`IncludePrereleaseRange`] describes.
    #[must_use]
    pub fn satisfies(&self, version: &Version) -> bool {
        // The eligibility rule `includePrerelease` drops only ever
        // excludes prereleases, so for a release `node_semver` already
        // answers with the endpoint test, and answers it without the
        // single-version ranges the prerelease path has to build.
        if !version.is_prerelease() {
            return self.alternatives
                .iter()
                .any(|alternative| {
                    alternative
                        .iter()
                        .all(|comparator| comparator.bounds.satisfies(version))
                });
        }
        let Some(point) = point_range(version) else { return false };
        let release_point = point_range(&release_of(version));
        self.alternatives
            .iter()
            .any(|alternative| {
                alternative
                    .iter()
                    .all(|comparator| comparator.satisfies(&point, release_point.as_ref()))
            })
    }
}

/// One comparator of an alternative, with its endpoints as `node_semver`
/// read them.
struct Comparator {
    bounds: Range,
    /// Whether npm would have lowered this comparator's lower bound to
    /// the `-0` prerelease of the version it names, which it does for a
    /// bound it synthesized rather than one the range spelled out. A
    /// prerelease clears such a bound exactly when its release does,
    /// `-0` being the lowest prerelease of any version.
    lower_bound_admits_prereleases: bool,
}

impl Comparator {
    /// Whether the version behind `point` lies inside this comparator,
    /// `release_point` being that version stripped of its prerelease tag
    /// (`None` when it carries none).
    ///
    /// Both are single-version ranges rather than versions because
    /// membership is tested through [`Range::allows_any`]: overlap with
    /// one point is the same endpoint test [`Range::satisfies`] does,
    /// minus the prerelease eligibility rule `includePrerelease` drops.
    fn satisfies(&self, point: &Range, release_point: Option<&Range>) -> bool {
        self.bounds.allows_any(point)
            || self.lower_bound_admits_prereleases
                && release_point.is_some_and(|release| self.bounds.allows_any(release))
    }
}

/// The comparators of one `||`-separated alternative, or `None` when
/// every token in a non-empty alternative was unparsable. A hyphen range
/// spans three whitespace-separated tokens; every other comparator is
/// one token, once an operator has been glued to the version it bounds.
fn comparators(alternative: &str) -> Option<Vec<Comparator>> {
    let glued = glue_operators_to_versions(alternative);
    let tokens: Vec<&str> = glued.split_whitespace().collect();
    let mut comparators = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let is_hyphen_range = tokens.get(index + 1) == Some(&"-") && index + 2 < tokens.len();
        let (text, lower_bound_admits_prereleases, width): (Cow<'_, str>, _, _) = if is_hyphen_range
        {
            let text = format!("{} - {}", tokens[index], tokens[index + 2]);
            (text.into(), !names_a_prerelease(tokens[index]), 3)
        } else {
            let token = tokens[index];
            let text = npm_upper_bound(token)
                .map(Cow::Owned)
                .unwrap_or(Cow::Borrowed(token));
            (text, omits_a_component(token), 1)
        };
        if let Ok(bounds) = text.parse::<Range>() {
            comparators.push(Comparator { bounds, lower_bound_admits_prereleases });
        }
        index += width;
    }
    (tokens.is_empty() || !comparators.is_empty()).then_some(comparators)
}

/// Removes the whitespace an operator may carry before its version, so
/// `>= 1.2` stays one comparator instead of splitting into two tokens.
pub(crate) fn glue_operators_to_versions(alternative: &str) -> String {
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

/// Whether `token` names a version that leaves a component out (`18`,
/// `18.x`, `^18.0`) the case in which npm lowers the comparator's lower
/// bound. A hyphen range's lower endpoint is lowered whether or not it
/// omits anything, so it is asked [`names_a_prerelease`] instead.
fn omits_a_component(token: &str) -> bool {
    let core = version_of(token)
        .split(['-', '+'])
        .next()
        .unwrap_or_default();
    let mut components = core.split('.');
    let named = [components.next(), components.next(), components.next()];
    named
        .into_iter()
        .any(|component| {
            component.is_none_or(|component| {
                component.is_empty() || matches!(component, "x" | "X" | "*")
            })
        })
}

/// npm reads a `<` bound whose version omits a component as excluding
/// every prerelease of the version it stops at: `<18` is `<18.0.0-0`.
/// `node_semver` reads it as `<18.0.0`, which admits `18.0.0-rc.1` once
/// the eligibility rule is dropped, so `<` is rewritten before it sees
/// it. Returns `None` for every other token, `<=` included: its X-Range
/// expansion is one `node_semver` already agrees on.
pub(crate) fn npm_upper_bound(token: &str) -> Option<String> {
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

fn names_a_prerelease(token: &str) -> bool {
    version_of(token)
        .split('+')
        .next()
        .unwrap_or_default()
        .contains('-')
}

fn version_of(token: &str) -> &str {
    token
        .trim_start_matches(['<', '>', '=', '~', '^'])
        .trim_start_matches('v')
}

fn release_of(version: &Version) -> Version {
    Version {
        major: version.major,
        minor: version.minor,
        patch: version.patch,
        pre_release: Vec::new(),
        build: Vec::new(),
    }
}

fn point_range(version: &Version) -> Option<Range> {
    version.to_string().parse().ok()
}

#[cfg(test)]
mod tests;
