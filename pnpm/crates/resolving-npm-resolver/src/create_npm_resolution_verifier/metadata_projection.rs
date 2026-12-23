use super::DistStats;
use crate::{
    TrustEvidence,
    TrustHistory,
    lookup_context::{
        ProjectedTrust,
        PublishedAtTimeMap,
        TrustHistoryProjection,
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

/// Pull the `(modified, versionTarballs)` projection the verifier
/// needs out of a packument document. Works against either the
/// abbreviated or the full form; both carry `modified` and a
/// `versions` map with per-version `dist.tarball`.
pub(super) fn project_abbreviated_meta(
    meta: &Package,
    include_time: bool,
) -> crate::lookup_context::AbbreviatedMetaProjection {
    // One uncached pass: `meta` may be the resolver's shared packument.
    let mut version_artifacts = HashMap::new();
    let mut version_dist_stats = HashMap::new();
    for (version, fields) in meta.versions.iter_policy_fields() {
        let stats = DistStats {
            unpacked_size: fields.dist.unpacked_size,
            file_count: fields.dist.file_count,
            requires_build: fields.dist.pnpr.as_ref().and_then(|pnpr| pnpr.requires_build),
        };
        if stats.unpacked_size.is_some()
            || stats.file_count.is_some()
            || stats.requires_build.is_some()
        {
            version_dist_stats.insert(version.clone(), stats);
        }
        version_artifacts.insert(version.clone(), project_artifact_history(&fields.dist));
    }
    // `time` also carries package-level `created`/`modified` keys; keeping
    // them is harmless (lookups are by exact version) and cheaper than
    // filtering against the versions map.
    let version_time = include_time.then(|| {
        meta.time
            .as_deref()
            .map(project_publish_times)
            .unwrap_or_default()
    });
    crate::lookup_context::AbbreviatedMetaProjection {
        modified: meta.modified.clone(),
        version_artifacts: Some(version_artifacts),
        version_dist_stats: Some(version_dist_stats),
        version_time,
    }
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

pub(super) fn project_artifact_history(
    dist: &pnpm_registry::PackageDistribution,
) -> crate::lookup_context::RegistryArtifactHistory {
    let revisions = dist.revisions
        .as_ref()
        .and_then(JsonValue::as_array)
        .into_iter()
        .flatten()
        .map(|revision| crate::lookup_context::RegistryArtifact {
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
        .collect();
    crate::lookup_context::RegistryArtifactHistory {
        current: crate::lookup_context::RegistryArtifact {
            revision: dist.revision.clone(),
            integrity: dist.integrity.clone(),
            tarball: (!dist.tarball.is_empty()).then(|| dist.tarball.clone()),
        },
        revisions,
        install_v2: dist.install_v2_entry(),
    }
}
