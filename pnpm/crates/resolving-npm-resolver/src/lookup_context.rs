//! Per-install dedup caches for the npm verifier's
//! publish-timestamp and trust-history lookups.
//!
//! Verifying many `(name, version)` pairs in one
//! install should pay the disk/network costs at most once per
//! `(registry, name)` pair (for package-scoped lookups) or once per
//! `(registry, name, version)` triple (for the final published-at
//! answer). The outer `tokio::sync::Mutex` guards the slot map; each
//! slot is an [`Arc<tokio::sync::OnceCell<T>>`] so two verifier tasks
//! that race for the same key share one in-flight fetch, the second
//! caller awaits the same init future instead of starting a duplicate.
//! This is a `Map<string, Promise<T>>` singleflight pattern;
//! the outer mutex is dropped before the await so unrelated keys stay
//! unblocked.
//!
use std::{
    collections::HashMap,
    sync::Arc,
};

use ssri::Integrity;
use tokio::sync::{
    Mutex,
    OnceCell,
};

/// Per-version time map keyed by version string. The verifier only
/// reads the publish timestamp for a specific version, so storing
/// `String` per entry is enough, the rest of the package's `time`
/// payload (`created`, `modified`, the reserved `unpublished` key)
/// is irrelevant to the policy.
pub(crate) type PublishedAtTimeMap = HashMap<String, String>;

/// The publish times of a full packument, as the verifier's last-resort
/// lookup reads them.
#[derive(Debug)]
pub(crate) struct FullMetaTime {
    /// `None` when the registry sent no `time` field.
    pub time: Option<PublishedAtTimeMap>,
    /// The listed versions the registry does not date. A version that is
    /// neither dated nor listed is not published.
    pub undated_versions: std::collections::HashSet<String>,
}

/// The fields the verifier needs from the abbreviated packument.
///
/// One is kept for every package of the lockfile until the install ends, and
/// it covers every published version, so what it holds per version is kept
/// small.
#[derive(Debug)]
pub(crate) struct AbbreviatedMetaProjection {
    pub modified: Option<String>,
    /// Every published version, sorted by version.
    pub versions: Vec<(Box<str>, VersionProjection)>,
    /// version → publish timestamp from the document's `time` map.
    /// `None` for a pnpr document whose clamped dates cannot answer the
    /// release-age window.
    pub version_time: Option<HashMap<String, String>>,
}

impl AbbreviatedMetaProjection {
    /// What the packument lists for `version`, or `None` when it is not
    /// published.
    pub fn version(&self, version: &str) -> Option<&VersionProjection> {
        let index = self.versions
            .binary_search_by(|(candidate, _)| candidate.as_ref().cmp(version))
            .ok()?;
        Some(&self.versions[index].1)
    }
}

#[derive(Debug)]
pub(crate) struct VersionProjection {
    pub artifact: ProjectedArtifact,
    /// Carried so the verifier can surface tarball work estimates to fetch
    /// scheduling (the verifier's [`ObservedDistStats`] sink) without a second
    /// metadata round-trip.
    ///
    /// [`ObservedDistStats`]: crate::ObservedDistStats
    pub stats: crate::DistStats,
}

/// A version's `dist`, reduced to what its [`RegistryArtifactHistory`] needs.
#[derive(Debug)]
pub(crate) enum ProjectedArtifact {
    /// A version outside the revision protocol. Its integrity is left out:
    /// the verifier compares integrities only between revisions.
    Unrevisioned {
        tarball: Option<Box<str>>,
        install_v2: Option<pnpm_registry::InstallV2Entry>,
    },
    Revisioned(Box<RegistryArtifactHistory>),
}

impl ProjectedArtifact {
    pub fn to_history(&self) -> RegistryArtifactHistory {
        match self {
            Self::Unrevisioned { tarball, install_v2 } => RegistryArtifactHistory {
                current: RegistryArtifact {
                    tarball: tarball.as_deref().map(str::to_owned),
                    ..RegistryArtifact::default()
                },
                revisions: Vec::new(),
                install_v2: *install_v2,
            },
            Self::Revisioned(history) => RegistryArtifactHistory::clone(history),
        }
    }
}

/// The fields of a full packument the trust check reads, one evidence
/// rank per version instead of a manifest, so a projection kept for every
/// package of a large lockfile stays small. Read through
/// [`crate::TrustHistory`].
#[derive(Debug)]
pub(crate) struct TrustHistoryProjection {
    pub name: String,
    /// version → publish timestamp; `None` when the packument has no `time`.
    pub time: Option<PublishedAtTimeMap>,
    /// Every listed version, sorted by version, with its trust evidence.
    pub evidence: Vec<(String, ProjectedTrust)>,
}

/// The trust evidence of one listed version.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ProjectedTrust {
    Decoded(Option<crate::TrustEvidence>),
    /// The trust fields do not decode. The trust check fails closed on it.
    Undecodable,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct RegistryArtifactHistory {
    pub current: RegistryArtifact,
    pub revisions: Vec<RegistryArtifact>,
    pub install_v2: Option<pnpm_registry::InstallV2Entry>,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct RegistryArtifact {
    pub revision: Option<serde_json::Value>,
    pub integrity: Option<Integrity>,
    pub tarball: Option<String>,
}

/// Slot map of singleflight cells. Outer mutex guards lookup/insert;
/// each cell is shared so concurrent verifier tasks that race on the
/// same key wait on a single in-flight init.
pub(crate) type SingleflightMap<Value> = Mutex<HashMap<String, Arc<OnceCell<Value>>>>;

/// Per-install dedup of the lookups the verifier issues.
///
/// Each `HashMap` is keyed by a per-cache string composed from
/// `registry`, `name`, and (for `published_at`) `version`. They are
/// joined with a `\x00` separator to sidestep any collision with
/// legal URL/name characters.
#[derive(Debug, Default)]
pub(crate) struct PublishedAtLookupContext {
    pub published_at: SingleflightMap<Result<Option<String>, String>>,
    pub full_meta: SingleflightMap<Result<Arc<FullMetaTime>, String>>,
    pub full_meta_for_trust: SingleflightMap<Result<Arc<TrustHistoryProjection>, String>>,
    /// `Ok(projection)` on a successful fetch, `Err(reason)` on a fetch
    /// failure (auth/network/5xx). The error is carried as a value rather than
    /// discarded so the tarball-URL check can tell a transport failure apart
    /// from a version genuinely absent from the metadata; the age shortcut
    /// ignores it and falls back to per-version lookups.
    pub abbreviated_meta: SingleflightMap<Result<Arc<AbbreviatedMetaProjection>, String>>,
    pub release_records: SingleflightMap<Result<Option<Integrity>, String>>,
    pub local_meta: SingleflightMap<Option<Arc<PublishedAtTimeMap>>>,
    /// Package-level `Last-Modified` header from a packument `HEAD`
    /// probe, keyed per `(registry, name)`. `None` for a probe the
    /// registry answered without the header (or not at all), the
    /// caller falls through to the metadata-backed layers.
    pub head_modified: SingleflightMap<Option<String>>,
}

impl PublishedAtLookupContext {
    pub(crate) fn new() -> Self {
        Self::default()
    }
}

/// The lookups [`crate::NpmResolutionVerifier`] deduplicates, shared by the
/// verifiers of several installs of one command. Only what the registry
/// answered is shared, and each verifier still applies its own policy to it,
/// so the verifiers sharing one must reach the registries with the same
/// credentials.
#[derive(Debug, Default, Clone)]
pub struct VerifierLookups(Arc<PublishedAtLookupContext>);

impl VerifierLookups {
    /// The context a verifier looks up through: the one `lookups` shares, or
    /// one of its own.
    pub(crate) fn context_or_new(lookups: Option<&Self>) -> Arc<PublishedAtLookupContext> {
        lookups
            .map(|lookups| Arc::clone(&lookups.0))
            .unwrap_or_else(|| Arc::new(PublishedAtLookupContext::new()))
    }
}

/// `\x00`-joined cache key for `(registry, name)` package-scoped
/// lookups, of the form `${registry}\x00${name}`.
pub(crate) fn package_key(registry: &str, name: &str) -> String {
    format!("{registry}\x00{name}")
}

/// `\x00`-joined cache key for `(registry, name, version)` lookups, of
/// the form `${registry}\x00${name}\x00${version}`.
pub(crate) fn version_key(registry: &str, name: &str, version: &str) -> String {
    format!("{registry}\x00{name}\x00{version}")
}
