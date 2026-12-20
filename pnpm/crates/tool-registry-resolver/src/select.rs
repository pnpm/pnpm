//! Choosing the release a selector names.

use jiff::Timestamp;
use node_semver::{
    Range,
    Version,
};
use pnpm_github_releases::Release;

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
    if is_two_part(version) {
        return Version::parse(format!("{version}.0")).ok();
    }
    Version::parse(version).ok()
}

pub(crate) fn is_two_part(version: &str) -> bool {
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    version
        .split_once('.')
        .is_some_and(|(major, minor)| numeric(major) && numeric(minor))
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
    let has_tag = |candidate: &&Candidate<'_>| candidate.release.tag == selector;
    let has_version = |candidate: &&Candidate<'_>| candidate.version == selector;
    let named = || {
        candidates
            .iter()
            .find(has_tag)
            .or_else(|| candidates.iter().find(has_version))
    };
    let exact = Version::parse(selector).is_ok();
    let in_range = Range::parse(selector)
        .ok()
        .and_then(|range| {
            let satisfies = |candidate: &&Candidate<'_>| {
                // A full version pin may be on a later page than its two-part equivalent.
                if exact && is_two_part(&candidate.version) {
                    return false;
                }
                candidate.semver
                    .as_ref()
                    .is_some_and(|semver| semver.satisfies(&range))
            };
            newest(candidates.iter().filter(satisfies))
        });
    if is_two_part(selector.strip_prefix('v').unwrap_or(selector))
        && let Some(literal) = named()
        && in_range.is_some_and(|best| best.semver == literal.semver)
    {
        return Some(literal);
    }
    in_range.or_else(named)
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
        if candidate.semver.is_some() && candidate.semver > best.semver { candidate } else { best }
    }))
}

#[cfg(test)]
mod tests;
