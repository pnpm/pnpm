use jiff::Timestamp;
use node_semver::Version;
use pnpm_resolving_resolver_base::{
    ResolutionPolicyOptions,
    parse_packument_timestamp,
};

use crate::{
    NodeResolver,
    NodeResolverError,
    resolve_node_version::{
        NodeRelease,
        fetch_node_releases,
        lowest_matching_version,
        pick_release,
    },
};

pub(super) struct SelectedRelease {
    pub version: String,
    pub published_at: Option<String>,
    pub immature: bool,
}

impl NodeResolver {
    pub(super) async fn select_release(
        &self,
        mirror: &str,
        selector: &str,
        policy: &ResolutionPolicyOptions,
    ) -> Result<Option<SelectedRelease>, NodeResolverError> {
        let mut releases = fetch_node_releases(&self.http_client, &self.auth_headers, Some(mirror))
            .await
            .map_err(NodeResolverError::FetchReleaseIndex)?;
        if policy.published_by.is_some()
            && Version::parse(selector).is_ok_and(|version| version.to_string() == selector)
        {
            let exact = selector.split('+').next();
            releases.retain(|row| row.version.split('+').next() == exact);
        }
        let admitted = pick_with_policy(&releases, selector, policy, self.ignore_missing_time);
        let immature = policy.published_by.is_some() && admitted.is_none();
        let Some(version) = admitted.or_else(|| lowest_matching_version(releases.iter(), selector))
        else {
            return Ok(None);
        };
        let published_at = releases
            .iter()
            .find(|row| row.version == version)
            .and_then(publication_time)
            .map(|timestamp| timestamp.to_string());
        if immature && published_at.is_none() {
            return Err(NodeResolverError::MissingReleaseDate { version });
        }
        if policy.published_by.is_some() && published_at.is_none() && !excluded(policy, &version) {
            static WARN_MISSING_DATE: std::sync::Once = std::sync::Once::new();
            WARN_MISSING_DATE.call_once(|| tracing::warn!(
                "The Node.js release index is missing a release date. Skipping minimumReleaseAge for undated versions.",
            ));
        }
        Ok(Some(SelectedRelease { version, published_at, immature }))
    }
}

fn pick_with_policy(
    releases: &[NodeRelease],
    selector: &str,
    policy: &ResolutionPolicyOptions,
    ignore_missing_time: bool,
) -> Option<String> {
    let Some(cutoff) = policy.published_by else { return pick_release(releases.iter(), selector) };
    let eligible = |cutoff| {
        releases
            .iter()
            .filter(move |row| {
                excluded(policy, &row.version)
                    || publication_time(row).is_some_and(|date| date <= cutoff)
                    || (ignore_missing_time && row.release_date().is_none())
            })
    };
    pick_release(eligible(cutoff), selector)
        .or_else(|| {
            let fallback = policy.fallback_published_by.filter(|later| *later > cutoff)?;
            lowest_matching_version(eligible(fallback), selector)
        })
}

fn excluded(policy: &ResolutionPolicyOptions, version: &str) -> bool {
    policy.published_by_exclude
        .as_ref()
        .is_some_and(|exclude| exclude.matches_version("node", version))
}

/// The index gives a UTC date. The last millisecond of that day keeps a
/// release published late in the day inside the full configured window.
fn publication_time(release: &NodeRelease) -> Option<Timestamp> {
    let date = release.release_date()?;
    let timestamp = parse_packument_timestamp(date)?;
    if date.len() == 10 {
        timestamp
            .checked_add(std::time::Duration::from_millis(86_399_999))
            .ok()
    } else {
        Some(timestamp)
    }
}
