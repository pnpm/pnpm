//! Matching candidate releases against a locked lockfile entry.

use pnpm_github_releases::Release;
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

use super::entry_error;
use crate::{
    entry::Entry,
    error::ToolResolverError,
    select::Candidate,
    spec::ToolSpec,
    variants::downloads_for,
};

#[derive(Clone, Copy)]
pub(in crate::resolver) struct Locked<'a> {
    pub(super) version: &'a str,
    variants: &'a [PlatformAssetResolution],
}

impl<'a> Locked<'a> {
    pub(in crate::resolver) fn new(resolution: &'a LockfileResolution, version: &'a str) -> Self {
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
        let Ok(downloads) =
            downloads_for(&entry, release, &crate::resolver::result::host(), Some(targets))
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

    pub(super) fn retain_matches(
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
