//! Finding the release a request selects.

pub(super) use self::{
    locked::Locked,
    tags::exact_tags,
};

use std::sync::Arc;

use jiff::Timestamp;

use pnpm_github_releases::{
    PAGE_SIZE,
    Release,
};
use pnpm_lockfile::PlatformSelector;
use pnpm_tool_protocol::is_two_part_tool_version;

use self::{
    paged::Paged,
    tags::{
        prefer_literal_tag,
        tag_version,
    },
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
        MissingReleaseTime,
        ReleaseAge,
        candidates,
    },
    spec::ToolSpec,
    variants::needs_release_assets,
};

mod locked;
mod paged;
mod tags;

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
        let mut direct_error = None;
        if direct_first {
            match self.tagged_release(
                spec,
                entry,
                (source, repository, age),
                locked,
                Paged::default(),
            )
            .await
            {
                Ok(direct) if direct.selected.is_some() || direct.undated.is_some() => {
                    return Ok(direct);
                }
                Ok(_) => {}
                Err(ToolResolverError::Release(
                    error @ (ReleaseError::Network { .. } | ReleaseError::StatusNotOk { .. }),
                )) => direct_error = Some(error),
                Err(error) => return Err(error),
            }
        }
        let paged = self.paged_release(spec, entry, (source, repository, age), locked).await?;
        paged.finish_direct_fallback(spec, locked, direct_error)
    }

    /// Populate GitHub Release assets for a tag-discovered release when any
    /// resolved platform target downloads from `type: github_release`.
    pub(super) async fn hydrate_release_assets(
        &self,
        source: VersionSource,
        entry: &Entry,
        release: &mut Release,
        resolve: Option<&[PlatformSelector]>,
    ) -> Result<(), ToolResolverError> {
        match source {
            VersionSource::GithubRelease => return Ok(()),
            VersionSource::GithubTag => {}
        }
        if !release.assets.is_empty() || !needs_release_assets(entry, resolve) {
            return Ok(());
        }
        let Some(repository) = repository_of(entry) else {
            return Ok(());
        };
        if let Some(full) = self
            .version_by_tag(VersionSource::GithubRelease, &repository, &release.tag)
            .await?
            .as_ref()
        {
            release.assets.clone_from(&full.assets);
        }
        Ok(())
    }

    async fn hydrate_locked_assets(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (source, age): (VersionSource, ReleaseAge),
        locked: Option<Locked<'_>>,
        releases: &mut [Release],
    ) -> Result<(), ToolResolverError> {
        match (source, age) {
            (VersionSource::GithubRelease, _)
            | (
                VersionSource::GithubTag,
                ReleaseAge::PublishedBy {
                    missing_time: MissingReleaseTime::Reject,
                    ..
                },
            ) => return Ok(()),
            (
                VersionSource::GithubTag,
                ReleaseAge::Any
                | ReleaseAge::PublishedBy {
                    missing_time: MissingReleaseTime::Allow,
                    ..
                },
            ) => {}
        }
        let Some(locked) = locked.filter(|locked| locked.has_variants()) else {
            return Ok(());
        };
        let matching_tags: Vec<String> = candidates(entry, releases)
            .map_err(|reason| entry_error(spec, reason))?
            .into_iter()
            .filter(|candidate| candidate.version == locked.version)
            .map(|candidate| candidate.release.tag.clone())
            .collect();
        if matching_tags.len() < 2 {
            return Ok(());
        }
        let targets = locked.targets();
        for release in releases.iter_mut() {
            if !matching_tags.contains(&release.tag) {
                continue;
            }
            let versioned =
                entry.for_version(&release.tag).map_err(|reason| entry_error(spec, reason))?;
            self.hydrate_release_assets(source, &versioned, release, Some(&targets)).await?;
        }
        Ok(())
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
                        self.github.api.releases(&self.http_client, repository, page).await
                    }
                    VersionSource::GithubTag => {
                        self.github.api.tags(&self.http_client, repository, page).await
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
                        self.github.api.release_by_tag(&self.http_client, repository, tag).await
                    }
                    VersionSource::GithubTag => {
                        self.github.api.tag_by_name(&self.http_client, repository, tag).await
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
            self.consider_page(&mut paged, spec, entry, (source, age), locked, &releases).await?;
            if releases.len() < PAGE_SIZE {
                paged.is_complete = true;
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

    async fn consider_page(
        &self,
        paged: &mut Paged,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (source, age): (VersionSource, ReleaseAge),
        locked: Option<Locked<'_>>,
        page_releases: &[Release],
    ) -> Result<(), ToolResolverError> {
        let mut hydrated;
        let releases = match source {
            VersionSource::GithubTag if locked.is_some_and(Locked::has_variants) => {
                hydrated = page_releases.to_vec();
                self.hydrate_locked_assets(spec, entry, (source, age), locked, &mut hydrated)
                    .await?;
                hydrated.as_slice()
            }
            VersionSource::GithubTag | VersionSource::GithubRelease => page_releases,
        };
        paged.consider(spec, entry, releases, age, locked)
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
        let compare_all = match source {
            VersionSource::GithubTag => {
                prefer_literal_tag(&mut tags, spec.selector);
                locked.is_some() || tag_version(selector).is_some_and(is_two_part_tool_version)
            }
            VersionSource::GithubRelease => {
                tag_version(selector).is_some_and(is_two_part_tool_version)
            }
        };
        if compare_all {
            let mut releases: Vec<_> = paged.selected
                .take()
                .map(|(release, _)| release)
                .into_iter()
                .collect();
            let failure = self.alternate_tags((source, repository), tags, &mut releases).await?;
            self.hydrate_locked_assets(spec, entry, (source, age), locked, &mut releases).await?;
            paged.consider(spec, entry, &releases, age, locked)?;
            return paged.finish_lookups(failure, locked);
        }
        self.first_matching_tag(spec, entry, (source, repository, age), locked, (tags, paged)).await
    }

    async fn first_matching_tag(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (source, repository, age): (VersionSource, &str, ReleaseAge),
        locked: Option<Locked<'_>>,
        (tags, mut paged): (Vec<String>, Paged),
    ) -> Result<Paged, ToolResolverError> {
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
