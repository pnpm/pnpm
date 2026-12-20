//! Choosing the release a resolution records: the locked one, the newest
//! for an update to the latest, or the one the selector picks.

use jiff::Timestamp;
use pnpm_github_releases::Release;
use pnpm_resolving_resolver_base::{
    ResolveError,
    UpdateBehavior,
};

use pnpm_tool_protocol::is_two_part_tool_version;

use super::{
    ToolRegistryResolver,
    boxed,
    releases::repository_of,
};
use crate::{
    entry::Entry,
    error::ToolResolverError,
    select::{
        comparison_version,
        literal_version,
    },
    spec::ToolSpec,
};

impl ToolRegistryResolver {
    pub(super) async fn pick_release(
        &self,
        spec: ToolSpec<'_>,
        entry: &Entry,
        locked_version: Option<&str>,
        update: UpdateBehavior,
        cutoff: Option<Timestamp>,
    ) -> Result<(Release, String), ResolveError> {
        if let Some(locked_version) = locked_version {
            let version = locked_version
                .rsplit('@')
                .next()
                .unwrap_or(locked_version);
            let pin = locked_selector(spec, version, entry);
            let release_spec = ToolSpec { selector: pin.as_deref().unwrap_or(version), ..spec };
            let selected = self.release(&release_spec, entry, cutoff).await.map_err(boxed)?;
            if selected.1 != version {
                return Err(boxed(ToolResolverError::NoMatchingVersion {
                    name: spec.name.to_string(),
                    selector: version.to_string(),
                }));
            }
            return Ok(selected);
        }
        if update == UpdateBehavior::Latest {
            return self.latest_release(spec, entry, cutoff).await.map_err(boxed);
        }
        self.release(&spec, entry, cutoff).await.map_err(boxed)
    }

    /// The release an update to the latest moves `spec` to: the newest
    /// stable release, or the one the declared selector picks when the tool
    /// has no stable release or the selector picks a higher prerelease.
    async fn latest_release(
        &self,
        spec: ToolSpec<'_>,
        entry: &Entry,
        cutoff: Option<Timestamp>,
    ) -> Result<(Release, String), ToolResolverError> {
        let declares_selector = !spec.selector.is_empty() && spec.selector != "latest";
        let latest_spec = ToolSpec { selector: "latest", ..spec };
        let latest = match self.release(&latest_spec, entry, cutoff).await {
            Ok(latest) => latest,
            Err(
                ToolResolverError::NoMatchingVersion { .. }
                | ToolResolverError::NoMatureMatchingVersion { .. }
                | ToolResolverError::VersionRequired { .. },
            ) if declares_selector => return self.release(&spec, entry, cutoff).await,
            Err(error) => return Err(error),
        };
        if !(declares_selector && names_prerelease(spec.selector)) {
            return Ok(latest);
        }
        match self.release(&spec, entry, cutoff).await {
            Ok(declared) if is_higher_semver(&declared.1, &latest.1) => Ok(declared),
            Ok(_)
            | Err(
                ToolResolverError::NoMatchingVersion { .. }
                | ToolResolverError::NoMatureMatchingVersion { .. },
            ) => Ok(latest),
            Err(error) => Err(error),
        }
    }
}

fn locked_selector(spec: ToolSpec<'_>, version: &str, entry: &Entry) -> Option<String> {
    if !is_two_part_tool_version(version) {
        return None;
    }
    repository_of(entry)?;
    let tag = literal_version(spec.selector.trim())
        .filter(|tag| tag.strip_prefix('v') == Some(version))
        .unwrap_or(version);
    Some(format!("={tag}"))
}

/// Whether `selector` names a prerelease version, so it may pick a release
/// above the newest stable one. A tag such as `tool2-v3.0.0-rc.1` names the
/// version that follows its prefix.
pub(super) fn names_prerelease(selector: &str) -> bool {
    selector
        .split(|character: char| character.is_whitespace() || matches!(character, ',' | '|'))
        .filter_map(|token| token.split('+').next())
        .flat_map(version_starts)
        .any(is_prerelease)
}

/// Every suffix of `token` that starts a number: `2-v3.0.0` and `3.0.0` in
/// `tool2-v3.0.0`, and `3.0.0` in `release.3.0.0`.
fn version_starts(token: &str) -> impl Iterator<Item = &str> {
    token
        .char_indices()
        .filter_map(move |(index, character)| {
            let before = &token[..index];
            let continues_number = before.ends_with(|previous: char| previous.is_ascii_digit())
                || (before.ends_with('.')
                    && before[..before.len() - 1].ends_with(|previous: char| {
                        previous.is_ascii_digit()
                    }));
            (character.is_ascii_digit() && !continues_number).then(|| &token[index..])
        })
}

fn is_prerelease(version: &str) -> bool {
    version
        .parse::<node_semver::Version>()
        .is_ok_and(|version| !version.pre_release.is_empty())
}

fn is_higher_semver(candidate: &str, baseline: &str) -> bool {
    let (Some(candidate), Some(baseline)) =
        (comparison_version(candidate), comparison_version(baseline))
    else {
        return false;
    };
    candidate > baseline
}
