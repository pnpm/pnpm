//! An npm upstream's `minimumReleaseAge`.
//!
//! The documents pnpr serves for the upstream list only versions published
//! at least the minimum age ago, and their tarballs are refused. Exempt from
//! the age are the versions `minimumReleaseAgeExclude` names and, with OSV
//! checks on, the exact versions an advisory names as its fix.
//!
//! A dist-tag whose target is hidden moves to what the tag pointed to at the
//! cutoff, when the [`DistTagHistory`] pnpr recorded while proxying the
//! package spans the cutoff. Otherwise it moves by
//! [`DistTagCandidates::repoint`], the rule the pnpm CLI applies to its own
//! `minimumReleaseAge`.

pub(super) use history::DistTagHistory;
pub(super) use recording::record_dist_tags;

use std::{
    cell::RefCell,
    collections::{
        HashMap,
        HashSet,
    },
    sync::Arc,
};

use jiff::{
    SignedDuration,
    Timestamp,
};
use pnpm_resolving_npm_resolver::{
    DistTagCandidates,
    DistTagReach,
};
use pnpr_config::ReleaseAgePolicy;
use pnpr_osv::OsvIndex;
use serde_json::{
    Map,
    Value,
    value::RawValue,
};

use super::{
    AppState,
    CanonicalPackageName,
    RegistryError,
    RegistrySource,
    Upstream,
    ecosystem::sha256_hex,
    osv_filtering::version_is_vulnerable,
    upstream_cache_namespace,
    upstream_packuments::{
        load_upstream_packument,
        lock_upstream_package,
    },
};

mod history;
mod recording;

/// An upstream's policy, with the dist-tag history of one of its packages.
pub(super) struct ReleaseAgeFilter {
    policy: Arc<ReleaseAgePolicy>,
    history: DistTagHistory,
    history_digest: String,
}

impl ReleaseAgeFilter {
    /// The filter for `name` served from `upstream`, or `None` when the
    /// upstream has no `minimumReleaseAge`.
    pub(super) async fn load(
        state: &AppState,
        upstream: &str,
        name: &CanonicalPackageName,
    ) -> Result<Option<Arc<Self>>, RegistryError> {
        let Some(policy) = upstream_policy(state, upstream) else {
            return Ok(None);
        };
        let namespace = upstream_cache_namespace(state, upstream);
        let bytes = state.inner.storage
            .read_dist_tag_history(&namespace, name)
            .await
            .inspect_err(|err| {
                tracing::warn!(error = %err.log_message(), "ignoring unreadable dist-tag history");
            })
            .ok()
            .flatten();
        Ok(Some(Arc::new(Self::new(policy, bytes.as_deref()))))
    }

    /// The filter for a stored history. A history that cannot be read or
    /// does not parse is treated as empty: the tags then move by the shared
    /// rule.
    pub(super) fn new(policy: Arc<ReleaseAgePolicy>, history: Option<&[u8]>) -> Self {
        let parsed = history.and_then(|bytes| {
            serde_json::from_slice(bytes)
                .inspect_err(
                    |err| tracing::warn!(error = %err, "ignoring unreadable dist-tag history"),
                )
                .ok()
        });
        Self {
            policy,
            history: parsed.unwrap_or_default(),
            history_digest: sha256_hex(history.unwrap_or_default()),
        }
    }

    /// Everything besides the document and the clock that the filtered
    /// document depends on.
    pub(super) fn cache_context(&self) -> String {
        format!("{}\0{}", self.policy.fingerprint(), self.history_digest)
    }

    /// Hide the versions of `doc` that are too young, with their `time`
    /// entries, and move the dist-tags that pointed to them. Returns the
    /// next instant at which the result would differ.
    pub(super) fn apply(
        &self,
        doc: &mut Value,
        name: &CanonicalPackageName,
        osv_index: Option<&Arc<OsvIndex>>,
        now: Timestamp,
    ) -> Option<Timestamp> {
        let exempt = Exemptions::of(&self.policy, name, osv_index)?;
        let cutoff = cutoff(&self.policy, now);
        let (hidden, next_maturity) = young_versions(doc, &exempt, cutoff);
        if hidden.is_empty() {
            return None;
        }
        let mut next_tag_change = None;
        if dist_tags(doc).any(|(_, target)| hidden.contains(target)) {
            let unservable = unservable_versions(doc, name, osv_index, &hidden);
            let (tags, next_change) =
                self.moved_dist_tags(doc, (&hidden, &unservable), cutoff, now);
            doc["dist-tags"] = Value::Object(tags);
            next_tag_change = next_change;
        }
        remove_versions(doc, &hidden);
        [next_maturity, next_tag_change]
            .into_iter()
            .flatten()
            .min()
    }

    /// The dist-tags with each tag that pointed to a `hidden` version moved
    /// to a version outside `unservable`, and the next instant a moved tag's
    /// history answer changes.
    fn moved_dist_tags(
        &self,
        doc: &Value,
        (hidden, unservable): (&HashSet<String>, &HashSet<String>),
        cutoff: Timestamp,
        now: Timestamp,
    ) -> (Map<String, Value>, Option<Timestamp>) {
        let mover = TagMover::new(doc, unservable);
        let mut tags = Map::new();
        let mut next_change: Option<Timestamp> = None;
        for (tag, target) in dist_tags(doc) {
            let moved = if hidden.contains(target) {
                next_change = self
                    .next_history_change(tag, now)
                    .into_iter()
                    .chain(next_change)
                    .min();
                let recorded = self.history.target_at(tag, cutoff);
                mover.moved(tag, target, recorded)
            } else {
                Some(target)
            };
            if let Some(moved) = moved {
                tags.insert(tag.to_string(), Value::String(moved.to_string()));
            }
        }
        (tags, next_change)
    }

    /// The next instant after `now` at which the cutoff crosses a boundary
    /// of the history of `tag`.
    fn next_history_change(&self, tag: &str, now: Timestamp) -> Option<Timestamp> {
        let shift =
            SignedDuration::try_from(self.policy.minimum_age).unwrap_or(SignedDuration::MAX);
        self.history
            .boundaries(tag)
            .map(|boundary| boundary.checked_add(shift))
            .filter_map(Result::ok)
            .filter(|change| *change > now)
            .min()
    }
}

/// `hidden` and the versions an OSV advisory covers: no tag moves to one of
/// them. The OSV filter that runs next removes the covered versions itself.
fn unservable_versions(
    doc: &Value,
    name: &CanonicalPackageName,
    osv_index: Option<&Arc<OsvIndex>>,
    hidden: &HashSet<String>,
) -> HashSet<String> {
    let mut unservable = hidden.clone();
    let (Some(osv_index), Some(versions)) =
        (osv_index, doc.get("versions").and_then(Value::as_object))
    else {
        return unservable;
    };
    let covered = versions
        .iter()
        .filter(|(version, manifest)| {
            version_is_vulnerable(osv_index, name.as_str(), version, manifest)
        })
        .map(|(version, _)| version.clone());
    unservable.extend(covered);
    unservable
}

/// Where a dist-tag whose target is hidden moves.
struct TagMover<'doc> {
    versions: Option<&'doc Map<String, Value>>,
    unservable: &'doc HashSet<String>,
    candidates: DistTagCandidates<'doc>,
    picks: RefCell<HashMap<(bool, String), Option<&'doc str>>>,
}

impl<'doc> TagMover<'doc> {
    fn new(doc: &'doc Value, unservable: &'doc HashSet<String>) -> Self {
        let versions = doc.get("versions").and_then(Value::as_object);
        let kept = versions
            .into_iter()
            .flat_map(Map::keys)
            .filter(|version| !unservable.contains(*version))
            .map(String::as_str);
        Self {
            versions,
            unservable,
            candidates: DistTagCandidates::new(kept),
            picks: RefCell::default(),
        }
    }

    /// `recorded` when it is a version still served, else the shared rule's
    /// pick.
    fn moved<'out>(
        &'out self,
        tag: &str,
        target: &str,
        recorded: Option<&'out str>,
    ) -> Option<&'out str> {
        let served = |version: &&str| !self.unservable.contains(*version) && self.lists(version);
        if let Some(recorded) = recorded.filter(served) {
            return Some(recorded);
        }
        // The rule treats every tag but `latest` alike, so tags that share a
        // target share a pick.
        let key = (tag == "latest", target.to_string());
        if let Some(pick) = self.picks.borrow().get(&key) {
            return *pick;
        }
        let pick = self.candidates.repoint(tag, target, DistTagReach::UpToTarget, |version| {
            self.versions
                .and_then(|versions| versions.get(version))
                .is_some_and(is_deprecated_manifest)
        });
        self.picks.borrow_mut().insert(key, pick);
        pick
    }

    fn lists(&self, version: &str) -> bool {
        self.versions.is_some_and(|versions| versions.contains_key(version))
    }
}

/// Apply the `minimumReleaseAge` of the upstream `source` resolves to, if
/// any, to a packument read for a client.
pub(super) async fn filter_source_packument(
    state: &AppState,
    source: &RegistrySource,
    name: &CanonicalPackageName,
    doc: &mut Value,
) -> Result<(), RegistryError> {
    let RegistrySource::Upstream(upstream) = source else {
        return Ok(());
    };
    if let Some(filter) = ReleaseAgeFilter::load(state, upstream, name).await? {
        filter.apply(doc, name, state.inner.osv_index.as_ref(), Timestamp::now());
    }
    Ok(())
}

/// Refuse a version of an upstream package that the upstream's policy holds
/// back. `published` is the version's `time` entry.
fn ensure_release_age_allowed(
    policy: &ReleaseAgePolicy,
    name: &CanonicalPackageName,
    version: &str,
    published: Option<&str>,
    osv_index: Option<&Arc<OsvIndex>>,
) -> Result<(), RegistryError> {
    let Some(exempt) = Exemptions::of(policy, name, osv_index) else {
        return Ok(());
    };
    if exempt.covers(version) {
        return Ok(());
    }
    let published = published.map(pnpm_time::parse_rfc3339).and_then(Result::ok);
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
pub(super) enum PublishTime {
    /// The read did not look, because no `minimumReleaseAge` applied then.
    #[default]
    Unread,
    /// The packument's `time` entry for the version, `None` when it has none.
    Read(Option<String>),
}

/// Whether serving `version` of `name` from `upstream` depends on its publish
/// time: the upstream has a `minimumReleaseAge` that does not exempt it.
pub(super) fn needs_publish_time(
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
pub(super) async fn ensure_upstream_version_allowed(
    state: &AppState,
    (upstream, namespace, name): (&Upstream, &str, &CanonicalPackageName),
    version: &str,
    published: &PublishTime,
) -> Result<(), RegistryError> {
    let bound = (upstream.name(), name);
    if let PublishTime::Read(published) = published {
        return ensure_served_version_allowed(state, bound, version, published.as_deref());
    }
    if !needs_publish_time(state, bound, version) {
        return Ok(());
    }
    let ttl = upstream.packument_ttl().unwrap_or(state.inner.config.http.packument_ttl);
    let packument = load_upstream_packument(state, namespace, upstream, name, ttl).await?;
    let published = packument.and_then(|packument| published_in(&packument.bytes, version));
    ensure_served_version_allowed(state, (upstream.name(), name), version, published.as_deref())
}

/// [`ensure_release_age_allowed`] under the policy of `upstream`, for a
/// version of `packument`. The publish time is read only when
/// [`needs_publish_time`].
pub(super) fn ensure_packument_version_allowed(
    state: &AppState,
    (upstream, name): (&str, &CanonicalPackageName),
    version: &str,
    packument: &[u8],
) -> Result<(), RegistryError> {
    if !needs_publish_time(state, (upstream, name), version) {
        return Ok(());
    }
    let published = published_in(packument, version);
    ensure_served_version_allowed(state, (upstream, name), version, published.as_deref())
}

/// [`ensure_release_age_allowed`] under the policy of `upstream`, for a
/// version whose `time` entry is `published`.
fn ensure_served_version_allowed(
    state: &AppState,
    (upstream, name): (&str, &CanonicalPackageName),
    version: &str,
    published: Option<&str>,
) -> Result<(), RegistryError> {
    let Some(policy) = upstream_policy(state, upstream) else {
        return Ok(());
    };
    ensure_release_age_allowed(&policy, name, version, published, state.inner.osv_index.as_ref())
}

/// The `time` entry of `version` in a packument.
fn published_in(packument: &[u8], version: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Times {
        #[serde(default)]
        time: Option<Box<RawValue>>,
    }
    let times: Times = serde_json::from_slice(packument).ok()?;
    time_entry(times.time.as_deref()?, version)
}

/// The entry of `version` in a packument's unparsed `time` object.
pub(super) fn time_entry(time: &RawValue, version: &str) -> Option<String> {
    let time: std::collections::HashMap<String, &RawValue> = serde_json::from_str(time.get()).ok()?;
    serde_json::from_str(time.get(version)?.get()).ok()
}

/// The `minimumReleaseAge` of `upstream`.
pub(super) fn upstream_policy(state: &AppState, upstream: &str) -> Option<Arc<ReleaseAgePolicy>> {
    state
        .routing()
        .upstreams
        .get(upstream)?
        .release_age
        .clone()
}

/// The versions of one package the age does not apply to: the ones the
/// policy excludes, and the advisory fixes.
struct Exemptions<'a> {
    policy: &'a ReleaseAgePolicy,
    package: &'a str,
    fixes: Vec<String>,
}

impl<'a> Exemptions<'a> {
    /// `None` when the policy exempts every version of the package.
    fn of(
        policy: &'a ReleaseAgePolicy,
        name: &'a CanonicalPackageName,
        osv_index: Option<&Arc<OsvIndex>>,
    ) -> Option<Self> {
        let package = name.as_str();
        if policy.exempts_package(package) {
            return None;
        }
        let fixes = osv_index
            .map(|osv_index| osv_index.fixed_versions(package))
            .unwrap_or_default()
            .iter()
            .map(|fix| without_build(fix))
            .map(ToString::to_string)
            .collect();
        Some(Self { policy, package, fixes })
    }

    fn covers(&self, version: &str) -> bool {
        let release = without_build(version);
        self.fixes
            .iter()
            .any(|fix| fix == release)
            || self.policy.exempts(self.package, version)
    }
}

/// `version` without its build metadata, which semver precedence ignores.
/// An advisory may name a fix with or without it.
fn without_build(version: &str) -> &str {
    version.split_once('+').map_or(version, |(release, _)| release)
}

/// The latest publish time a served version may have.
fn cutoff(policy: &ReleaseAgePolicy, now: Timestamp) -> Timestamp {
    SignedDuration::try_from(policy.minimum_age)
        .ok()
        .and_then(|age| now.checked_sub(age).ok())
        .unwrap_or(Timestamp::MIN)
}

/// When a version published at `published` is first served.
fn maturity(policy: &ReleaseAgePolicy, published: Timestamp) -> Option<Timestamp> {
    let age = SignedDuration::try_from(policy.minimum_age).ok()?;
    published.checked_add(age).ok()
}

/// The versions of `doc` too young to serve, and when the first of them
/// matures. A version without a parsable `time` entry is too young.
fn young_versions(
    doc: &Value,
    exempt: &Exemptions<'_>,
    cutoff: Timestamp,
) -> (HashSet<String>, Option<Timestamp>) {
    let time = doc.get("time").and_then(Value::as_object);
    let mut hidden = HashSet::new();
    let mut next_maturity: Option<Timestamp> = None;
    let versions = doc
        .get("versions")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::keys);
    for version in versions {
        let published = time
            .and_then(|time| time.get(version))
            .and_then(Value::as_str)
            .map(pnpm_time::parse_rfc3339)
            .and_then(Result::ok);
        if published.is_some_and(|published| published <= cutoff) || exempt.covers(version) {
            continue;
        }
        hidden.insert(version.clone());
        if let Some(matures) = published.and_then(|published| maturity(exempt.policy, published)) {
            next_maturity = Some(next_maturity.map_or(matures, |next| next.min(matures)));
        }
    }
    (hidden, next_maturity)
}

fn remove_versions(doc: &mut Value, hidden: &HashSet<String>) {
    if let Some(versions) = doc.get_mut("versions").and_then(Value::as_object_mut) {
        versions.retain(|version, _| !hidden.contains(version));
    }
    if let Some(time) = doc.get_mut("time").and_then(Value::as_object_mut) {
        time.retain(|version, _| !hidden.contains(version));
    }
}

fn dist_tags(doc: &Value) -> impl Iterator<Item = (&str, &str)> {
    doc.get("dist-tags")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(tag, target)| Some((tag.as_str(), target.as_str()?)))
}

/// The npm registry marks a deprecated version with a reason string, and some
/// registries with `true`.
fn is_deprecated_manifest(manifest: &Value) -> bool {
    matches!(manifest.get("deprecated"), Some(Value::String(_) | Value::Bool(true)))
}

#[cfg(test)]
mod tests;
