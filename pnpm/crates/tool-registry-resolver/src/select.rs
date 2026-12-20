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

    /// Whether the release was published by `cutoff`. A release without a
    /// publication time counts as published.
    #[must_use]
    pub fn is_published_by(&self, cutoff: Option<Timestamp>) -> bool {
        match (self.release.published_time(), cutoff) {
            (Some(published_at), Some(cutoff)) => published_at <= cutoff,
            _ => true,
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
