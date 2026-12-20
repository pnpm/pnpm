//! Finding the release a request selects.

use std::sync::Arc;

use jiff::Timestamp;
use node_semver::Range;

use pnpm_github_releases::{
    PAGE_SIZE,
    Release,
};

use super::{
    MAX_PAGES,
    ToolRegistryResolver,
};
use crate::{
    entry::Entry,
    error::ToolResolverError,
    release::ReleaseError,
    select::{
        candidates,
        literal_version,
        select,
    },
    spec::ToolSpec,
};

/// What the newest pages of a repository's releases hold for a selector.
struct Paged {
    selected: Option<(Release, String)>,
    /// A matching version that is newer than the cutoff allows.
    too_new: Option<String>,
    /// Whether the pages held every release of the repository.
    is_complete: bool,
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
        locked_version: Option<&str>,
    ) -> Result<(Release, String), ToolResolverError> {
        let lookup = ToolSpec { selector: locked_version.unwrap_or(spec.selector), ..*spec };
        let name = spec.name.to_string();
        let selector =
            if lookup.selector.is_empty() { "latest" } else { lookup.selector }.to_string();
        let Some(repository) = repository_of(entry) else {
            return unlisted_release(&lookup);
        };
        let paged = self.paged_release(spec, entry, (&repository, cutoff), locked_version).await?;
        if let Some(selected) = paged.selected {
            return Ok(selected);
        }
        if let Some(version) = paged.too_new {
            return Err(ToolResolverError::NoMatureMatchingVersion { name, version, selector });
        }
        let tagged = if paged.is_complete {
            None
        } else {
            self.tagged_release(&lookup, entry, (&repository, cutoff)).await?
                .filter(|(_, version)| locked_version.is_none_or(|locked| version == locked))
        };
        tagged.ok_or(ToolResolverError::NoMatchingVersion { name, selector })
    }

    pub(super) async fn releases_page(
        &self,
        repository: &str,
        page: usize,
    ) -> Result<Arc<Vec<Release>>, ToolResolverError> {
        self.cache.release_pages.get_or_try_init((repository.to_string(), page), || async move {
            self.github
                .releases(&self.http_client, repository, page)
                .await
                .map_err(ReleaseError::from)
                .map_err(ToolResolverError::Release)
        })
        .await
    }

    async fn release_by_tag(
        &self,
        repository: &str,
        tag: &str,
    ) -> Result<Arc<Option<Release>>, ToolResolverError> {
        self.cache.releases_by_tag.get_or_try_init(
            (repository.to_string(), tag.to_string()),
            || async move {
                self.github
                    .release_by_tag(&self.http_client, repository, tag)
                    .await
                    .map_err(ReleaseError::from)
                    .map_err(ToolResolverError::Release)
            },
        )
        .await
    }

    /// Search the releases page by page, newest first, and stop at the first
    /// page that holds a match: each page is a request, and GitHub allows
    /// few of them without a credential.
    async fn paged_release(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (repository, cutoff): (&str, Option<Timestamp>),
        locked_version: Option<&str>,
    ) -> Result<Paged, ToolResolverError> {
        let mut paged = Paged { selected: None, too_new: None, is_complete: false };
        for page in 1..=MAX_PAGES {
            let releases = self.releases_page(repository, page).await?;
            let mut found =
                candidates(entry, &releases).map_err(|reason| entry_error(spec, reason))?;
            // Different tags can share a lockfile version. Keep the original selector's
            // preference among them when refreshing platform downloads.
            if let Some(version) = locked_version {
                found.retain(|candidate| candidate.version == version);
            }
            let published: Vec<_> = found
                .iter()
                .filter(|candidate| candidate.is_published_by(cutoff))
                .cloned()
                .collect();
            if let Some(candidate) = select(&published, spec.selector) {
                paged.selected = Some((candidate.release.clone(), candidate.version.clone()));
                return Ok(paged);
            }
            paged.too_new = paged.too_new.or_else(|| {
                select(&found, spec.selector).map(|candidate| candidate.version.clone())
            });
            if releases.len() < PAGE_SIZE {
                paged.is_complete = true;
                break;
            }
        }
        Ok(paged)
    }

    /// The release an exact selector names, asked for by its tag. A
    /// repository can have more releases than the pages hold.
    async fn tagged_release(
        &self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        (repository, cutoff): (&str, Option<Timestamp>),
    ) -> Result<Option<(Release, String)>, ToolResolverError> {
        for tag in exact_tags(entry, spec.selector) {
            let release = self.release_by_tag(repository, &tag).await?;
            let releases: Vec<Release> = release
                .as_ref()
                .clone()
                .into_iter()
                .collect();
            let found = candidates(entry, &releases).map_err(|reason| entry_error(spec, reason))?;
            let Some(candidate) = select(&found, spec.selector) else {
                continue;
            };
            if !candidate.is_published_by(cutoff) {
                return Err(ToolResolverError::NoMatureMatchingVersion {
                    name: spec.name.to_string(),
                    version: candidate.version.clone(),
                    selector: spec.selector.to_string(),
                });
            }
            return Ok(Some((candidate.release.clone(), candidate.version.clone())));
        }
        Ok(None)
    }
}

fn entry_error(spec: &ToolSpec<'_>, reason: crate::entry::EntryError) -> ToolResolverError {
    ToolResolverError::Entry { name: spec.name.to_string(), reason }
}

/// The tags an exact version or a tag name can have in the entry's
/// repository. None for a range, which no single tag answers.
fn exact_tags(entry: &Entry, selector: &str) -> Vec<String> {
    let literal = literal_version(selector);
    let is_range = literal.is_none() && Range::parse(selector).is_ok();
    let selector = literal.unwrap_or(selector);
    let is_addressable = |character: char| {
        character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '+' | '@' | '/')
    };
    if is_range || matches!(selector, "" | "latest") || !selector.chars().all(is_addressable) {
        return Vec::new();
    }
    let named = entry
        .version_prefixes()
        .into_iter()
        .flat_map(|prefix| {
            let with_v = (!selector.starts_with('v')).then(|| format!("{prefix}v{selector}"));
            with_v
                .into_iter()
                .chain([format!("{prefix}{selector}")])
        });
    let mut tags = Vec::new();
    for tag in named.chain([selector.to_string()]) {
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    tags
}

/// The repository whose releases are the tool's versions.
fn repository_of(entry: &Entry) -> Option<String> {
    Some(format!("{}/{}", entry.text("repo_owner")?, entry.text("repo_name")?))
}

/// A tool without a repository has no list of versions, so its selector is
/// its version.
fn unlisted_release(spec: &ToolSpec<'_>) -> Result<(Release, String), ToolResolverError> {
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
    let release = Release {
        tag: spec.selector.to_string(),
        published_at: None,
        prerelease: false,
        draft: false,
        assets: Vec::new(),
    };
    let version = spec.selector
        .strip_prefix('v')
        .unwrap_or(spec.selector)
        .to_string();
    Ok((release, version))
}
