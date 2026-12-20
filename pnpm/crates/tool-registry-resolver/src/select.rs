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
    if let Some((major, minor)) = version.split_once('.')
        && major.bytes().all(|byte| byte.is_ascii_digit())
        && minor.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Version::parse(format!("{version}.0")).ok();
    }
    Version::parse(version).ok()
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
    // max_by_key takes the last tie. Releases arrive newest first.
    let oldest_first = candidates.iter().rev();
    if selector.is_empty() || selector == "latest" {
        return oldest_first
            .filter(|candidate| candidate.is_stable())
            .max_by_key(|candidate| candidate.semver.as_ref());
    }
    let has_tag = |candidate: &&Candidate<'_>| candidate.release.tag == selector;
    let has_version = |candidate: &&Candidate<'_>| candidate.version == selector;
    let in_range = Range::parse(selector)
        .ok()
        .and_then(|range| {
            let satisfies = |candidate: &&Candidate<'_>| {
                candidate.semver
                    .as_ref()
                    .is_some_and(|semver| semver.satisfies(&range))
            };
            // Equal versions can have different tags, such as v1.2 and v1.2.0.
            oldest_first
                .filter(satisfies)
                .max_by_key(|candidate| {
                    (candidate.semver.as_ref(), has_tag(candidate), has_version(candidate))
                })
        });
    in_range
        .or_else(|| candidates.iter().find(has_tag))
        .or_else(|| candidates.iter().find(has_version))
}

#[cfg(test)]
mod tests;
