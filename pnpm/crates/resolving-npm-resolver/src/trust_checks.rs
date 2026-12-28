//! Trust-downgrade detection.
//!
//! The check walks every published version of a package whose
//! publish time is strictly before the version under inspection,
//! asking [`get_trust_evidence`] which "rank" of evidence each
//! version exposes. The strongest rank seen across the prior history
//! is the "baseline." If the current version's rank is lower than the
//! baseline, that's a trust *downgrade* (supply-chain incident
//! signal) and the verifier rejects the entry with
//! [`crate::TRUST_DOWNGRADE_VIOLATION_CODE`].

use derive_more::{
    Display,
    Error,
};
use jiff::Timestamp;
use miette::Diagnostic;
use node_semver::Version;
use pnpm_registry::{
    NpmUser,
    Package,
    PackageDistribution,
    PackageVersion,
    VersionPolicyFields,
    VersionTrustMetadata,
};
use pnpm_resolving_resolver_base::parse_packument_timestamp;
use pnpm_version_policy::PackageVersionPolicy;

use crate::pick_package::{
    SkippedTimeCheck,
    UndatedSubject,
    warn_missing_time_once,
};

/// Rank of supply-chain evidence on a single version. Variants are
/// declared weakest-first so the derived `Ord` matches the trust ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TrustEvidence {
    /// `dist.attestations.provenance` is set.
    Provenance,
    /// `_npmUser.trustedPublisher` and `dist.attestations.provenance`
    /// are both set. Without the attestation the publisher flag is
    /// just metadata a future staged-publish flow could mint, so it
    /// only counts as the stronger signal when the version also
    /// shipped a provenance attestation.
    TrustedPublisher,
    /// `_npmUser.approver` is set. The version was published through a
    /// staged publish requiring a 2FA approval, the strongest signal,
    /// ranked above a trusted publisher.
    StagedPublish,
}

/// Failure surfaced by [`fail_if_trust_downgraded`]. Each variant
/// maps to a `TRUST_*` diagnostic code (`TRUST_CHECK_FAIL` /
/// `TRUST_DOWNGRADE`).
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum TrustViolation {
    /// Reserved for the metadata-shape failures raised with the
    /// `TRUST_CHECK_FAIL` code: missing `time` map, missing per-
    /// version manifest, unparsable publish timestamp. Surfaced as
    /// a "could not be checked" violation reason at the verifier
    /// boundary.
    #[display("trust check failed: {reason}")]
    #[diagnostic(code(ERR_PNPM_RESOLVING_NPM_RESOLVER_TRUST_CHECK_FAILED))]
    TrustCheckFailed {
        #[error(not(source))]
        reason: String,
    },

    /// Earlier versions had stronger trust evidence than the version
    /// being verified, supply-chain incident signal, surfaced with
    /// the `TRUST_DOWNGRADE` code.
    #[display("High-risk trust downgrade for \"{name}@{version}\" (possible package takeover)")]
    #[diagnostic(
        code(ERR_PNPM_TRUST_DOWNGRADE),
        help(
            "Trust checks are based solely on publish date, not semver. A package cannot be installed if any earlier-published version had stronger trust evidence. Earlier versions had {past_pretty}, but this version has {current_pretty}. A trust downgrade may indicate a supply chain incident."
        )
    )]
    TrustDowngrade {
        #[error(not(source))]
        name: String,
        version: String,
        past_pretty: &'static str,
        current_pretty: &'static str,
    },
}

/// Options bundle for [`fail_if_trust_downgraded`].
#[derive(Debug, Default, Clone)]
pub struct TrustCheckOptions<'a> {
    /// Package-version policy that opts specific packages out of
    /// the trust check entirely (`AnyVersion`) or for specific
    /// versions (`ExactVersions`).
    pub trust_policy_exclude: Option<&'a PackageVersionPolicy>,

    /// Maximum age, in minutes, before which the check still
    /// applies. A version older than this skips the check on the
    /// theory that any downgrade would have surfaced by now.
    /// `None` means "always check".
    pub trust_policy_ignore_after_minutes: Option<u64>,

    /// Override for "now" when the check evaluates
    /// `trust_policy_ignore_after_minutes`. Defaults to wall-clock
    /// `Timestamp::now`; tests pin it for determinism.
    pub now: Option<Timestamp>,

    /// The `minimumReleaseAgeIgnoreMissingTime` opt-in, or the registry's own
    /// `missingTime`, which declares that the registry cannot date its
    /// releases. The downgrade check orders history by publish date, so when
    /// the history does not date the version under check the check is skipped
    /// with a warning rather than aborting the install.
    ///
    /// Scoped to a version the history lists. A history that does not list
    /// the version under check does not have it, so that shape keeps failing
    /// closed however this flag is set.
    pub ignore_missing_time_field: bool,

    /// Where the warning about a skipped check goes. `None` drops it.
    pub warn: Option<fn(&str)>,
}

/// The publish history [`fail_if_trust_downgraded`] reads: a packument,
/// or a projection of one that keeps only these fields.
pub trait TrustHistory {
    fn package_name(&self) -> &str;
    /// Whether the registry served a `time` map.
    fn has_publish_times(&self) -> bool;
    fn published_at(&self, version: &str) -> Option<&str>;
    /// Every version the history lists, in any order.
    fn versions(&self) -> impl Iterator<Item = &str>;
    /// Evidence of the version under check. `None` when the history has no
    /// manifest for it.
    fn version_evidence(&self, version: &str) -> Option<Option<TrustEvidence>>;
    /// Evidence of an earlier version. `None` when its trust fields cannot
    /// be decoded.
    fn prior_evidence(&self, version: &str) -> Option<Option<TrustEvidence>>;
}

impl TrustHistory for Package {
    fn package_name(&self) -> &str {
        &self.name
    }

    fn has_publish_times(&self) -> bool {
        self.time.is_some()
    }

    fn published_at(&self, version: &str) -> Option<&str> {
        Package::published_at(self, version)
    }

    fn versions(&self) -> impl Iterator<Item = &str> {
        self.versions.keys().map(String::as_str)
    }

    fn version_evidence(&self, version: &str) -> Option<Option<TrustEvidence>> {
        self.versions.get(version).map(|manifest| get_trust_evidence(&manifest))
    }

    fn prior_evidence(&self, version: &str) -> Option<Option<TrustEvidence>> {
        self.versions.trust_metadata(version).map(get_trust_evidence_compact)
    }
}

/// Reject `version` of `meta` when its trust evidence is weaker
/// than the strongest evidence seen on any earlier-published
/// version.
pub fn fail_if_trust_downgraded(
    meta: &impl TrustHistory,
    version: &str,
    opts: &TrustCheckOptions<'_>,
) -> Result<(), TrustViolation> {
    if is_trust_excluded(meta, version, opts.trust_policy_exclude) {
        return Ok(());
    }

    if lists_undated(meta, version) {
        return missing_trust_time(meta, version, opts);
    }

    let version_date = trust_version_date(meta, version)?;

    // Ignore-after cutoff: a version old enough to be "settled" gets a pass.
    if let Some(ignore_after_minutes) = opts.trust_policy_ignore_after_minutes {
        let now = opts.now.unwrap_or_else(Timestamp::now);
        if minutes_since_publish(now, version_date) > ignore_after_minutes {
            return Ok(());
        }
    }

    let current = meta
        .version_evidence(version)
        .ok_or_else(|| TrustViolation::TrustCheckFailed {
            reason: format!(
                "missing version object for version {version} of {name} in metadata",
                name = meta.package_name(),
            ),
        })?;

    let exclude_prerelease = !is_prerelease(version);
    let current_rank = current.map_or(0u8, trust_rank);
    let strongest_prior =
        detect_strongest_trust_evidence_before(meta, (version, version_date), exclude_prerelease)?;
    fail_if_weaker(meta, version.to_string(), current, strongest_prior)?;
    if let Some(undated) =
        undated_version_outranks(meta, (version, current_rank), exclude_prerelease)?
    {
        return missing_trust_time(meta, undated, opts);
    }
    Ok(())
}

/// Reject `current` evidence of `version` that ranks below `strongest_prior`.
fn fail_if_weaker(
    meta: &impl TrustHistory,
    version: String,
    current: Option<TrustEvidence>,
    strongest_prior: Option<TrustEvidence>,
) -> Result<(), TrustViolation> {
    let Some(strongest_prior) = strongest_prior else { return Ok(()) };
    if current.map_or(0, trust_rank) >= trust_rank(strongest_prior) {
        return Ok(());
    }
    Err(TrustViolation::TrustDowngrade {
        name: meta.package_name().to_string(),
        version,
        past_pretty: pretty_print_trust_evidence(Some(strongest_prior)),
        current_pretty: pretty_print_trust_evidence(current),
    })
}

fn minutes_since_publish(now: Timestamp, published: Timestamp) -> u64 {
    u64::try_from(now.duration_since(published).as_secs()).unwrap_or(0) / 60
}

/// Whether `trustPolicyExclude` waives the check for this version.
fn is_trust_excluded(
    meta: &impl TrustHistory,
    version: &str,
    exclude: Option<&PackageVersionPolicy>,
) -> bool {
    exclude.is_some_and(|policy| policy.matches_version(meta.package_name(), version))
}

/// Map a [`TrustEvidence`] rank to its numeric weight. "No evidence"
/// is modeled as `Option<TrustEvidence>`, so callers compare ranks via
/// `Option::map_or(0, trust_rank)`.
fn trust_rank(evidence: TrustEvidence) -> u8 {
    match evidence {
        TrustEvidence::StagedPublish => 3,
        TrustEvidence::TrustedPublisher => 2,
        TrustEvidence::Provenance => 1,
    }
}

fn pretty_print_trust_evidence(evidence: Option<TrustEvidence>) -> &'static str {
    match evidence {
        Some(TrustEvidence::StagedPublish) => "staged publish",
        Some(TrustEvidence::TrustedPublisher) => "trusted publisher",
        Some(TrustEvidence::Provenance) => "provenance attestation",
        None => "no trust evidence",
    }
}

/// Walk every version published before `current` and return the
/// strongest [`TrustEvidence`] seen. Prereleases are filtered out
/// when the current version is *not* itself a prerelease.
///
/// Versions published at the same time as `current` are ordered by their
/// semver precedence. pnpr's own package document gives every version
/// published before its publish-time window the same time, and without
/// this, no such version would count as earlier than another.
///
/// Fails closed when a prior version's trust metadata cannot be decoded:
/// skipping it could hide the strongest prior evidence and let a trust
/// downgrade pass undetected. Other manifest fields are not hydrated.
fn detect_strongest_trust_evidence_before(
    meta: &impl TrustHistory,
    (current, before_date): (&str, Timestamp),
    exclude_prerelease: bool,
) -> Result<Option<TrustEvidence>, TrustViolation> {
    let current = Version::parse(current).ok();
    let mut best: Option<TrustEvidence> = None;
    // Skip individual versions that lack a publish timestamp rather than
    // aborting the entire history walk: a single prior version with no
    // `time` entry would otherwise mask every earlier version's evidence and
    // allow a downgrade to slip through. Each timestamp is checked in
    // isolation.
    let earlier = meta
        .versions()
        .filter(|version| {
            !(exclude_prerelease && is_prerelease(version))
                && published_before(meta, version, (current.as_ref(), before_date))
        });
    for version in earlier {
        let Some(evidence) = decodable_prior_evidence(meta, version)? else {
            continue;
        };
        // Keep the highest-ranked evidence seen so far. Don't short-
        // circuit on a mid-rank hit: a later version may carry stronger
        // evidence, and missing it would let a real downgrade slip
        // through. Only `StagedPublish` (the maximum rank) ends the
        // walk early.
        if best.is_none_or(|current| trust_rank(evidence) > trust_rank(current)) {
            best = Some(evidence);
            if evidence == TrustEvidence::StagedPublish {
                return Ok(best);
            }
        }
    }
    Ok(best)
}

/// A listed version the history does not date, or dates with a timestamp
/// that does not parse, that carries stronger evidence than `current`. Without a date the history walk cannot tell
/// whether it came first, so the downgrade decision falls to the
/// missing-time policy.
fn undated_version_outranks<'meta>(
    meta: &'meta impl TrustHistory,
    (current, current_rank): (&str, u8),
    exclude_prerelease: bool,
) -> Result<Option<&'meta str>, TrustViolation> {
    let undated = meta
        .versions()
        .filter(|version| {
            *version != current
                && !(exclude_prerelease && is_prerelease(version))
                && meta
                    .published_at(version)
                    .and_then(parse_packument_timestamp)
                    .is_none()
        });
    // Every entry is decoded before an outranking one is reported, so an
    // undecodable entry fails closed whatever order the versions come in.
    let mut outranking = None;
    for version in undated {
        let rank = decodable_prior_evidence(meta, version)?.map_or(0, trust_rank);
        if rank > current_rank && outranking.is_none() {
            outranking = Some(version);
        }
    }
    Ok(outranking)
}

/// The trust evidence of an earlier version. Fails closed when its trust
/// metadata cannot be decoded: skipping it could hide the strongest
/// evidence and let a downgrade pass undetected.
fn decodable_prior_evidence(
    meta: &impl TrustHistory,
    version: &str,
) -> Result<Option<TrustEvidence>, TrustViolation> {
    meta.prior_evidence(version)
        .ok_or_else(|| TrustViolation::TrustCheckFailed {
            reason: format!(
                "undecodable trust metadata for version {version} of {name} in metadata",
                name = meta.package_name(),
            ),
        })
}

/// Whether `version` was published before `current`, published at
/// `current_date`: earlier, or at the same time with a lower semver
/// precedence.
fn published_before(
    meta: &impl TrustHistory,
    version: &str,
    (current, current_date): (Option<&Version>, Timestamp),
) -> bool {
    let Some(published) = meta.published_at(version).and_then(parse_packument_timestamp) else {
        return false;
    };
    published < current_date
        || (published == current_date
            && current
                .zip(Version::parse(version).ok())
                .is_some_and(|(current, version)| version < *current))
}

/// Classify the strongest supply-chain evidence a single version
/// exposes.
#[must_use]
pub fn get_trust_evidence(version: &PackageVersion) -> Option<TrustEvidence> {
    trust_evidence_of(version.npm_user.as_ref(), &version.dist)
}

/// [`get_trust_evidence`] for a resolved version's manifest, as the
/// resolver returns it in `ResolvedPackageInfo::manifest`.
#[must_use]
pub fn get_manifest_trust_evidence(manifest: &serde_json::Value) -> Option<TrustEvidence> {
    let is_set = |pointer: &str| {
        manifest
            .pointer(pointer)
            .is_some_and(|value| !value.is_null())
    };
    classify_trust_evidence(
        is_set("/_npmUser/approver"),
        is_set("/_npmUser/trustedPublisher"),
        is_set("/dist/attestations/provenance"),
    )
}

/// [`get_trust_evidence`] for the policy fields of a version.
#[must_use]
pub(crate) fn get_policy_trust_evidence(fields: &VersionPolicyFields) -> Option<TrustEvidence> {
    trust_evidence_of(fields.npm_user.as_ref(), &fields.dist)
}

fn trust_evidence_of(
    npm_user: Option<&NpmUser>,
    dist: &PackageDistribution,
) -> Option<TrustEvidence> {
    let has_approver = npm_user.and_then(|user| user.approver.as_ref()).is_some();
    let has_provenance = dist.attestations
        .as_ref()
        .and_then(|att| att.provenance.as_ref())
        .is_some();
    let has_trusted_publisher = npm_user.and_then(|user| user.trusted_publisher.as_ref()).is_some();
    classify_trust_evidence(has_approver, has_trusted_publisher, has_provenance)
}

#[must_use]
fn get_trust_evidence_compact(version: &VersionTrustMetadata) -> Option<TrustEvidence> {
    let has_approver = version.npm_user
        .as_ref()
        .and_then(|user| user.approver.as_ref())
        .is_some();
    let has_provenance = version.dist
        .as_ref()
        .and_then(|dist| dist.attestations.as_ref())
        .and_then(|attestations| attestations.provenance.as_ref())
        .is_some();
    let has_trusted_publisher = version.npm_user
        .as_ref()
        .and_then(|user| user.trusted_publisher.as_ref())
        .is_some();
    classify_trust_evidence(has_approver, has_trusted_publisher, has_provenance)
}

fn classify_trust_evidence(
    has_approver: bool,
    has_trusted_publisher: bool,
    has_provenance: bool,
) -> Option<TrustEvidence> {
    if has_approver {
        return Some(TrustEvidence::StagedPublish);
    }
    if has_trusted_publisher && has_provenance {
        return Some(TrustEvidence::TrustedPublisher);
    }
    if has_provenance {
        return Some(TrustEvidence::Provenance);
    }
    None
}

fn is_prerelease(version: &str) -> bool {
    Version::parse(version).is_ok_and(|parsed| !parsed.pre_release.is_empty())
}

#[cfg(test)]
mod tests;

fn trust_version_date(
    meta: &impl TrustHistory,
    version: &str,
) -> Result<Timestamp, TrustViolation> {
    let published_at = meta
        .published_at(version)
        .ok_or_else(|| TrustViolation::TrustCheckFailed {
            reason: format!(
                "missing time for version {version} of {name} in metadata",
                name = meta.package_name(),
            ),
        })?;
    let version_date = parse_packument_timestamp(published_at)
        .ok_or_else(|| TrustViolation::TrustCheckFailed {
            reason: "publish timestamp is not a valid date".to_string(),
        })?;

    Ok(version_date)
}

fn lists_undated(meta: &impl TrustHistory, version: &str) -> bool {
    meta.published_at(version).is_none_or(str::is_empty) && meta.version_evidence(version).is_some()
}

/// Apply the missing-time policy to a check that `undated_version` leaves
/// undecided.
fn missing_trust_time(
    meta: &impl TrustHistory,
    undated_version: &str,
    opts: &TrustCheckOptions<'_>,
) -> Result<(), TrustViolation> {
    let name = meta.package_name();
    if opts.ignore_missing_time_field {
        if let Some(warn) = opts.warn {
            let subject = UndatedSubject {
                pkg_name: name,
                version: meta.has_publish_times().then_some(undated_version),
            };
            warn_missing_time_once(subject, SkippedTimeCheck::TrustPolicy, warn);
        }
        return Ok(());
    }
    Err(TrustViolation::TrustCheckFailed {
        reason: format!(r#"The metadata of {name} is missing the "time" field"#),
    })
}
