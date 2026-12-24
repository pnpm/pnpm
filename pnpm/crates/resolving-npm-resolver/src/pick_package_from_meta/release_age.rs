use super::{
    RegistryPackageSpec,
    RegistryPackageSpecType,
    semver_range::cached_range,
};
use node_semver::Version;
use pnpm_registry::{
    DerivedPackuments,
    Package,
    PackageVersions,
};
use pnpm_resolving_resolver_base::{
    ResolveOptions,
    UpdateBehavior,
    parse_packument_timestamp,
};
use pnpm_version_policy::{
    PackageVersionPolicy,
    PolicyMatch,
};
use std::{
    cell::OnceCell,
    sync::Arc,
};

/// What the `publishedBy` cutoff leaves visible, as computed by
/// [`apply_published_by_policy`].
pub(crate) struct PublishedByView {
    /// The narrowed packument, or `None` when the input is already the
    /// view: the policy excludes the package wholesale, or the cutoff
    /// could not be applied.
    pub(crate) filtered: Option<Arc<Package>>,

    /// The cutoff could not be applied: the metadata is abbreviated, so
    /// there are no per-version timestamps to filter on, or its `time` map
    /// leaves some versions undated and the caller did not admit them.
    /// Whether that is fatal is the caller's call, the pick needs full
    /// metadata to honor the cutoff, while a caller reasoning about a pick
    /// that already succeeded knows the versions cleared the cutoff some
    /// other way.
    pub(crate) needs_full_metadata: bool,
}

/// Narrow `meta` to the versions the `cutoff` admits, honoring the
/// exclusion policy: a package the policy excludes wholesale keeps its
/// unfiltered metadata, and versions the policy names explicitly stay
/// in regardless of their age.
///
/// Every consumer of the cutoff goes through here so they agree on what
/// the policy admits, a baseline that filters differently from the
/// pick would misreport why a version was chosen.
#[must_use]
pub(crate) fn apply_published_by_policy(
    meta: &Package,
    cutoff: jiff::Timestamp,
    exclude: Option<&PackageVersionPolicy>,
    undated: UndatedVersions,
    latest_fallback: LatestFallback,
) -> PublishedByView {
    let exclude_result = exclude.map_or(PolicyMatch::No, |policy| policy.matches(&meta.name));
    if matches!(exclude_result, PolicyMatch::AnyVersion) {
        return PublishedByView { filtered: None, needs_full_metadata: false };
    }
    if meta.time.is_none()
        || (undated == UndatedVersions::NeedFullMetadata && !meta.dates_every_version())
    {
        return PublishedByView { filtered: None, needs_full_metadata: true };
    }
    let trusted = match &exclude_result {
        PolicyMatch::ExactVersions(versions) => Some(versions.as_slice()),
        _ => None,
    };
    PublishedByView {
        filtered: Some(filter_by_publish_date(meta, cutoff, trusted, undated, latest_fallback)),
        needs_full_metadata: false,
    }
}

/// How the `publishedBy` filter treats a version the packument's `time` map
/// does not date, when the map dates other versions.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum UndatedVersions {
    /// Report the packument as needing full metadata, which may date them.
    #[default]
    NeedFullMetadata,
    /// Keep them, leaving the missing-time decision to the caller.
    Admit,
}

/// Where `latest` moves when the cutoff hides the stable version it names
/// and leaves no other stable version of that major.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LatestFallback {
    /// To a prerelease of that major, ahead of a stable version of a lower
    /// major.
    #[default]
    NewestMajor,
    /// To a stable version of a lower major, so that a project on a stable
    /// version does not move to a prerelease. Without one, `latest` moves as
    /// under [`LatestFallback::NewestMajor`].
    Stable,
}

impl LatestFallback {
    /// The fallback for a project that uses `version`.
    #[must_use]
    pub fn for_version_in_use(version: &Version) -> Self {
        if version.pre_release.is_empty() { Self::Stable } else { Self::NewestMajor }
    }

    /// The fallback for a project that declares `spec`, judged by the lowest
    /// version the declaration admits. A dist-tag does not tell which version
    /// the project uses.
    #[must_use]
    pub fn for_declared_spec(spec: &RegistryPackageSpec) -> Self {
        let lowest = match spec.spec_type {
            RegistryPackageSpecType::Version => Version::parse(&spec.fetch_spec).ok(),
            RegistryPackageSpecType::Range => {
                cached_range(&spec.fetch_spec).and_then(|range| range.min_version())
            }
            RegistryPackageSpecType::Tag => None,
        };
        lowest
            .as_ref()
            .map(Self::for_version_in_use)
            .unwrap_or_default()
    }

    /// The fallback for resolving `spec` under `opts`, judged by the version
    /// the project has, or by what it declares when an update to latest starts
    /// from the declaration alone.
    pub(crate) fn for_resolution(spec: &RegistryPackageSpec, opts: &ResolveOptions) -> Self {
        if opts.policy.published_by.is_none() {
            return Self::default();
        }
        if let Some(version) = &opts.version.version_in_use {
            return Self::for_version_in_use(version);
        }
        let locked = opts.refresh.current_pkg
            .as_ref()
            .filter(|current| current.name.as_deref() == Some(spec.name.as_str()))
            .and_then(|current| Version::parse(current.version.as_deref()?).ok());
        match locked {
            Some(version) => Self::for_version_in_use(&version),
            None if opts.refresh.update == UpdateBehavior::Latest => Self::for_declared_spec(spec),
            None => Self::default(),
        }
    }
}

/// Filter a packument to versions published at or before `cutoff`,
/// then rewrite each `dist-tag` to the highest within-cutoff version no
/// newer than the original target that keeps the tag's major (any major
/// for `latest`) and prerelease-ness, preferring non-deprecated versions.
/// A stable target may also fall back to a prerelease of its major, which
/// ranks above a stable version of a lower major.
///
/// The result is memoized on `meta` (see [`DerivedPackuments`]) and
/// shared between callers, so it is handed back behind an [`Arc`]:
/// every caller of one cutoff and trusted-version list gets the same
/// document, whose version manifests are the ones `meta` holds.
///
/// Panics if `meta.time` is `None`. Go through
/// the published-by policy, which reports abbreviated metadata as
/// `needs_full_metadata` rather than filtering it.
#[must_use]
pub fn filter_pkg_metadata_by_publish_date(
    meta: &Package,
    cutoff: jiff::Timestamp,
    trusted_versions: Option<&[String]>,
) -> Arc<Package> {
    filter_by_publish_date(
        meta,
        cutoff,
        trusted_versions,
        UndatedVersions::NeedFullMetadata,
        LatestFallback::NewestMajor,
    )
}

/// [`filter_pkg_metadata_by_publish_date`], keeping undated versions when
/// `undated` admits them and moving `latest` as `latest_fallback` says.
fn filter_by_publish_date(
    meta: &Package,
    cutoff: jiff::Timestamp,
    trusted_versions: Option<&[String]>,
    undated: UndatedVersions,
    latest_fallback: LatestFallback,
) -> Arc<Package> {
    let mut policy_key = publish_date_policy_key(cutoff, trusted_versions);
    // The cutoff leads the key with a digit or a minus sign, so this prefix
    // cannot collide with a key that does not admit undated versions.
    if undated == UndatedVersions::Admit {
        policy_key.insert_str(0, "undated\0");
    }
    let filtered = meta.derived.get_or_derive(&policy_key, || {
        filter_pkg_metadata_by_publish_date_uncached(meta, cutoff, trusted_versions, undated)
    });
    if latest_fallback == LatestFallback::NewestMajor {
        return filtered;
    }
    if !moved_to_prerelease(meta, &filtered, "latest") {
        return filtered;
    }
    policy_key.insert_str(0, "stable\0");
    meta.derived.get_or_derive(&policy_key, || {
        let mut dist_tags = filtered.dist_tags.clone();
        if let Some(stable) = stable_latest_fallback(meta, &filtered) {
            dist_tags.insert("latest".to_string(), stable);
        }
        Package { dist_tags, derived: DerivedPackuments::default(), ..(*filtered).clone() }
    })
}

/// Whether `filtered` moved `tag` from a stable version of `meta` to a
/// prerelease.
fn moved_to_prerelease(meta: &Package, filtered: &Package, tag: &str) -> bool {
    let target = |package: &Package| Version::parse(package.dist_tag(tag)?).ok();
    let (Some(before), Some(after)) = (target(meta), target(filtered)) else {
        return false;
    };
    before.pre_release.is_empty() && !after.pre_release.is_empty()
}

/// The stable version `latest` moves to under [`LatestFallback::Stable`], or
/// `None` when no stable version is left. A version whose manifest does not
/// decode could not be picked, so the next one stands in for it.
fn stable_latest_fallback(meta: &Package, filtered: &Package) -> Option<String> {
    let target = meta.dist_tag("latest")?;
    let mut versions = filtered.versions.clone();
    loop {
        let stable = DistTagCandidates::of_package_versions(&versions)
            .repoint_within(
                &[TagCandidateTier::SameLane, TagCandidateTier::LowerMajor],
                "latest",
                target,
                DistTagReach::UpToTarget,
                |candidate| versions.is_deprecated(candidate),
            )?
            .to_string();
        if versions.get(&stable).is_some() {
            return Some(stable);
        }
        versions = versions.filtered(|version| version != stable);
    }
}

/// Every input the filter's output depends on, in one string: the same
/// packument is served to installs whose cutoff or trusted versions
/// differ, and they must not read each other's view.
///
/// The cutoff goes in at the precision it is compared at: it comes from
/// `Timestamp::now()` and packument timestamps parse to the same resolution,
/// so a key rounded to the millisecond would let two cutoffs that keep
/// different versions share one derived packument.
pub(super) fn publish_date_policy_key(
    cutoff: jiff::Timestamp,
    trusted_versions: Option<&[String]>,
) -> String {
    let mut key = format!("{}.{}", cutoff.as_second(), cutoff.subsec_nanosecond());
    for trusted in trusted_versions.unwrap_or_default() {
        key.push('\0');
        key.push_str(trusted);
    }
    key
}

pub(super) fn filter_pkg_metadata_by_publish_date_uncached(
    meta: &Package,
    cutoff: jiff::Timestamp,
    trusted_versions: Option<&[String]>,
    undated: UndatedVersions,
) -> Package {
    let time = meta.time
        .as_ref()
        .expect(
            "filter_pkg_metadata_by_publish_date called without `time`; \
         caller must check before invoking",
        );

    filter_pkg_metadata_versions_with_dist_tag_bound(
        meta,
        |version| {
            let mature = time
                .get(version)
                .and_then(serde_json::Value::as_str)
                .and_then(parse_packument_timestamp)
                .is_some_and(|date| date <= cutoff);
            let trusted = trusted_versions.is_some_and(|allow| {
                pnpm_version_policy::lists_policy_version(allow, version)
            });
            let admitted_undated = undated == UndatedVersions::Admit && meta.is_undated(version);
            mature || trusted || admitted_undated
        },
        true,
    )
}

/// Filter a packument's versions by string while keeping dist-tags
/// usable. Tags that still point at a kept version are preserved; tags
/// whose target was removed are rewritten using the generic dist-tag
/// rules: `latest` may move to the best remaining version across any
/// major, while other tags stay within the removed target's
/// major/prerelease lane.
#[must_use]
pub fn filter_pkg_metadata_versions(meta: &Package, keep: impl FnMut(&str) -> bool) -> Package {
    filter_pkg_metadata_versions_with_dist_tag_bound(meta, keep, false)
}

pub(super) fn filter_pkg_metadata_versions_with_dist_tag_bound(
    meta: &Package,
    mut keep: impl FnMut(&str) -> bool,
    bound_dist_tags: bool,
) -> Package {
    // Decide on version strings alone; slots move as raw fragments, so
    // the filter never hydrates a manifest.
    let filtered_versions = meta.versions.filtered(|version| keep(version));
    let dist_tags = repopulate_dist_tags(meta, &filtered_versions, bound_dist_tags);

    Package {
        name: meta.name.clone(),
        dist_tags,
        versions: filtered_versions,
        time: meta.time.clone(),
        modified: meta.modified.clone(),
        etag: meta.etag.clone(),
        homepage: meta.homepage.clone(),
        mutex: std::sync::Arc::clone(&meta.mutex),
        derived: DerivedPackuments::default(),
    }
}

pub(super) fn repopulate_dist_tags(
    meta: &Package,
    filtered_versions: &PackageVersions,
    bound_dist_tags: bool,
) -> std::collections::HashMap<String, String> {
    let mut dist_tags_within_date = std::collections::HashMap::new();
    // The candidates are built once a tag has to move, from the semver
    // order the filtered view's picks share, so no version is parsed
    // again. Deprecation goes through [`PackageVersions::is_deprecated`]
    // instead of hydrating each candidate's manifest; the hydration per
    // comparison dominated warm-resolve CPU on packuments with
    // out-of-cutoff dist-tags.
    let mut candidates: Option<DistTagCandidates<'_>> = None;
    for (tag, version) in &meta.dist_tags {
        if filtered_versions.contains_key(version) {
            dist_tags_within_date.insert(tag.clone(), version.clone());
            continue;
        }
        let candidates = candidates.get_or_insert_with(|| {
            DistTagCandidates::of_package_versions(filtered_versions)
        });
        let reach =
            if bound_dist_tags { DistTagReach::UpToTarget } else { DistTagReach::AnyVersion };
        let best = candidates.repoint(tag, version, reach, |candidate| {
            filtered_versions.is_deprecated(candidate)
        });
        if let Some(best) = best {
            dist_tags_within_date.insert(tag.clone(), best.to_string());
        }
    }
    dist_tags_within_date
}

/// The versions a filter kept, as stand-ins for the dist-tags whose
/// targets it removed.
///
/// This is the one rule for moving a dist-tag off a version a policy
/// hides: the pnpm CLI applies it to `minimumReleaseAge`, and a registry
/// that hides versions applies it to the documents it serves, so both
/// agree on where a tag points.
pub struct DistTagCandidates<'a> {
    ranked: RankedCandidates<'a>,
    /// Each ranked candidate's deprecation flag once
    /// [`DistTagCandidates::repoint`] asks for it, in rank order.
    deprecated: Box<[OnceCell<bool>]>,
}

/// The kept versions that parse as semver, from the highest to the lowest.
enum RankedCandidates<'a> {
    /// A packument's own versions, in the order
    /// [`PackageVersions::semver_order`] keeps for its picks. Equal
    /// versions rank in the lexical order of their strings.
    Packument(&'a PackageVersions),
    /// Versions a caller listed, each beside its spelling. Equal versions
    /// rank in the order they were listed.
    Listed(Vec<(Version, &'a str)>),
}

/// How far [`DistTagCandidates::repoint`] may move a dist-tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistTagReach {
    /// To versions no newer than the tag's target.
    UpToTarget,
    /// To any version, newer than the target included.
    AnyVersion,
}

impl DistTagReach {
    /// Whether a tag pointing at `target` may move to `candidate`.
    fn admits(self, candidate: &Version, target: &Version) -> bool {
        match self {
            DistTagReach::UpToTarget => candidate <= target,
            DistTagReach::AnyVersion => true,
        }
    }
}

impl<'a> DistTagCandidates<'a> {
    /// Parse and rank the kept versions. A version that is not valid
    /// semver is never a stand-in.
    pub fn new(kept_versions: impl IntoIterator<Item = &'a str>) -> Self {
        let mut listed: Vec<(Version, &'a str)> = kept_versions
            .into_iter()
            .filter_map(|raw| Some((Version::parse(raw).ok()?, raw)))
            .collect();
        // The sort is stable, so equal versions keep the order they were
        // listed in.
        listed.sort_by(|(left, _), (right, _)| right.cmp(left));
        Self::from_ranked(RankedCandidates::Listed(listed))
    }

    /// The versions of a packument, ranked by the semver order its picks
    /// share rather than parsed again.
    fn of_package_versions(versions: &'a PackageVersions) -> Self {
        Self::from_ranked(RankedCandidates::Packument(versions))
    }

    fn from_ranked(ranked: RankedCandidates<'a>) -> Self {
        let count = match &ranked {
            RankedCandidates::Packument(versions) => versions.semver_order().len(),
            RankedCandidates::Listed(listed) => listed.len(),
        };
        let deprecated = vec![OnceCell::new(); count].into_boxed_slice();
        DistTagCandidates { ranked, deprecated }
    }

    /// The version a dropped dist-tag moves to: the highest candidate of the
    /// tag's own major and prerelease-ness, preferring a non-deprecated one.
    /// `latest` may also move to another major. A tag that pointed at a stable
    /// version may move to a prerelease of its major that precedes it, which
    /// ranks above any stable version of a lower major: when `1.0.0` is too
    /// new, `1.0.0-beta.4` is what `latest` named before it, not `0.0.1`.
    /// `reach` says whether the tag may move forward past `target`. Among
    /// equal versions, the one that ranks first wins.
    ///
    /// Candidates are walked from the highest version down, best tier
    /// first, so `is_deprecated` is asked only until the first candidate
    /// that is not deprecated, and at most once per candidate per instance.
    /// `None` when `target` is not valid semver or no candidate qualifies.
    pub fn repoint(
        &self,
        tag: &str,
        target: &str,
        reach: DistTagReach,
        is_deprecated: impl Fn(&str) -> bool,
    ) -> Option<&'a str> {
        const EVERY_TIER: [TagCandidateTier; 3] = [
            TagCandidateTier::SameLane,
            TagCandidateTier::PrereleaseOfMajor,
            TagCandidateTier::LowerMajor,
        ];
        self.repoint_within(&EVERY_TIER, tag, target, reach, is_deprecated)
    }

    /// [`DistTagCandidates::repoint`] to a candidate of `tiers`, which are
    /// listed best first.
    fn repoint_within(
        &self,
        tiers: &[TagCandidateTier],
        tag: &str,
        target: &str,
        reach: DistTagReach,
        is_deprecated: impl Fn(&str) -> bool,
    ) -> Option<&'a str> {
        let original = Version::parse(target).ok()?;
        match &self.ranked {
            RankedCandidates::Packument(versions) => {
                let versions: &'a PackageVersions = versions;
                let descending = || {
                    versions
                        .semver_order()
                        .descending()
                        .map(|(index, version)| (versions.key(index), version))
                };
                self.walk(descending, tiers, tag, &original, reach, &is_deprecated)
            }
            RankedCandidates::Listed(listed) => {
                let descending = || {
                    listed
                        .iter()
                        .map(|(version, raw)| (*raw, version))
                };
                self.walk(descending, tiers, tag, &original, reach, &is_deprecated)
            }
        }
    }

    /// [`DistTagCandidates::repoint_within`] over the candidates `descending`
    /// yields, from the highest version to the lowest.
    fn walk<'version, Candidates>(
        &self,
        descending: impl Fn() -> Candidates,
        tiers: &[TagCandidateTier],
        tag: &str,
        original: &Version,
        reach: DistTagReach,
        is_deprecated: &impl Fn(&str) -> bool,
    ) -> Option<&'a str>
    where
        Candidates: Iterator<Item = (&'a str, &'version Version)>,
    {
        let in_tier = |tier: TagCandidateTier| {
            descending()
                .zip(self.deprecated.iter())
                .filter(move |((_, candidate), _)| {
                    reach.admits(candidate, original)
                        && tag_candidate_tier(tag, original, candidate) == Some(tier)
                })
                .map(|((raw, _), deprecated)| (raw, deprecated))
        };
        tiers
            .iter()
            .find_map(|&tier| {
                in_tier(tier)
                    .find(|(raw, deprecated)| !*deprecated.get_or_init(|| is_deprecated(raw)))
            })
            .or_else(|| {
                tiers
                    .iter()
                    .find_map(|&tier| in_tier(tier).next())
            })
            .map(|(raw, _)| raw)
    }
}

/// How well a candidate stands in for a dropped dist-tag target, worst
/// first. [`DistTagCandidates::repoint`] compares the tier before the version.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TagCandidateTier {
    /// Same prerelease-ness as the target, on a lower major (`latest` only).
    LowerMajor,
    /// A prerelease of the stable target's major, below the target.
    PrereleaseOfMajor,
    /// Same prerelease-ness as the target, on its major or a higher one
    /// (`latest` only for a different major).
    SameLane,
}

fn tag_candidate_tier(
    tag: &str,
    original: &Version,
    candidate: &Version,
) -> Option<TagCandidateTier> {
    let original_is_prerelease = !original.pre_release.is_empty();
    let candidate_is_prerelease = !candidate.pre_release.is_empty();
    if candidate_is_prerelease == original_is_prerelease {
        return if candidate.major == original.major {
            Some(TagCandidateTier::SameLane)
        } else if tag != "latest" {
            None
        } else if candidate.major > original.major {
            Some(TagCandidateTier::SameLane)
        } else {
            Some(TagCandidateTier::LowerMajor)
        };
    }
    (candidate_is_prerelease && candidate.major == original.major && candidate < original)
        .then_some(TagCandidateTier::PrereleaseOfMajor)
}
