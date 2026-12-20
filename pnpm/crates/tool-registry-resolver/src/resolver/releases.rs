//! Finding the release a request selects.

pub(super) use self::{
    locked::Locked,
    tags::exact_tags,
};

use std::sync::Arc;

use jiff::Timestamp;
use node_semver::Range;

use pnpm_github_releases::{
    PAGE_SIZE,
    Release,
};
use pnpm_tool_protocol::is_two_part_tool_version;

use self::tags::{
    prefer_literal_tag,
    tag_version,
};
use super::{
    MAX_PAGES,
    ToolRegistryResolver,
};
use crate::{
    entry::{
        Entry,
        VersionSource,
    },
    error::ToolResolverError,
    release::ReleaseError,
    select::{
        Candidate,
        Maturity,
        MissingReleaseTime,
        ReleaseAge,
        candidates,
        literal_version,
        select,
    },
    spec::ToolSpec,
};

mod locked;
mod tags;

/// Matches from the release or tag pages or the direct tag lookup.
#[derive(Default)]
struct Paged {
    selected: Option<(Release, String)>,
    /// A matching version that is newer than the cutoff allows.
    too_new: Option<String>,
    /// A matching version without a publication time when the policy requires one.
    undated: Option<String>,
}

impl Paged {
    fn lookup_selector<'a>(
        &'a self,
        spec: &ToolSpec<'a>,
        locked: Option<Locked<'a>>,
    ) -> Option<&'a str> {
        let Some((release, version)) = &self.selected else {
            return Some(locked.map(|locked| locked.version).unwrap_or(spec.selector));
        };
        if is_two_part_tool_version(version) {
            return Some(version);
        }
        // A range may also match a stable two-part tag on a later page.
        let range = is_two_part_tool_version(spec.selector)
            || (literal_version(spec.selector).is_none() && Range::parse(spec.selector).is_ok());
        if release.prerelease && locked.is_none() && range {
            return version.strip_suffix(".0").filter(|minor| is_two_part_tool_version(minor));
        }
        None
    }

    fn finish_lookups(
        self,
        failure: Option<ReleaseError>,
        locked: Option<Locked<'_>>,
    ) -> Result<Self, ToolResolverError> {
        // A lockfile version alone cannot distinguish the two tags' downloads.
        if let Some(error) = failure
            && (locked.is_some() || self.selected.is_none())
        {
            return Err(ToolResolverError::Release(error));
        }
        Ok(self)
    }

    fn consider(
        &mut self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        releases: &[Release],
        age: ReleaseAge,
        locked: Option<Locked<'_>>,
    ) -> Result<(), ToolResolverError> {
        let mut found = candidates(entry, releases).map_err(|reason| entry_error(spec, reason))?;
        if let Some(locked) = locked {
            locked.retain_matches(&mut found, spec, entry)?;
        }
        let eligible: Vec<_> = found
            .iter()
            .filter(|candidate| candidate.is_allowed_by(age))
            .cloned()
            .collect();
        if let Some(candidate) = preferred(&eligible, spec, locked) {
            self.selected = Some((candidate.release.clone(), candidate.version.clone()));
        } else if let Some(candidate) = preferred(&found, spec, locked) {
            self.record_ineligible(candidate, age);
        }
        Ok(())
    }

    fn record_ineligible(&mut self, candidate: &Candidate<'_>, age: ReleaseAge) {
        match candidate.maturity(age) {
            Maturity::TooNew => {
                self.too_new.get_or_insert_with(|| candidate.version.clone());
            }
            Maturity::Undated => {
                self.undated.get_or_insert_with(|| candidate.version.clone());
            }
            Maturity::Mature => {}
        }
    }
}

// Among tags sharing a locked version, prefer the original selector's choice.
// A publisher can mark a locked release as a prerelease after installation.
fn preferred<'c, 'a>(
    found: &'c [Candidate<'a>],
    spec: &ToolSpec<'_>,
    locked: Option<Locked<'_>>,
) -> Option<&'c Candidate<'a>> {
    select(found, spec.selector).or_else(|| locked.and_then(|locked| select(found, locked.version)))
}

impl ToolRegistryResolver {
    /// The release `spec` selects and the version it is recorded as.
    pub(super) async fn release(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        cutoff: Option<Timestamp>,
    ) -> Result<(Release, String), ToolResolverError> {
        self.release_matching(spec, entry, cutoff, None).await
    }

    pub(super) async fn release_matching(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        cutoff: Option<Timestamp>,
        locked: Option<Locked<'_>>,
    ) -> Result<(Release, String), ToolResolverError> {
        let lookup = ToolSpec {
            selector: locked.map(|locked| locked.version).unwrap_or(spec.selector),
            ..*spec
        };
        let age = self.release_age(cutoff);
        let Some(repository) = repository_of(entry) else {
            return unlisted_release(&lookup, age);
        };
        self.repository_release(spec, entry, (&repository, age), locked).await
    }

    async fn repository_release(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (repository, age): (&str, ReleaseAge),
        locked: Option<Locked<'_>>,
    ) -> Result<(Release, String), ToolResolverError> {
        let lookup = locked.map(|locked| locked.version).unwrap_or(spec.selector);
        let name = spec.name.to_string();
        let selector = if lookup.is_empty() { "latest" } else { lookup }.to_string();
        let source = entry.version_source();
        let paged = self.lookup_repository(spec, entry, (source, repository, age), locked).await?;
        if let Some(selected) = paged.selected {
            return Ok(selected);
        }
        if let Some(version) = paged.too_new {
            return Err(ToolResolverError::NoMatureMatchingVersion { name, version, selector });
        }
        if let Some(version) = paged.undated {
            return Err(ToolResolverError::MissingReleaseTime { name, version, selector });
        }
        Err(ToolResolverError::NoMatchingVersion { name, selector })
    }

    async fn lookup_repository(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (source, repository, age): (VersionSource, &str, ReleaseAge),
        locked: Option<Locked<'_>>,
    ) -> Result<Paged, ToolResolverError> {
        let direct_first = match source {
            VersionSource::GithubTag => {
                locked.is_some() || !is_two_part_tool_version(spec.selector.trim())
            }
            VersionSource::GithubRelease => false,
        };
        if direct_first {
            let direct = self.tagged_release(
                spec,
                entry,
                (source, repository, age),
                locked,
                Paged::default(),
            )
            .await?;
            if direct.selected.is_some() || direct.undated.is_some() {
                return Ok(direct);
            }
        }
        self.paged_release(spec, entry, (source, repository, age), locked).await
    }

    pub(super) async fn releases_page(
        &self,
        repository: &str,
        page: usize,
    ) -> Result<Arc<Vec<Release>>, ToolResolverError> {
        self.version_page(VersionSource::GithubRelease, repository, page).await
    }

    async fn version_page(
        &self,
        source: VersionSource,
        repository: &str,
        page: usize,
    ) -> Result<Arc<Vec<Release>>, ToolResolverError> {
        self.cache.release_pages.get_or_try_init(
            (source, repository.to_string(), page),
            || async move {
                let response = match source {
                    VersionSource::GithubRelease => {
                        self.github.releases(&self.http_client, repository, page).await
                    }
                    VersionSource::GithubTag => {
                        self.github.tags(&self.http_client, repository, page).await
                    }
                };
                response.map_err(ReleaseError::from).map_err(ToolResolverError::Release)
            },
        )
        .await
    }

    async fn version_by_tag(
        &self,
        source: VersionSource,
        repository: &str,
        tag: &str,
    ) -> Result<Arc<Option<Release>>, ToolResolverError> {
        self.cache.releases_by_tag.get_or_try_init(
            (source, repository.to_string(), tag.to_string()),
            || async move {
                let response = match source {
                    VersionSource::GithubRelease => {
                        self.github.release_by_tag(&self.http_client, repository, tag).await
                    }
                    VersionSource::GithubTag => {
                        self.github.tag_by_name(&self.http_client, repository, tag).await
                    }
                };
                response.map_err(ReleaseError::from).map_err(ToolResolverError::Release)
            },
        )
        .await
    }

    /// Search the versions page by page, newest first, and stop at the first
    /// page that holds a match: each page is a request, and GitHub allows
    /// few of them without a credential.
    async fn paged_release(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (source, repository, age): (VersionSource, &str, ReleaseAge),
        locked: Option<Locked<'_>>,
    ) -> Result<Paged, ToolResolverError> {
        let mut paged = Paged::default();
        for page in 1..=MAX_PAGES {
            let releases = self.version_page(source, repository, page).await?;
            paged.consider(spec, entry, &releases, age, locked)?;
            if releases.len() < PAGE_SIZE {
                return Ok(paged);
            }
            if paged.selected.is_some() {
                break;
            }
            // GitHub tags carry no publication time, so later pages cannot date an undated match.
            match source {
                VersionSource::GithubTag if paged.undated.is_some() => return Ok(paged),
                VersionSource::GithubTag | VersionSource::GithubRelease => {}
            }
        }
        self.tagged_release(spec, entry, (source, repository, age), locked, paged).await
    }

    /// The release or tag an exact selector names, asked for directly. A
    /// repository can have more releases or tags than the pages hold.
    async fn tagged_release(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (source, repository, age): (VersionSource, &str, ReleaseAge),
        locked: Option<Locked<'_>>,
        mut paged: Paged,
    ) -> Result<Paged, ToolResolverError> {
        let Some(selector) = paged.lookup_selector(spec, locked) else { return Ok(paged) };
        let mut tags = exact_tags(entry, selector);
        match source {
            VersionSource::GithubTag => prefer_literal_tag(&mut tags, spec.selector),
            VersionSource::GithubRelease => {}
        }
        if tag_version(selector).is_some_and(is_two_part_tool_version) {
            let mut releases: Vec<_> = paged.selected
                .take()
                .map(|(release, _)| release)
                .into_iter()
                .collect();
            let failure = self.alternate_tags((source, repository), tags, &mut releases).await?;
            paged.consider(spec, entry, &releases, age, locked)?;
            return paged.finish_lookups(failure, locked);
        }
        for tag in tags {
            let release = self.version_by_tag(source, repository, &tag).await?;
            let Some(release) = release.as_ref() else { continue };
            paged.consider(spec, entry, std::slice::from_ref(release), age, locked)?;
            if paged.selected.is_some() {
                return Ok(paged);
            }
            match source {
                VersionSource::GithubTag if paged.undated.is_some() => return Ok(paged),
                VersionSource::GithubTag | VersionSource::GithubRelease => {}
            }
        }
        Ok(paged)
    }

    async fn alternate_tags(
        &self,
        (source, repository): (VersionSource, &str),
        tags: Vec<String>,
        releases: &mut Vec<Release>,
    ) -> Result<Option<ReleaseError>, ToolResolverError> {
        let mut failure = None;
        for tag in tags {
            if releases
                .iter()
                .any(|release| release.tag == tag)
            {
                continue;
            }
            match self.version_by_tag(source, repository, &tag).await {
                Ok(found) => releases.extend(found.iter().cloned()),
                Err(ToolResolverError::Release(
                    error @ (ReleaseError::Network { .. } | ReleaseError::StatusNotOk { .. }),
                )) => {
                    failure.get_or_insert(error);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(failure)
    }
}

fn entry_error(spec: &ToolSpec<'_>, reason: crate::entry::EntryError) -> ToolResolverError {
    ToolResolverError::Entry { name: spec.name.to_string(), reason }
}

/// The repository whose releases or tags are the tool's versions.
fn repository_of(entry: &Entry) -> Option<String> {
    Some(format!("{}/{}", entry.text("repo_owner")?, entry.text("repo_name")?))
}

/// A tool without a repository has no list of versions, so its selector is
/// its version.
fn unlisted_release(
    spec: &ToolSpec<'_>,
    age: ReleaseAge,
) -> Result<(Release, String), ToolResolverError> {
    let is_exact = !spec.selector.is_empty()
        && spec.selector != "latest"
        && spec.selector
            .chars()
            .all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '+')
            });
    if !is_exact {
        return Err(ToolResolverError::VersionRequired { name: spec.name.to_string() });
    }
    let version = spec.selector
        .strip_prefix('v')
        .unwrap_or(spec.selector)
        .to_string();
    match age {
        ReleaseAge::PublishedBy {
            missing_time: MissingReleaseTime::Reject,
            ..
        } => {
            return Err(ToolResolverError::MissingReleaseTime {
                name: spec.name.to_string(),
                version,
                selector: spec.selector.to_string(),
            });
        }
        ReleaseAge::Any
        | ReleaseAge::PublishedBy {
            missing_time: MissingReleaseTime::Allow,
            ..
        } => {}
    }
    let release = Release {
        tag: spec.selector.to_string(),
        published_at: None,
        prerelease: false,
        draft: false,
        assets: Vec::new(),
    };
    Ok((release, version))
}

#[cfg(test)]
mod tests;
