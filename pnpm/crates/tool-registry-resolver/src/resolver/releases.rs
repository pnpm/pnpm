//! Finding the release a request selects.

use std::sync::Arc;

use jiff::Timestamp;
use node_semver::Range;

use pnpm_github_releases::{
    PAGE_SIZE,
    Release,
};
use pnpm_lockfile::{
    LockfileResolution,
    PlatformAssetResolution,
    PlatformSelector,
    select_platform_variant,
};
use pnpm_tool_protocol::{
    ToolSource,
    is_two_part_tool_version,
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
    variants::downloads_for,
};

#[derive(Clone, Copy)]
pub(super) struct Locked<'a> {
    version: &'a str,
    variants: &'a [PlatformAssetResolution],
}

impl<'a> Locked<'a> {
    pub(super) fn new(resolution: &'a LockfileResolution, version: &'a str) -> Self {
        let version = version
            .rsplit('@')
            .next()
            .unwrap_or(version);
        let variants = match resolution {
            LockfileResolution::Variations(variants) if is_two_part_tool_version(version) => {
                variants.variants.as_slice()
            }
            _ => &[],
        };
        Self { version, variants }
    }

    fn targets(self) -> Vec<PlatformSelector> {
        self.variants
            .iter()
            .flat_map(|variant| &variant.targets)
            .map(|target| PlatformSelector {
                os: target.os.clone(),
                cpu: target.cpu.clone(),
                libc: target.libc.clone(),
            })
            .collect()
    }

    fn matches_assets(self, release: &Release) -> bool {
        self.variants
            .iter()
            .all(|variant| {
                let LockfileResolution::Binary(binary) = &variant.resolution else {
                    return false;
                };
                release.assets
                    .iter()
                    .any(|asset| asset.url == binary.url)
            })
    }

    fn matches_downloads(
        self,
        spec: &ToolSpec<'_>,
        entry: &Entry,
        release: &Release,
        targets: &[PlatformSelector],
    ) -> Result<bool, ToolResolverError> {
        if spec.source == ToolSource::GitHubRelease {
            return Ok(self.matches_assets(release));
        }
        let entry = entry.for_version(&release.tag).map_err(|reason| entry_error(spec, reason))?;
        // Installation reports asset errors for the selected release.
        let Ok(downloads) = downloads_for(&entry, release, &super::result::host(), Some(targets))
        else {
            return Ok(false);
        };
        Ok(targets
            .iter()
            .all(|target| {
                let Some(variant) = select_platform_variant(self.variants, target) else {
                    return false;
                };
                let LockfileResolution::Binary(binary) = &variant.resolution else { return false };
                downloads
                    .iter()
                    .any(|download| download.url == binary.url && download.is_for(target))
            }))
    }

    fn retain_matches(
        self,
        found: &mut Vec<Candidate<'_>>,
        spec: &ToolSpec<'_>,
        entry: &Entry,
    ) -> Result<(), ToolResolverError> {
        found.retain(|candidate| candidate.version == self.version);
        if found.len() < 2 || self.variants.is_empty() {
            return Ok(());
        }
        let targets = self.targets();
        let mut matching = Vec::new();
        for candidate in found.iter() {
            if self.matches_downloads(spec, entry, candidate.release, &targets)? {
                matching.push(candidate.clone());
            }
        }
        if !matching.is_empty() {
            *found = matching;
        }
        Ok(())
    }
}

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
        let tags = exact_tags(entry, selector);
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

fn tag_version(selector: &str) -> Option<&str> {
    let literal = literal_version(selector)?;
    Some(
        literal
            .strip_prefix('v')
            .filter(|version| is_two_part_tool_version(version))
            .unwrap_or(literal),
    )
}

fn is_tag_path(tag: &str) -> bool {
    let is_addressable = |character: char| {
        character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '+' | '@' | '/')
    };
    tag.chars().all(is_addressable)
        && tag
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}

/// The tags an exact version or a tag name can have in the entry's
/// repository. None for a range, which no single tag answers.
pub(super) fn exact_tags(entry: &Entry, selector: &str) -> Vec<String> {
    let literal = tag_version(selector);
    let is_range = literal.is_none() && Range::parse(selector).is_ok();
    let selector = literal.unwrap_or(selector);
    if is_range || selector == "latest" || !is_tag_path(selector) {
        return Vec::new();
    }
    let named = entry
        .version_prefixes()
        .into_iter()
        .flat_map(|prefix| prefixed_tags(prefix, selector));
    let direct = std::iter::once(selector.to_string());
    let ordered: Vec<String> = if selector.starts_with(|character: char| character.is_ascii_digit())
    {
        named.chain(direct).collect()
    } else {
        direct.chain(named).collect()
    };
    let mut tags = Vec::new();
    for tag in ordered {
        if is_tag_path(&tag) && tag_rule_may_match(entry, &tag) && !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    tags
}

fn tag_rule_may_match(entry: &Entry, tag: &str) -> bool {
    match entry.tag_rule(tag) {
        Ok(None) => false,
        Ok(Some(_)) | Err(_) => true,
    }
}
fn prefixed_tags(prefix: &str, selector: &str) -> Vec<String> {
    let plain = format!("{prefix}{selector}");
    if selector.starts_with('v') {
        return vec![plain];
    }
    let with_v = format!("{prefix}v{selector}");
    if selector.starts_with(|character: char| character.is_ascii_digit()) {
        vec![with_v, plain]
    } else {
        vec![plain, with_v]
    }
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
