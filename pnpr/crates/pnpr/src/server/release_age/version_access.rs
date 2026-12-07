//! Whether one version of an upstream package may be served, for the routes
//! that serve a single version's tarball.

use std::sync::Arc;

use jiff::Timestamp;
use pnpr_config::ReleaseAgePolicy;
use pnpr_osv::OsvIndex;
use serde_json::value::RawValue;

use super::{
    AppState,
    CanonicalPackageName,
    Exemptions,
    RegistryError,
    Upstream,
    cutoff,
    load_upstream_packument,
    maturity,
    upstream_policy,
};

/// Refuse a version of an upstream package that the upstream's policy holds
/// back. `published` is the version's publish time.
pub(in crate::server) fn ensure_release_age_allowed(
    policy: &ReleaseAgePolicy,
    name: &CanonicalPackageName,
    version: &str,
    published: Option<Timestamp>,
    osv_index: Option<&Arc<OsvIndex>>,
) -> Result<(), RegistryError> {
    let Some(exempt) = Exemptions::of(policy, name, osv_index) else {
        return Ok(());
    };
    if exempt.covers(version) {
        return Ok(());
    }
    if published.is_some_and(|published| published <= cutoff(policy, Timestamp::now())) {
        return Ok(());
    }
    let detail = match published.and_then(|published| maturity(policy, published)) {
        Some(matures) => format!("it is served from {matures}"),
        None => "the upstream records no publish time for it".to_string(),
    };
    Err(RegistryError::ImmatureVersion {
        package: name.as_str().to_string(),
        version: version.to_string(),
        detail,
    })
}

/// What a dist read knows about its version's publish time.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(in crate::server) enum PublishTime {
    /// The read did not look, because no `minimumReleaseAge` applied then.
    #[default]
    Unread,
    /// The version's publish time, `None` when the packument has no valid
    /// `time` entry for it.
    Read(Option<Timestamp>),
}

/// Whether serving some version of `name` from `upstream` may depend on its
/// publish time: the upstream has a `minimumReleaseAge` that does not exempt
/// the whole package.
pub(in crate::server) fn may_hold_back(
    state: &AppState,
    (upstream, name): (&str, &CanonicalPackageName),
) -> bool {
    upstream_policy(state, upstream).is_some_and(|policy| !policy.exempts_package(name.as_str()))
}

/// Whether serving `version` of `name` from `upstream` depends on its publish
/// time: the upstream has a `minimumReleaseAge` that does not exempt it.
pub(in crate::server) fn needs_publish_time(
    state: &AppState,
    (upstream, name): (&str, &CanonicalPackageName),
    version: &str,
) -> bool {
    let Some(policy) = upstream_policy(state, upstream) else {
        return false;
    };
    Exemptions::of(&policy, name, state.inner.osv_index.as_ref())
        .is_some_and(|exempt| !exempt.covers(version))
}

/// [`ensure_release_age_allowed`] for a version served from `upstream`. When
/// the dist was read without its publish time, as before the policy was set,
/// the version's `time` entry is read from the upstream's packument.
pub(in crate::server) async fn ensure_upstream_version_allowed(
    state: &AppState,
    (upstream, namespace, name): (&Upstream, &str, &CanonicalPackageName),
    version: &str,
    published: &PublishTime,
) -> Result<(), RegistryError> {
    let bound = (upstream.name(), name);
    if let PublishTime::Read(published) = published {
        return ensure_served_version_allowed(state, bound, version, *published);
    }
    if !needs_publish_time(state, bound, version) {
        return Ok(());
    }
    let ttl = upstream.packument_ttl().unwrap_or(state.inner.config.http.packument_ttl);
    let packument = load_upstream_packument(state, namespace, upstream, name, ttl).await?;
    let published = packument.and_then(|packument| published_in(&packument.bytes, version));
    ensure_served_version_allowed(state, (upstream.name(), name), version, published)
}

/// [`ensure_release_age_allowed`] under the policy of `upstream`, for a
/// version of `packument`. The publish time is read only when
/// [`needs_publish_time`].
pub(in crate::server) fn ensure_packument_version_allowed(
    state: &AppState,
    (upstream, name): (&str, &CanonicalPackageName),
    version: &str,
    packument: &[u8],
) -> Result<(), RegistryError> {
    if !needs_publish_time(state, (upstream, name), version) {
        return Ok(());
    }
    let published = published_in(packument, version);
    ensure_served_version_allowed(state, (upstream, name), version, published)
}

/// [`ensure_release_age_allowed`] under the policy of `upstream`, for a
/// version published at `published`.
fn ensure_served_version_allowed(
    state: &AppState,
    (upstream, name): (&str, &CanonicalPackageName),
    version: &str,
    published: Option<Timestamp>,
) -> Result<(), RegistryError> {
    let Some(policy) = upstream_policy(state, upstream) else {
        return Ok(());
    };
    ensure_release_age_allowed(&policy, name, version, published, state.inner.osv_index.as_ref())
}

/// The publish time of `version` in a packument.
pub(in crate::server) fn published_in(packument: &[u8], version: &str) -> Option<Timestamp> {
    #[derive(serde::Deserialize)]
    struct Times {
        #[serde(default)]
        time: Option<Box<RawValue>>,
    }
    let times: Times = serde_json::from_slice(packument).ok()?;
    time_entry(times.time.as_deref()?, version)
}

/// The publish time `version` has in a packument's unparsed `time` object.
/// An entry that is not a valid RFC 3339 string has none. Only the parsed
/// instant is kept, whatever the size of the upstream's string.
pub(in crate::server) fn time_entry(time: &RawValue, version: &str) -> Option<Timestamp> {
    let mut reader = serde_json::Deserializer::from_str(time.get());
    let entry = serde::de::DeserializeSeed::deserialize(EntryOf(version), &mut reader).ok()??;
    pnpm_time::parse_rfc3339(&entry).ok()
}

/// Reads the string entry `.0` of a JSON object, skipping the others without
/// keeping them. Keys and the entry are decoded, so JSON escapes are honored.
struct EntryOf<'version>(&'version str);

/// An object key, borrowed from the input unless it holds an escape.
#[derive(serde::Deserialize)]
struct EntryKey<'key>(#[serde(borrow)] std::borrow::Cow<'key, str>);

impl<'de> serde::de::DeserializeSeed<'de> for EntryOf<'_> {
    type Value = Option<String>;

    fn deserialize<De: serde::Deserializer<'de>>(
        self,
        reader: De,
    ) -> Result<Self::Value, De::Error> {
        reader.deserialize_map(self)
    }
}

impl<'de> serde::de::Visitor<'de> for EntryOf<'_> {
    type Value = Option<String>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a packument `time` object")
    }

    fn visit_map<Entries: serde::de::MapAccess<'de>>(
        self,
        mut entries: Entries,
    ) -> Result<Self::Value, Entries::Error> {
        let mut found = None;
        while let Some(EntryKey(key)) = entries.next_key()? {
            // The last entry for a key wins, as it does in the `Value` the
            // document filter reads, so both see the same publish time.
            if key == self.0 {
                // Any JSON value is consumed, so an earlier invalid duplicate
                // does not end the read before the entry that wins.
                let value: serde_json::Value = entries.next_value()?;
                found = value.as_str().map(str::to_string);
            } else {
                entries.next_value::<serde::de::IgnoredAny>()?;
            }
        }
        Ok(found)
    }
}
