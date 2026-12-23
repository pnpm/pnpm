use std::{
    collections::HashMap,
    sync::{
        Arc,
        Mutex,
        MutexGuard,
        OnceLock,
        PoisonError,
    },
};

use pipe_trait::Pipe;
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
    normalize_registry_url,
};
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    de::{
        self,
        IgnoredAny,
        MapAccess,
        Visitor,
    },
};

use crate::{
    NetworkError,
    RegistryError,
    package_version::PackageVersion,
    package_versions::PackageVersions,
};

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror npm registry package metadata."
    )
)]
pub struct Package {
    pub name: String,
    #[serde(rename = "dist-tags")]
    pub dist_tags: HashMap<String, String>,
    pub versions: PackageVersions,

    /// Per-version publish timestamps as the npm registry reports
    /// them. Each key is either a version string (value: ISO-8601
    /// timestamp) or the reserved `unpublished` key (value: object).
    /// The map is typed as `serde_json::Value` so the reserved key's
    /// object value can round-trip alongside the per-version
    /// timestamps without a custom deserializer.
    ///
    /// Shared through an [`Arc`] so the policy-filtered copies of a
    /// packument (see `derived`) read the same map instead of cloning
    /// it: nothing writes to the map after the document is parsed.
    ///
    /// This is the input to the `minimumReleaseAge` verifier. Use
    /// [`Self::published_at`] for the typed per-version lookup.
    ///
    /// Optional, abbreviated metadata responses (`application/vnd.npm.install-v1+json`)
    /// omit this field; only the full-metadata fetcher used by the
    /// verifier sees it populated. A map may date only some versions, see
    /// [`Self::dates_every_version`].
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "serialize_time_map")]
    pub time: Option<Arc<HashMap<String, serde_json::Value>>>,

    /// Package-level "last modified" timestamp the abbreviated
    /// metadata endpoint sends. The verifier's
    /// `tryAbbreviatedModifiedShortcut` reads this as a conservative
    /// upper bound on every version's publish time, if `modified`
    /// is older than the policy cutoff, every version in this
    /// package was published at least that long ago.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,

    /// Last `ETag` the registry returned when this manifest was
    /// fetched. Threaded into `If-None-Match` on the next
    /// conditional GET by the cached metadata fetcher.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,

    /// Package-level `homepage` URL, shown in the `Details` column of
    /// `pnpm outdated --long`.
    ///
    /// Only the full-metadata endpoint (`application/json`) carries this
    /// field; the abbreviated install metadata pacquet fetches by default
    /// (`application/vnd.npm.install-v1+json`) omits it, so it is `None`
    /// unless the registry serves it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,

    #[serde(skip_serializing)]
    pub mutex: Arc<Mutex<u8>>,

    /// Packuments derived from this one by a policy filter, keyed by
    /// the deriving code's opaque policy key. See
    /// [`DerivedPackuments`].
    #[serde(skip_serializing)]
    pub derived: DerivedPackuments,
}

/// An `Arc` around the map serializes as the map itself, without
/// requiring serde's `rc` feature.
#[expect(clippy::ref_option, reason = "serde's serialize_with passes the field by reference")]
fn serialize_time_map<SerializerT>(
    time: &Option<Arc<HashMap<String, serde_json::Value>>>,
    serializer: SerializerT,
) -> Result<SerializerT::Ok, SerializerT::Error>
where
    SerializerT: serde::Serializer,
{
    time.as_deref().serialize(serializer)
}

/// A key that repeats in the document keeps its last value. Every
/// copy must still decode as the field's type. Some registries repeat
/// keys, for example Artifactory serves `modified` twice, and a derived
/// [`Deserialize`] would reject the whole document.
impl<'de> Deserialize<'de> for Package {
    fn deserialize<DeserializerT>(deserializer: DeserializerT) -> Result<Self, DeserializerT::Error>
    where
        DeserializerT: Deserializer<'de>,
    {
        deserializer.deserialize_map(PackageVisitor)
    }
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "lowercase")]
enum PackageField {
    Name,
    #[serde(rename = "dist-tags")]
    DistTags,
    Versions,
    Time,
    Modified,
    Etag,
    Homepage,
    #[serde(other)]
    Unknown,
}

struct PackageVisitor;

impl<'de> Visitor<'de> for PackageVisitor {
    type Value = Package;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("package metadata")
    }

    fn visit_map<MapT>(self, mut map: MapT) -> Result<Package, MapT::Error>
    where
        MapT: MapAccess<'de>,
    {
        let mut name = None;
        let mut dist_tags = None;
        let mut versions = None;
        let mut time = None;
        let mut modified = None;
        let mut etag = None;
        let mut homepage = None;
        while let Some(field) = map.next_key()? {
            match field {
                PackageField::Name => name = Some(map.next_value()?),
                PackageField::DistTags => dist_tags = Some(map.next_value()?),
                PackageField::Versions => versions = Some(map.next_value()?),
                PackageField::Time => {
                    time = map.next_value::<Option<HashMap<_, _>>>()?.map(Arc::new);
                }
                PackageField::Modified => modified = map.next_value()?,
                PackageField::Etag => etag = map.next_value()?,
                PackageField::Homepage => homepage = map.next_value()?,
                PackageField::Unknown => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(Package {
            name: name.ok_or_else(|| de::Error::missing_field("name"))?,
            dist_tags: dist_tags.ok_or_else(|| de::Error::missing_field("dist-tags"))?,
            versions: versions.ok_or_else(|| de::Error::missing_field("versions"))?,
            time,
            modified,
            etag,
            homepage,
            mutex: Arc::default(),
            derived: DerivedPackuments::default(),
        })
    }
}

impl Package {
    /// Resolved publish timestamp for `version`, or `None` when the
    /// registry didn't report one for that pin.
    #[must_use]
    pub fn published_at(&self, version: &str) -> Option<&str> {
        self.time
            .as_ref()?
            .get(version)?
            .as_str()
    }

    /// Whether `time` lacks a usable publish timestamp for `version`. An
    /// empty string counts as absent.
    #[must_use]
    pub fn is_undated(&self, version: &str) -> bool {
        self.published_at(version).is_none_or(str::is_empty)
    }

    /// Whether `time` dates every version this packument lists.
    ///
    /// Registries may answer with a partial map. npmmirror fills `time` in
    /// its abbreviated documents only for the versions it has synced since
    /// it started recording publish times, and some registries leave out
    /// old versions in full documents too. The `minimumReleaseAge` picker
    /// upgrades a partial abbreviated document to full metadata, then judges
    /// each dated version by its date and each undated one as missing time.
    #[must_use]
    pub fn dates_every_version(&self) -> bool {
        *self.derived.0.dates_every_version.get_or_init(|| {
            self.time.is_some()
                && self.versions
                    .keys()
                    .all(|version| !self.is_undated(version))
        })
    }

    /// Version under `dist-tags.<tag>`, or `None` when the tag is
    /// absent. The picker reads `latest` (for the version-range fast
    /// path) and any user-supplied tag (e.g. `next`, `beta`) through
    /// this accessor.
    pub fn dist_tag(&self, tag: &str) -> Option<&str> {
        self.dist_tags.get(tag).map(String::as_str)
    }

    /// Iterator over all `dist-tags` entries. Used by the picker's
    /// publishedBy filter which rewrites tags after dropping versions
    /// past the cutoff. Iteration order is undefined (`HashMap`), so
    /// callers that need a stable rewrite are expected to sort.
    pub fn dist_tags(&self) -> impl Iterator<Item = (&str, &str)> {
        self.dist_tags
            .iter()
            .map(|(tag, version)| (tag.as_str(), version.as_str()))
    }
}

impl PartialEq for Package {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

/// Memo of the packuments derived from one document by a policy
/// filter, hung on the document they derive from so the derived copies
/// die with it.
///
/// A pick runs for every dependency edge and re-derives the same view
/// each time, and a derivation allocates a whole versions map, so the
/// per-edge cost is what this removes. The key is opaque here: the
/// deriving code (the resolver's publish-date filter) folds every input
/// its output depends on into the key, because one packument can be
/// served to installs running different policies.
///
/// A single install derives one view per packument, so the memo is
/// capped rather than grown: a long-lived host (the napi bindings, a
/// daemon) runs many installs against one shared meta cache, and an
/// uncapped memo would retain a derived copy from every one of them.
///
/// It also holds facts computed once from the document, such as
/// [`Package::dates_every_version`].
#[derive(Debug, Default, Clone)]
pub struct DerivedPackuments(Arc<DerivedState>);

#[derive(Debug, Default)]
struct DerivedState {
    memo: Mutex<DerivedMemo>,
    dates_every_version: OnceLock<bool>,
}

/// Derived packuments in insertion order, so the eviction that keeps
/// [`DerivedPackuments`] bounded drops the oldest policy.
type DerivedMemo = Vec<(String, Arc<Package>)>;

const MAX_DERIVED_PACKUMENTS: usize = 4;

impl DerivedPackuments {
    /// The packument stored under `policy_key`, derived with `derive`
    /// on the first request for that key.
    ///
    /// `derive` runs outside the lock, so two threads racing on the
    /// same key can both run it; the loser drops its copy and takes the
    /// winner's, which keeps every caller of one key on one `Arc`.
    pub fn get_or_derive(
        &self,
        policy_key: &str,
        derive: impl FnOnce() -> Package,
    ) -> Arc<Package> {
        if let Some(derived) = self.get(policy_key) {
            return derived;
        }
        let derived = Arc::new(derive());
        let mut memo = self.lock();
        if let Some(winner) = find(&memo, policy_key) {
            return winner;
        }
        if memo.len() >= MAX_DERIVED_PACKUMENTS {
            memo.remove(0);
        }
        memo.push((policy_key.to_string(), Arc::clone(&derived)));
        derived
    }

    fn get(&self, policy_key: &str) -> Option<Arc<Package>> {
        find(&self.lock(), policy_key)
    }

    /// A poisoned memo is still readable: every entry is a fully-built
    /// packument, and a panic mid-`push` can't leave a half-written one.
    fn lock(&self) -> MutexGuard<'_, DerivedMemo> {
        self.0.memo.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn find(memo: &DerivedMemo, policy_key: &str) -> Option<Arc<Package>> {
    memo.iter()
        .find(|(key, _)| key == policy_key)
        .map(|(_, derived)| Arc::clone(derived))
}

impl Package {
    pub async fn fetch_from_registry(
        name: &str,
        http_client: &ThrottledClient,
        registry: &str,
        auth_headers: &AuthHeaders,
    ) -> Result<Self, RegistryError> {
        let encoded_name = pnpm_network::encode_package_name(name);
        let normalized = normalize_registry_url(registry);
        let url = format!("{normalized}{encoded_name}"); // TODO: use reqwest URL directly
        let network_error = |error| NetworkError { error, url: url.clone() };
        // Hold the semaphore permit across send + body consumption so the
        // socket-bound stays effective under concurrent fan-out. See the
        // doc comment on `ThrottledClientGuard`.
        let guard = http_client.acquire_for_url(&url).await.map_err(network_error)?;
        let mut request = guard
            .get(&url)
            .header(
                "accept",
                "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*",
            );
        if let Some(value) = auth_headers.for_url_with_package(&url, Some(name)) {
            request = request.header("authorization", value);
        }
        request
            .send()
            .await
            .map_err(network_error)?
            // An unknown package answers with a JSON error body, which
            // decodes into neither a `Package` nor a useful message.
            .error_for_status()
            .map_err(network_error)?
            .json::<Package>()
            .await
            .map_err(network_error)?
            .pipe(Ok)
    }

    #[must_use]
    pub fn pinned_version(&self, version_range: &str) -> Option<Arc<PackageVersion>> {
        let range: node_semver::Range = version_range.parse().ok()?;
        // Match on the parsed versions so only winning manifests
        // hydrate from their raw fragments.
        self.versions
            .semver_order()
            .descending()
            .filter(|(_, version)| version.satisfies(&range))
            .find_map(|(index, _)| self.versions.get(self.versions.key(index)))
    }

    /// Manifest under `dist-tags.latest`, or `None`, registry-served
    /// data must not be able to panic the process.
    #[must_use]
    pub fn latest(&self) -> Option<Arc<PackageVersion>> {
        self.versions.get(self.dist_tags.get("latest")?)
    }

    /// The version behind `dist-tags.latest` and why its manifest
    /// failed to decode, when the packument lists that version but
    /// pnpm can't parse it.
    ///
    /// `None` covers every healthy case as well as a genuinely dangling
    /// tag, so a caller that has already failed to resolve `latest` can
    /// use this to tell "the registry serves a manifest pnpm can't read"
    /// apart from "the tag points at nothing".
    #[must_use]
    pub fn latest_decode_error(&self) -> Option<(&str, String)> {
        let version = self.dist_tag("latest")?;
        Some((version, self.versions.decode_error(version)?))
    }
}

#[cfg(test)]
mod tests;
