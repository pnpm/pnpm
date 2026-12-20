//! Tracking the best candidate and ineligibility reasons across pages and tag lookups.

use node_semver::Range;
use pnpm_github_releases::Release;
use pnpm_tool_protocol::is_two_part_tool_version;

use super::{
    entry_error,
    locked::Locked,
    tags::literal_tag,
};
use crate::{
    entry::Entry,
    error::ToolResolverError,
    release::ReleaseError,
    select::{
        Candidate,
        Maturity,
        ReleaseAge,
        candidates,
        literal_version,
        select,
    },
    spec::ToolSpec,
};

/// Matches from the release or tag pages or the direct tag lookup.
#[derive(Default)]
pub(super) struct Paged {
    pub(super) selected: Option<(Release, String)>,
    /// A matching version that is newer than the cutoff allows.
    pub(super) too_new: Option<String>,
    /// A matching version without a publication time when the policy requires one.
    pub(super) undated: Option<String>,
    /// Whether the pages returned every release or tag of the repository.
    pub(super) is_complete: bool,
}

impl Paged {
    pub(super) fn lookup_selector<'a>(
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

    pub(super) fn finish_lookups(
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

    pub(super) fn finish_direct_fallback(
        self,
        spec: &ToolSpec<'_>,
        locked: Option<Locked<'_>>,
        direct_error: Option<ReleaseError>,
    ) -> Result<Self, ToolResolverError> {
        let Some(error) = direct_error else { return Ok(self) };
        if self.is_complete {
            return Ok(self);
        }
        let unambiguous_tag = locked.is_none()
            && self.selected
                .as_ref()
                .is_some_and(|(release, _)| release.tag == literal_tag(spec.selector));
        if unambiguous_tag || self.undated.is_some() {
            return Ok(self);
        }
        Err(ToolResolverError::Release(error))
    }

    pub(super) fn consider(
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
