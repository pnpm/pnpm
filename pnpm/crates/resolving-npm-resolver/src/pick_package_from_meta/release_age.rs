use super::{
    Arc,
    DerivedPackuments,
    OnceCell,
    Package,
    PackageVersionPolicy,
    PackageVersions,
    PolicyMatch,
    Version,
    parse_packument_timestamp,
};

/// What the `publishedBy` cutoff leaves visible, as computed by
/// [`apply_published_by_policy`].
pub(crate) struct PublishedByView {
    /// The narrowed packument, or `None` when the input is already the
    /// view: the policy excludes the package wholesale, or the cutoff
    /// could not be applied.
    pub(crate) filtered: Option<Arc<Package>>,

    /// The cutoff could not be applied: the metadata is abbreviated, so
    /// there are no per-version timestamps to filter on. Whether that
    /// is fatal is the caller's call, the pick needs full metadata to
    /// honor the cutoff, while a caller reasoning about a pick that
    /// already succeeded knows the versions cleared the cutoff some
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
) -> PublishedByView {
    let exclude_result = exclude.map_or(PolicyMatch::No, |policy| policy.matches(&meta.name));
    if matches!(exclude_result, PolicyMatch::AnyVersion) {
        return PublishedByView { filtered: None, needs_full_metadata: false };
    }
    if meta.time.is_none() {
        return PublishedByView { filtered: None, needs_full_metadata: true };
    }
    let trusted = match &exclude_result {
        PolicyMatch::ExactVersions(versions) => Some(versions.as_slice()),
        _ => None,
    };
    PublishedByView {
        filtered: Some(filter_pkg_metadata_by_publish_date(meta, cutoff, trusted)),
        needs_full_metadata: false,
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
    let policy_key = publish_date_policy_key(cutoff, trusted_versions);
    meta.derived.get_or_derive(&policy_key, || {
        filter_pkg_metadata_by_publish_date_uncached(meta, cutoff, trusted_versions)
    })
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
            mature || trusted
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
    // Candidates are parsed once per filter call and shared by every
    // repopulated tag. Deprecation goes through
    // [`PackageVersions::is_deprecated`] instead of hydrating each
    // candidate's manifest; the hydration per comparison dominated
    // warm-resolve CPU on packuments with out-of-cutoff dist-tags.
    let mut candidates: Option<DistTagCandidates<'_>> = None;
    for (tag, version) in &meta.dist_tags {
        if filtered_versions.contains_key(version) {
            dist_tags_within_date.insert(tag.clone(), version.clone());
            continue;
        }
        let candidates = candidates.get_or_insert_with(|| {
            DistTagCandidates::new(filtered_versions.keys().map(String::as_str))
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
    candidates: Vec<TagCandidate<'a>>,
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

/// A kept version, its raw spelling, and its deprecation flag once
/// something asks for it.
type TagCandidate<'a> = (Version, &'a str, OnceCell<bool>);

impl<'a> DistTagCandidates<'a> {
    /// Parse the kept versions. A version that is not valid semver is
    /// never a stand-in.
    pub fn new(kept_versions: impl IntoIterator<Item = &'a str>) -> Self {
        let candidates = kept_versions
            .into_iter()
            .filter_map(|raw| Some((Version::parse(raw).ok()?, raw, OnceCell::new())))
            .collect();
        Self { candidates }
    }

    /// The version a dropped dist-tag moves to: the highest candidate of the
    /// tag's own major and prerelease-ness, preferring a non-deprecated one.
    /// `latest` may also move to another major. A tag that pointed at a stable
    /// version may move to a prerelease of its major that precedes it, which
    /// ranks above any stable version of a lower major: when `1.0.0` is too
    /// new, `1.0.0-beta.4` is what `latest` named before it, not `0.0.1`.
    /// `reach` says whether the tag may move forward past `target`.
    ///
    /// `is_deprecated` is asked at most once per candidate per instance.
    /// `None` when `target` is not valid semver or no candidate qualifies.
    pub fn repoint(
        &self,
        tag: &str,
        target: &str,
        reach: DistTagReach,
        is_deprecated: impl Fn(&str) -> bool,
    ) -> Option<&'a str> {
        let original = Version::parse(target).ok()?;
        let deprecated =
            |slot: &TagCandidate<'a>| -> bool { *slot.2.get_or_init(|| is_deprecated(slot.1)) };
        let eligible = self.candidates
            .iter()
            .filter_map(|slot| {
                let candidate = &slot.0;
                if !reach.admits(candidate, &original) {
                    return None;
                }
                Some((slot, tag_candidate_tier(tag, &original, candidate)?))
            });
        let mut best: Option<(&TagCandidate<'a>, TagCandidateTier)> = None;
        for (slot, tier) in eligible {
            let Some((best_slot, best_tier)) = best else {
                best = Some((slot, tier));
                continue;
            };
            let best_deprecated = deprecated(best_slot);
            let candidate_deprecated = deprecated(slot);
            let candidate_wins = if best_deprecated == candidate_deprecated {
                (tier, &slot.0) > (best_tier, &best_slot.0)
            } else {
                best_deprecated
            };
            if candidate_wins {
                best = Some((slot, tier));
            }
        }
        best.map(|(slot, _)| slot.1)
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
