//! Choosing the release a selector names.

use jiff::Timestamp;
use node_semver::{
    Range,
    Version,
};
use pnpm_github_releases::Release;
use pnpm_tool_protocol::{
    is_two_part_tool_version,
    registry_tool_comparison_version,
};

use crate::{
    entry::{
        Entry,
        EntryError,
        TagRule,
    },
    expression::{
        VersionContext,
        evaluate,
    },
};

/// A release a tool can be installed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate<'a> {
    pub release: &'a Release,
    /// The version the lockfile records: the tag without the
    /// `version_prefix` of its [`TagRule`] and without a leading `v`.
    pub version: String,
    semver: Option<Version>,
}

/// The releases of `entry`'s tool among `releases`: those whose tag the
/// entry has a rule for, passes the rule's `version_filter`, and has a
/// download.
pub fn candidates<'a>(
    entry: &Entry,
    releases: &'a [Release],
) -> Result<Vec<Candidate<'a>>, EntryError> {
    let mut found = Vec::new();
    for release in releases.iter().filter(|release| !release.draft) {
        let Some(rule) = entry.tag_rule(&release.tag)?.filter(TagRule::is_installable) else {
            continue;
        };
        let prefix = rule.text("version_prefix").unwrap_or_default();
        let version = release.tag.strip_prefix(prefix).unwrap_or(&release.tag);
        let context = VersionContext { version: &release.tag, semver: version };
        let passes = rule
            .text("version_filter")
            .map(|filter| evaluate(filter, context).map_err(EntryError::Constraint));
        if !passes.transpose()?.unwrap_or(true) || !is_recordable(version) {
            continue;
        }
        let version = version
            .strip_prefix('v')
            .unwrap_or(version)
            .to_string();
        let semver = comparison_version(&version);
        found.push(Candidate { release, version, semver });
    }
    Ok(found)
}

pub(crate) fn comparison_version(version: &str) -> Option<Version> {
    Version::parse(registry_tool_comparison_version(version)).ok()
}

/// A version becomes part of a lockfile key, which gives these characters a
/// meaning of their own.
fn is_recordable(version: &str) -> bool {
    let is_reserved = |character: char| {
        character.is_whitespace() || matches!(character, '@' | '/' | '\\' | ':' | '(' | ')')
    };
    !version.is_empty() && !version.contains(is_reserved)
}

/// What `minimumReleaseAge` does when a tool release has no publication time,
/// such as a tag from `version_source: github_tag`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingReleaseTime {
    /// Skip the age check for undated releases.
    Allow,
    /// Reject undated releases while `minimumReleaseAge` is active.
    Reject,
}

impl MissingReleaseTime {
    /// Derive the policy from `minimumReleaseAgeIgnoreMissingTime`.
    #[must_use]
    pub fn from_ignore_missing_time(ignore: bool) -> Self {
        if ignore { Self::Allow } else { Self::Reject }
    }
}

/// How `minimumReleaseAge` evaluates a candidate's publication time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseAge {
    /// `minimumReleaseAge` is disabled.
    Any,
    /// Require publication by `cutoff`, applying `missing_time` when a
    /// candidate has no publication time.
    PublishedBy { cutoff: Timestamp, missing_time: MissingReleaseTime },
}

/// How a candidate measures against [`ReleaseAge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maturity {
    Mature,
    TooNew,
    Undated,
}

impl Candidate<'_> {
    fn is_stable(&self) -> bool {
        let has_prerelease = self.semver
            .as_ref()
            .is_some_and(|semver| !semver.pre_release.is_empty());
        !self.release.prerelease && !has_prerelease
    }

    // A lockfile version omits the leading v. Resolve duplicate tags consistently
    // with the stable release picked by an update to latest.
    fn preferred_duplicate(&self, other: &Self) -> bool {
        if self.semver != other.semver
            || !(is_two_part_tool_version(&self.version)
                || is_two_part_tool_version(&other.version))
        {
            return false;
        }
        if self.release.prerelease != other.release.prerelease {
            return !self.release.prerelease;
        }
        self.version == other.version && self.release.tag == self.version
    }

    /// How the release measures against `age`.
    #[must_use]
    pub fn maturity(&self, age: ReleaseAge) -> Maturity {
        let ReleaseAge::PublishedBy { cutoff, missing_time } = age else {
            return Maturity::Mature;
        };
        match (self.release.published_time(), missing_time) {
            (Some(published_at), _) if published_at <= cutoff => Maturity::Mature,
            (Some(_), _) => Maturity::TooNew,
            (None, MissingReleaseTime::Allow) => Maturity::Mature,
            (None, MissingReleaseTime::Reject) => Maturity::Undated,
        }
    }

    /// Whether `age` admits this candidate.
    #[must_use]
    pub fn is_allowed_by(&self, age: ReleaseAge) -> bool {
        match self.maturity(age) {
            Maturity::Mature => true,
            Maturity::TooNew | Maturity::Undated => false,
        }
    }
}

pub(crate) fn literal_version(selector: &str) -> Option<&str> {
    let literal = selector
        .strip_prefix('=')
        .unwrap_or(selector)
        .trim_start();
    let version = literal.strip_prefix('v').unwrap_or(literal);
    (is_two_part_tool_version(version) || Version::parse(literal).is_ok()).then_some(literal)
}

/// The candidate `selector` names: the newest version in a semver range, the
/// newest stable version for no selector or `latest`, or the release whose
/// tag or version is the selector.
#[must_use]
pub fn select<'c, 'a>(
    candidates: &'c [Candidate<'a>],
    selector: &str,
) -> Option<&'c Candidate<'a>> {
    let selector = selector.trim();
    if selector.is_empty() || selector == "latest" {
        return newest(candidates.iter().filter(|candidate| candidate.is_stable()));
    }
    let Some(tag) = literal_version(selector) else {
        return newest_in_range(candidates.iter(), selector)
            .or_else(|| by_name(candidates, selector, selector));
    };
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let named = by_name(candidates, tag, version);
    if is_two_part_tool_version(selector) {
        let Some(best) = newest_in_range(candidates.iter(), selector) else {
            return named;
        };
        return named
            .filter(|candidate| {
                candidate.semver == best.semver && !best.preferred_duplicate(candidate)
            })
            .or(Some(best));
    }
    if named.is_some() || is_two_part_tool_version(version) {
        return named;
    }
    // A full version pin may be on a later page than its two-part equivalent.
    let full_versions = candidates
        .iter()
        .filter(|candidate| !is_two_part_tool_version(&candidate.version));
    newest_in_range(full_versions, selector)
}

fn newest_in_range<'c, 'a>(
    candidates: impl Iterator<Item = &'c Candidate<'a>>,
    selector: &str,
) -> Option<&'c Candidate<'a>>
where
    'a: 'c,
{
    let range = Range::parse(selector).ok()?;
    let satisfies = |candidate: &&Candidate<'_>| {
        candidate.semver
            .as_ref()
            .is_some_and(|semver| semver.satisfies(&range))
    };
    newest(candidates.filter(satisfies))
}

fn by_name<'c, 'a>(
    candidates: &'c [Candidate<'a>],
    tag: &str,
    version: &str,
) -> Option<&'c Candidate<'a>> {
    if tag == version && is_two_part_tool_version(version) {
        return newest(
            candidates
                .iter()
                .filter(|candidate| candidate.version == version),
        );
    }
    candidates
        .iter()
        .find(|candidate| candidate.release.tag == tag)
        .or_else(|| {
            candidates
                .iter()
                .find(|candidate| candidate.version == version)
        })
}

/// The highest version, or the first candidate when none is a semver
/// version: releases are listed newest first.
fn newest<'c, 'a>(
    mut candidates: impl Iterator<Item = &'c Candidate<'a>>,
) -> Option<&'c Candidate<'a>>
where
    'a: 'c,
{
    let first = candidates.next()?;
    Some(candidates.fold(first, |best, candidate| {
        if candidate.semver > best.semver || candidate.preferred_duplicate(best) {
            candidate
        } else {
            best
        }
    }))
}

#[cfg(test)]
mod tests;
