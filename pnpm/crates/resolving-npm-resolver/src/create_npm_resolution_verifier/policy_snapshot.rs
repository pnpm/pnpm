use super::{
    ReleaseAgeCheck,
    TrustCheck,
    VerificationMetadataClient,
    VerificationRegistryRoutes,
    VerificationReleaseAgeOptions,
};
use jiff::Timestamp;
use pipe_trait::Pipe;
use pnpm_lockfile::normalized_registry_key;
use pnpm_resolving_resolver_base::TrustPolicy;
use serde_json::Value as JsonValue;
use sha2::{
    Digest,
    Sha256,
};
use std::collections::{
    BTreeMap,
    HashMap,
};

pub(super) fn sorted_unique(values: Vec<String>) -> Vec<String> {
    let mut deduped = values;
    deduped.sort();
    deduped.dedup();
    deduped
}

fn named_registries_routing_digest(registries_by_prefix: &HashMap<String, String>) -> String {
    let sorted: BTreeMap<&str, &str> = registries_by_prefix
        .iter()
        .map(|(alias, registry)| (alias.as_str(), registry.as_str()))
        .collect();
    let encoded = serde_json::to_vec(&sorted).expect("named registry mappings are serializable");
    format!("{:x}", Sha256::digest(encoded))
}

fn registries_routing_digest(registries: &HashMap<String, String>) -> String {
    let sorted: BTreeMap<&str, String> = registries
        .iter()
        .map(|(scope, registry)| (scope.as_str(), canonical_registry_url(registry)))
        .collect();
    let encoded = serde_json::to_vec(&sorted).expect("registry mappings are serializable");
    format!("{:x}", Sha256::digest(encoded))
}

fn canonical_registry_url(registry: &str) -> String {
    normalized_registry_key(registry)
        .filter(|key| !key.starts_with("null/"))
        .unwrap_or_else(|| {
            if registry.ends_with('/') { registry.to_string() } else { format!("{registry}/") }
        })
}

fn registry_options_digest(
    registry_options_by_url: Option<&BTreeMap<String, pnpm_lockfile::RegistryOptions>>,
) -> String {
    let non_default: BTreeMap<&str, &pnpm_lockfile::RegistryOptions> = registry_options_by_url
        .into_iter()
        .flatten()
        .filter(|(_, options)| **options != pnpm_lockfile::RegistryOptions::default())
        .map(|(url, options)| (url.as_str(), options))
        .collect();
    let encoded = serde_json::to_vec(&non_default).expect("registry options are serializable");
    format!("{:x}", Sha256::digest(encoded))
}

fn insert_structural_and_routing_policy(
    map: &mut serde_json::Map<String, JsonValue>,
    routing: &VerificationRegistryRoutes,
) {
    // Marks runs that enforced the (unconditional) tarball-URL binding so
    // `can_trust_past_check` rejects pre-rule cache records and re-verifies.
    map.insert("tarballUrlBinding".to_string(), JsonValue::Bool(true));
    map.insert("revisionHistoryBinding".to_string(), JsonValue::Bool(true));
    // Same cache identity rule for the missing-integrity structural check.
    map.insert("integrityRequired".to_string(), JsonValue::Bool(true));
    map.insert("variationResolutionsVerified".to_string(), JsonValue::Bool(true));
    // Runs that dated versions from a partial `time` map. Earlier runs
    // skipped the age check for the whole package.
    map.insert("partialPublishTimes".to_string(), JsonValue::Bool(true));
    // Runs that let a `!` entry narrow the exclude lists. Earlier runs read
    // it as every other package.
    map.insert(NEGATED_EXCLUDES_KEY.to_string(), JsonValue::Bool(true));
    map.insert("versionTimeRequiredWhenStrict".to_string(), JsonValue::Bool(true));
    map.insert(
        "namedRegistriesRouting".to_string(),
        JsonValue::String(named_registries_routing_digest(&routing.registries_by_prefix)),
    );
    map.insert(
        "registriesRouting".to_string(),
        JsonValue::String(registries_routing_digest(&routing.registries)),
    );
    map.insert(
        "registryOptions".to_string(),
        JsonValue::String(registry_options_digest(routing.registry_options_by_url.as_ref())),
    );
}

pub(super) fn build_policy_snapshot(
    release_age: &ReleaseAgeCheck,
    trust: &TrustCheck,
    routing: &VerificationRegistryRoutes,
    metadata: &VerificationMetadataClient,
    now: Option<Timestamp>,
) -> serde_json::Map<String, JsonValue> {
    let mut map = serde_json::Map::new();
    insert_structural_and_routing_policy(&mut map, routing);
    if let Some(now) = now {
        map.insert(CHECK_TIME_KEY.to_string(), JsonValue::String(now.to_string()));
    }
    map.insert(
        "minimumReleaseAge".to_string(),
        JsonValue::from(release_age.minimum_minutes.unwrap_or(0)),
    );
    map.insert(
        "minimumReleaseAgeExclude".to_string(),
        policy_patterns_json(&release_age.sorted_excludes),
    );
    map.insert(
        "trustPolicy".to_string(),
        match trust.policy {
            Some(TrustPolicy::NoDowngrade) => JsonValue::String("no-downgrade".to_string()),
            Some(TrustPolicy::Off) | None => JsonValue::Null,
        },
    );
    map.insert("trustPolicyExclude".to_string(), policy_patterns_json(&trust.sorted_excludes));
    map.insert(
        "trustPolicyIgnoreAfter".to_string(),
        match trust.ignore_after {
            Some(value) => JsonValue::from(value),
            None => JsonValue::Null,
        },
    );
    map.insert(
        "minimumReleaseAgeIgnoreMissingTime".to_string(),
        JsonValue::Bool(metadata.ignore_missing_time_field),
    );
    map
}

pub(super) const NEGATED_EXCLUDES_KEY: &str = "negatedExcludes";

/// Policy key for the fixed time a run checked at. Runs that check at the
/// wall-clock time leave it out.
const CHECK_TIME_KEY: &str = "referenceTime";

/// Whether a cached run checked at `now` or earlier. An earlier time gives
/// an earlier release-age cutoff and a shorter `trustPolicyIgnoreAfter`
/// window, so that run accepted no version this run rejects. A cached run
/// with no fixed time checked at its own wall-clock time: earlier than this
/// run's `checked_at`, and unknown against a fixed `now`.
pub(super) fn past_check_time_is_not_later(
    cached_policy: &serde_json::Map<String, JsonValue>,
    now: Option<Timestamp>,
    checked_at: Timestamp,
) -> bool {
    let past = match cached_policy.get(CHECK_TIME_KEY) {
        None => None,
        Some(value) => {
            let Some(time) = value
                .as_str()
                .map(pnpm_time::parse_rfc3339)
                .and_then(Result::ok)
            else {
                return false;
            };
            Some(time)
        }
    };
    match (past, now) {
        (None, None) => true,
        (None, Some(_)) => false,
        (Some(past), _) => past <= checked_at,
    }
}

/// `Some` whenever the age check is active, saturated as
/// [`pnpm_time::ReleaseCutoff::saturating_timestamp`] describes.
pub(super) fn minimum_release_age_cutoff(
    opts: &VerificationReleaseAgeOptions,
    now: Option<Timestamp>,
) -> Option<Timestamp> {
    let minutes = opts.minimum_minutes.filter(|minutes| *minutes > 0)?;
    let now = now.unwrap_or_else(Timestamp::now);
    pnpm_time::release_cutoff(now, minutes).saturating_timestamp().pipe(Some)
}

pub(super) fn cached_policy_patterns(
    policy: &serde_json::Map<String, JsonValue>,
    key: &str,
) -> Vec<String> {
    policy
        .get(key)
        .and_then(JsonValue::as_array)
        .map(|values| {
            values
                .iter()
                .map(JsonValue::as_str)
                .filter_map(|text| text.map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn policy_patterns_json(patterns: &[String]) -> JsonValue {
    JsonValue::Array(
        patterns
            .iter()
            .cloned()
            .map(JsonValue::String)
            .collect(),
    )
}
