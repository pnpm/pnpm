use super::DistStats;
use crate::{
    TrustEvidence,
    TrustHistory,
    lookup_context::{
        AbbreviatedMetaProjection,
        ProjectedArtifact,
        ProjectedTrust,
        PublishedAtTimeMap,
        RegistryArtifact,
        RegistryArtifactHistory,
        TrustHistoryProjection,
        VersionProjection,
    },
    trust_checks::get_policy_trust_evidence,
};
use pnpm_registry::Package;
use serde_json::Value as JsonValue;
use std::{
    collections::HashMap,
    sync::Arc,
};

/// Project a packument to what [`fail_if_trust_downgraded`] reads from it.
///
/// The walk leaves `meta`'s hydration cache alone: `meta` may be the
/// resolver's shared packument, which lives for the whole install. A
/// version the policy-field decoder rejects falls back to the trust-only
/// reader the packument's own [`TrustHistory`] uses, so only a version whose
/// trust fields do not decode is [`ProjectedTrust::Undecodable`].
///
/// [`fail_if_trust_downgraded`]: crate::trust_checks::fail_if_trust_downgraded
pub(super) fn project_trust_meta(meta: &Package) -> TrustHistoryProjection {
    let time = meta.time.as_deref().map(project_publish_times);
    let mut decoded: HashMap<&String, Option<TrustEvidence>> = meta.versions
        .iter_policy_fields()
        .map(|(version, fields)| (version, get_policy_trust_evidence(&fields)))
        .collect();
    let evidence = meta.versions
        .keys()
        .map(|version| {
            let trust = decoded
                .remove(version)
                .or_else(|| TrustHistory::prior_evidence(meta, version))
                .map_or(ProjectedTrust::Undecodable, ProjectedTrust::Decoded);
            (version.clone(), trust)
        })
        .collect();
    TrustHistoryProjection { name: meta.name.clone(), time, evidence }
}

impl TrustHistory for TrustHistoryProjection {
    fn package_name(&self) -> &str {
        &self.name
    }

    fn has_publish_times(&self) -> bool {
        self.time.is_some()
    }

    fn published_at(&self, version: &str) -> Option<&str> {
        self.time
            .as_ref()?
            .get(version)
            .map(String::as_str)
    }

    fn versions(&self) -> impl Iterator<Item = &str> {
        self.evidence.iter().map(|(version, _)| version.as_str())
    }

    fn version_evidence(&self, version: &str) -> Option<Option<TrustEvidence>> {
        let index = self.evidence
            .binary_search_by(|(candidate, _)| candidate.as_str().cmp(version))
            .ok()?;
        match self.evidence[index].1 {
            ProjectedTrust::Decoded(evidence) => Some(evidence),
            ProjectedTrust::Undecodable => None,
        }
    }

    fn prior_evidence(&self, version: &str) -> Option<Option<TrustEvidence>> {
        self.version_evidence(version)
    }
}

/// Whether an [`AbbreviatedMetaProjection`] carries the document's publish
/// times.
#[derive(Clone, Copy)]
pub(super) enum TimeProjection {
    Include,
    Omit,
}

impl TimeProjection {
    pub(super) fn include_time(self) -> bool {
        match self {
            Self::Include => true,
            Self::Omit => false,
        }
    }
}

/// Project a packument to what the artifact and release-age checks read
/// from it. Works against either the abbreviated or the full form.
pub(super) fn project_abbreviated_meta(
    meta: &Package,
    time_projection: TimeProjection,
) -> AbbreviatedMetaProjection {
    // One uncached pass: `meta` may be the resolver's shared packument.
    let mut versions: Vec<(Box<str>, VersionProjection)> = Vec::with_capacity(meta.versions.len());
    versions.extend(
        meta.versions
            .iter_policy_fields()
            .map(|(version, fields)| {
                let stats = DistStats {
                    unpacked_size: fields.dist.unpacked_size,
                    file_count: fields.dist.file_count,
                    requires_build: fields.dist.pnpr.as_ref().and_then(|pnpr| pnpr.requires_build),
                };
                let artifact = project_artifact(&fields.dist);
                (version.as_str().into(), VersionProjection { artifact, stats })
            }),
    );
    // `AbbreviatedMetaProjection::version` searches by this order.
    if !versions.is_sorted_by(|left, right| left.0 <= right.0) {
        versions.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    }
    // `time` also carries package-level `created`/`modified` keys; keeping
    // them is harmless (lookups are by exact version) and cheaper than
    // filtering against the versions map.
    let version_time = time_projection
        .include_time()
        .then(|| {
            meta.time
                .as_deref()
                .map(project_publish_times)
                .unwrap_or_default()
        });
    AbbreviatedMetaProjection { modified: meta.modified.clone(), versions, version_time }
}

/// The per-version publish times of the scoped on-disk mirror, keyed by
/// version. `None` without a mirror or a `time` payload.
pub(super) async fn load_local_meta_time(
    cache_dir: &std::path::Path,
    scope: &pnpm_network::MetadataCacheScope,
    registry: &str,
    name: &str,
) -> Option<Arc<PublishedAtTimeMap>> {
    let meta_dir = crate::mirror::scoped_meta_dir(scope, crate::mirror::FULL_META_DIR);
    let mirror_path = crate::mirror::get_pkg_mirror_path(cache_dir, &meta_dir, registry, name).ok();
    let pkg = crate::mirror::load_meta_async(mirror_path.as_deref()).await?;
    pkg.time
        .as_deref()
        .map(project_publish_times)
        .map(Arc::new)
}

/// The string entries of a packument's `time` map. An empty timestamp is
/// left out, as [`Package::is_undated`] treats it as absent, so a lookup
/// falls through to the next source and then to the missing-time policy.
pub(super) fn project_publish_times(time: &HashMap<String, JsonValue>) -> PublishedAtTimeMap {
    time.iter()
        .filter_map(|(version, value)| {
            let timestamp = value
                .as_str()
                .filter(|timestamp| !timestamp.is_empty())?;
            Some((version.clone(), timestamp.to_owned()))
        })
        .collect()
}

fn project_artifact(dist: &pnpm_registry::PackageDistribution) -> ProjectedArtifact {
    let revisions = project_revisions(dist);
    let tarball = (!dist.tarball.is_empty()).then_some(dist.tarball.as_str());
    let install_v2 = dist.install_v2_entry();
    if dist.revision.is_none() && revisions.is_empty() {
        return ProjectedArtifact::Unrevisioned { tarball: tarball.map(Box::from), install_v2 };
    }
    ProjectedArtifact::Revisioned(Box::new(RegistryArtifactHistory {
        current: RegistryArtifact {
            revision: dist.revision.clone(),
            integrity: dist.integrity.clone(),
            tarball: tarball.map(str::to_owned),
        },
        revisions,
        install_v2,
    }))
}

fn project_revisions(dist: &pnpm_registry::PackageDistribution) -> Vec<RegistryArtifact> {
    dist.revisions
        .as_ref()
        .and_then(JsonValue::as_array)
        .into_iter()
        .flatten()
        .map(|revision| RegistryArtifact {
            revision: revision.get("revision").cloned(),
            integrity: revision
                .get("integrity")
                .and_then(JsonValue::as_str)
                .map(str::parse)
                .and_then(Result::ok),
            tarball: revision
                .get("tarball")
                .and_then(JsonValue::as_str)
                .map(str::to_string),
        })
        .collect()
}

#[cfg(test)]
mod tests;
