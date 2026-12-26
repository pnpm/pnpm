//! Pure version-picking logic over an already-fetched packument.
//!
//! Three call sites converge on this module:
//!
//! - [`pick_package_from_meta`], given a parsed
//!   [`RegistryPackageSpec`] and a [`Package`] packument, pick the
//!   single [`PackageVersion`] that wins (or `Ok(None)` when no
//!   version satisfies). Applies the `minimumReleaseAge` filter
//!   (`publishedBy`) ahead of the per-spec branch.
//! - [`pick_version_by_version_range`] /
//!   [`pick_lowest_version_by_version_range`], choose the
//!   highest/lowest version in `meta.versions` satisfying a range
//!   string, biased by an optional [`VersionSelectors`] preference
//!   table. The high-side variant skips deprecated versions wherever it
//!   is free to choose one, retrying within the winning dist-tag target
//!   or preference group.
//! - [`filter_pkg_metadata_by_publish_date`], derive a packument
//!   that contains only versions published at or before a cutoff,
//!   plus rewritten `dist-tags` pointing to the highest within-cutoff
//!   version per tag. Implements the `minimumReleaseAge` policy.
//!
//! The "pure picker" piece sits below the cache+fetch orchestration
//! in [`crate::pick_package()`]; both depend on this module but this
//! module pulls in no I/O.

pub(crate) mod semver_range;

pub(crate) use preferred_versions::{
    cached_meta_misses_preferred_version,
    dominant_lockfile_version,
};

pub(crate) use release_age::{
    PublishedByView,
    apply_published_by_policy,
};

pub use release_age::{
    DistTagCandidates,
    DistTagReach,
    LatestFallback,
    UndatedVersions,
    filter_pkg_metadata_by_publish_date,
    filter_pkg_metadata_versions,
};

use semver_range::{
    cached_range,
    max_satisfying,
    min_satisfying,
    min_version,
    semver_satisfies_loose,
};

mod preferred_versions;
use preferred_versions::PreferenceTable;

mod release_age;

use std::sync::Arc;

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use node_semver::Version;
use pipe_trait::Pipe;
use pnpm_registry::{
    DerivedPackuments,
    Package,
    PackageVersion,
    PackageVersions,
    VersionIndex,
};
use pnpm_resolving_resolver_base::{
    VersionSelectors,
    parse_packument_timestamp,
};
use pnpm_version_policy::PackageVersionPolicy;

/// Discriminator for [`RegistryPackageSpec::spec_type`]: the
/// `tag` / `version` / `range` triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryPackageSpecType {
    /// Exact version pin, e.g. `1.2.3`.
    Version,
    /// Dist-tag, e.g. `latest`, `next`.
    Tag,
    /// Semver range, e.g. `^1.0.0`.
    Range,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryRevisionSelector {
    Valid(u64),
    Invalid(String),
}

/// Parsed registry spec produced by the bare-specifier parser. The
/// picker (and the cache+fetch wrapper above it) consume this shape;
/// the parser that produces it lives in its own module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryPackageSpec {
    pub name: String,
    pub fetch_spec: String,
    pub spec_type: RegistryPackageSpecType,
    pub revision: Option<RegistryRevisionSelector>,
    /// Echo of the original bare specifier when the spec came from a
    /// tarball-URL parse. The resolver writes this back into
    /// `ResolveResult.normalized_bare_specifier`; the picker itself
    /// doesn't read it.
    pub normalized_bare_specifier: Option<String>,
}

impl RegistryPackageSpec {
    /// The `latest` dist-tag spec for `name`.
    pub fn latest_tag(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            fetch_spec: "latest".to_string(),
            spec_type: RegistryPackageSpecType::Tag,
            revision: None,
            normalized_bare_specifier: None,
        }
    }
}

/// Options bundle for [`pick_package_from_meta`].
#[derive(Debug, Default)]
pub struct PickPackageFromMetaOptions<'a> {
    /// Per-importer hints biasing the range picker toward previously-
    /// seen versions. `None` skips the preference walk entirely.
    pub preferred_version_selectors: Option<&'a VersionSelectors>,
    /// `minimumReleaseAge` cutoff. When present, the picker filters
    /// out any version published after this point (or fails closed
    /// with [`PickPackageFromMetaError::MissingTime`] if the
    /// packument can't be checked).
    pub published_by: Option<jiff::Timestamp>,
    /// Per-package exclude policy. A match against the package name
    /// either skips the maturity filter entirely (`AnyVersion`) or
    /// restricts it to a trusted-versions allowlist
    /// (`ExactVersions`).
    pub published_by_exclude: Option<&'a PackageVersionPolicy>,
    /// What the `publishedBy` filter does with versions a partial `time`
    /// map leaves undated.
    pub undated_versions: UndatedVersions,
    /// Where `latest` moves when the `publishedBy` filter hides its target.
    pub latest_fallback: LatestFallback,
}

/// Error from [`pick_package_from_meta`] and friends. The codes are
/// part of the public contract so the install layer's error handler
/// can switch on them by string.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum PickPackageFromMetaError {
    /// `ERR_PNPM_UNPUBLISHED_PKG`: the packument has no live versions
    /// AND lists unpublished versions under `time.unpublished`.
    #[display("No versions available for {pkg_name} because it was unpublished")]
    #[diagnostic(code(ERR_PNPM_UNPUBLISHED_PKG))]
    Unpublished {
        #[error(not(source))]
        pkg_name: String,
    },
    /// `ERR_PNPM_NO_VERSIONS`: the packument has no versions at all
    /// (and no unpublished marker to disambiguate).
    #[display("No versions available for {pkg_name}. The package may be unpublished.")]
    #[diagnostic(code(ERR_PNPM_NO_VERSIONS))]
    NoVersions {
        #[error(not(source))]
        pkg_name: String,
    },
    /// `ERR_PNPM_MISSING_TIME`: `minimumReleaseAge` is active, the
    /// packument has no per-version `time`, and `modified` is
    /// missing/invalid or past the cutoff, the picker can't decide
    /// which versions are mature.
    #[display(r#"The metadata of {pkg_name} is missing the "time" field"#)]
    #[diagnostic(code(ERR_PNPM_MISSING_TIME))]
    MissingTime {
        #[error(not(source))]
        pkg_name: String,
    },
    /// `ERR_PNPM_REGISTRY_NAME_MISMATCH`: the packument names a package
    /// other than the requested one.
    #[display(
        r#"The registry returned metadata for "{returned_name}" when "{pkg_name}" was requested"#
    )]
    #[diagnostic(code(ERR_PNPM_REGISTRY_NAME_MISMATCH))]
    NameMismatch { pkg_name: String, returned_name: String },
}

/// Pure picker entry point.
///
/// `pick_version_by_range` is dependency-injected so the caller can
/// pick the high-side ([`pick_version_by_version_range`]) or low-side
/// ([`pick_lowest_version_by_version_range`]) variant.
///
/// Returns:
///
/// - `Ok(Some(version))`, the picked version's (shared) manifest.
/// - `Ok(None)`, no version satisfies the spec. The orchestrator
///   layer above propagates this as "resolver returned nothing,"
///   not as an error.
pub fn pick_package_from_meta<PickFn>(
    pick_version_by_range: PickFn,
    opts: &PickPackageFromMetaOptions<'_>,
    meta: &Package,
    spec: &RegistryPackageSpec,
) -> Result<Option<Arc<PackageVersion>>, PickPackageFromMetaError>
where
    PickFn: Fn(&PickVersionByVersionRangeOptions<'_>) -> Option<String>,
{
    assert_meta_names_requested_package(meta, spec)?;
    // "Owned-after-filter" shape: when publishedBy is active and a
    // maturity filter applies, swap `meta` for the filtered view;
    // otherwise borrow the input through.
    let view: PublishedByView;
    let meta_ref: &Package = match opts.published_by {
        Some(_) if is_excluded_pin(opts, spec) => meta,
        Some(cutoff) => {
            view = apply_published_by_policy(
                meta,
                cutoff,
                opts.published_by_exclude,
                opts.undated_versions,
                opts.latest_fallback,
            );
            mature_view(&view, meta, cutoff, opts.undated_versions)?
        }
        None => meta,
    };

    if meta_ref.versions.is_empty() && opts.published_by.is_none() {
        return Err(no_versions_error(meta_ref, spec));
    }

    // An undecodable fragment behaves as if the version were absent
    // (the `PackageVersions` contract), so a pick whose winner fails
    // to hydrate retries against the remaining versions instead of
    // reporting "no match" while satisfying candidates exist. The
    // owned filtered clone only materializes on that (rare) path.
    let mut undecodable_excluded: Option<Package> = None;
    loop {
        let meta_now: &Package = undecodable_excluded.as_ref().unwrap_or(meta_ref);
        let Some(version) = pick_version(&pick_version_by_range, opts, meta_now, spec) else {
            return Ok(None);
        };
        let Some(manifest) = meta_now.versions.get(&version) else {
            if !meta_now.versions.contains_key(&version) {
                // The picked string names a version the packument
                // doesn't carry (a dangling dist-tag, an exact spec
                // for an unpublished version); nothing to retry.
                return Ok(None);
            }
            undecodable_excluded = Some(without_version(meta_now, &version));
            continue;
        };
        return Ok(Some(manifest_under_requested_name(manifest, spec)));
    }
}

/// A packument with no versions at all: either every version was
/// unpublished, or it never had any.
fn no_versions_error(meta: &Package, spec: &RegistryPackageSpec) -> PickPackageFromMetaError {
    let unpublished = meta.time
        .as_ref()
        .and_then(|time| time.get("unpublished"))
        .is_some_and(has_unpublished_versions);
    if unpublished {
        return PickPackageFromMetaError::Unpublished { pkg_name: spec.name.clone() };
    }
    PickPackageFromMetaError::NoVersions { pkg_name: spec.name.clone() }
}

/// The registry may confirm the identity of the requested package but
/// never change it: build policy, trust policy, and the lockfile all key
/// on the resolved name.
fn assert_meta_names_requested_package(
    meta: &Package,
    spec: &RegistryPackageSpec,
) -> Result<(), PickPackageFromMetaError> {
    if meta.name.is_empty() || meta.name == spec.name {
        return Ok(());
    }
    Err(PickPackageFromMetaError::NameMismatch {
        pkg_name: spec.name.clone(),
        returned_name: meta.name.clone(),
    })
}

/// GitHub registry quirk: a scoped package can be published as `@owner/foo`
/// while the per-version `name` is just `foo`.
fn manifest_under_requested_name(
    manifest: Arc<PackageVersion>,
    spec: &RegistryPackageSpec,
) -> Arc<PackageVersion> {
    if manifest.name == spec.name {
        return manifest;
    }
    let mut pinned = (*manifest).clone();
    pinned.name.clone_from(&spec.name);
    Arc::new(pinned)
}

fn is_excluded_pin(opts: &PickPackageFromMetaOptions<'_>, spec: &RegistryPackageSpec) -> bool {
    spec.spec_type == RegistryPackageSpecType::Version
        && opts.published_by_exclude.is_some_and(|policy| {
            policy.matches_version(&spec.name, &spec.fetch_spec)
        })
}

/// The packument the maturity filter leaves to pick from.
///
/// A view that needs full metadata reports the missing-time error, which
/// signals the orchestrator to upgrade the fetch, unless the packument's
/// own `modified` proves no version is newer than the cutoff. That check is
/// inclusive (`<=`) to match the per-version filter in
/// [`filter_pkg_metadata_by_publish_date`]: a version published exactly at the
/// cutoff is mature.
fn mature_view<'a>(
    view: &'a PublishedByView,
    meta: &'a Package,
    cutoff: jiff::Timestamp,
    undated: UndatedVersions,
) -> Result<&'a Package, PickPackageFromMetaError> {
    if !view.needs_full_metadata {
        return Ok(view.filtered.as_deref().unwrap_or(meta));
    }
    let modified_date = meta.modified.as_deref().and_then(parse_packument_timestamp);
    match modified_date {
        Some(date) if undated != UndatedVersions::RequireVersionTime && date <= cutoff => Ok(meta),
        _ => Err(PickPackageFromMetaError::MissingTime { pkg_name: meta.name.clone() }),
    }
}

/// The version string the spec selects: itself for an exact version, the
/// tag's target for a tag, and the picker's answer for a range.
fn pick_version<PickFn>(
    pick_version_by_range: &PickFn,
    opts: &PickPackageFromMetaOptions<'_>,
    meta: &Package,
    spec: &RegistryPackageSpec,
) -> Option<String>
where
    PickFn: Fn(&PickVersionByVersionRangeOptions<'_>) -> Option<String>,
{
    match spec.spec_type {
        RegistryPackageSpecType::Version => Some(spec.fetch_spec.clone()),
        RegistryPackageSpecType::Tag => meta.dist_tag(&spec.fetch_spec).map(str::to_string),
        RegistryPackageSpecType::Range => {
            pick_version_by_range(&PickVersionByVersionRangeOptions {
                meta,
                version_range: &spec.fetch_spec,
                preferred_version_selectors: opts.preferred_version_selectors,
                published_by: opts.published_by,
            })
        }
    }
}

/// Clone `meta` minus one version, the retry step when a picked
/// version's fragment turns out to be undecodable. Slots move without
/// hydrating.
fn without_version(meta: &Package, version: &str) -> Package {
    Package {
        name: meta.name.clone(),
        // Tags pointing at the removed version go with it, the
        // latest-tag fast path would otherwise re-pick the version
        // this clone exists to exclude.
        dist_tags: meta.dist_tags
            .iter()
            .filter(|(_, target)| *target != version)
            .map(|(tag, target)| (tag.clone(), target.clone()))
            .collect(),
        versions: meta.versions.filtered(|candidate| candidate != version),
        time: meta.time.clone(),
        modified: meta.modified.clone(),
        etag: meta.etag.clone(),
        homepage: meta.homepage.clone(),
        mutex: Arc::default(),
        derived: DerivedPackuments::default(),
    }
}

/// Per-call inputs to the range-picker pluggable.
pub struct PickVersionByVersionRangeOptions<'a> {
    pub meta: &'a Package,
    pub version_range: &'a str,
    pub preferred_version_selectors: Option<&'a VersionSelectors>,
    /// Neither [`pick_version_by_version_range`] nor
    /// [`pick_lowest_version_by_version_range`] reads it (the
    /// filtering already happened in [`pick_package_from_meta`])
    /// but the field stays on the options so a custom picker (e.g.
    /// the min-release-age picker) can branch on it.
    pub published_by: Option<jiff::Timestamp>,
}

/// Pick the **highest** version in `meta.versions` satisfying
/// `version_range`. Honors the `preferred_version_selectors` bias
/// when supplied, and falls back to a non-deprecated retry when the
/// top pick is deprecated and other versions are available.
#[must_use]
pub fn pick_version_by_version_range(
    opts: &PickVersionByVersionRangeOptions<'_>,
) -> Option<String> {
    let latest = opts.meta.dist_tag("latest");

    if let Some(pick) = preferred_max_pick(opts, latest) {
        return Some(pick);
    }

    let versions = &opts.meta.versions;
    if let Some(latest) = latest
        && (opts.version_range == "*" || semver_satisfies_loose(latest, opts.version_range))
    {
        if !versions.is_deprecated(latest) {
            return Some(latest.to_string());
        }
        return non_deprecated_pick(opts, latest).unwrap_or_else(|| latest.to_string()).pipe(Some);
    }

    let max_pick = versions.key(max_satisfying(versions, opts.version_range)?);
    non_deprecated_pick(opts, max_pick).or_else(|| Some(max_pick.to_string()))
}

/// The highest satisfying version of the heaviest preference group, with
/// `latest` winning inside its own group. A deprecated winner falls back
/// within its own group, so a group that is a single pinned version keeps
/// that version.
fn preferred_max_pick(
    opts: &PickVersionByVersionRangeOptions<'_>,
    latest: Option<&str>,
) -> Option<String> {
    let selectors = opts.preferred_version_selectors.filter(|selectors| !selectors.is_empty())?;
    let table = PreferenceTable::new(opts.meta, opts.version_range, selectors)?;
    let heaviest = table.heaviest()?;
    let versions = &opts.meta.versions;
    let pick = match latest {
        Some(latest) if table.weight_of(latest) == Some(heaviest) => latest,
        _ => table.highest(heaviest, |_| true)?.version(versions),
    };
    if !versions.is_deprecated(pick) {
        return Some(pick.to_string());
    }
    table
        .highest(heaviest, |index| !versions.is_deprecated_at(index))
        .map(|fallback| fallback.version(versions))
        .unwrap_or(pick)
        .to_string()
        .pipe(Some)
}

fn same_release_line(version: &Version, target: &Version) -> bool {
    version.major == target.major && version.minor == target.minor && version.patch == target.patch
}

/// The highest non-deprecated version that satisfies the range, standing
/// in for a deprecated `picked`. `None` when `picked` is not deprecated or
/// no other version qualifies.
fn non_deprecated_pick(
    opts: &PickVersionByVersionRangeOptions<'_>,
    picked: &str,
) -> Option<String> {
    let versions = &opts.meta.versions;
    if !versions.is_deprecated(picked) {
        return None;
    }
    let order = versions.semver_order();
    let fallback =
        if opts.version_range == "*" && !semver_satisfies_loose(picked, opts.version_range) {
            // A prerelease `latest` stays on its own release line when it can.
            let same_release = picked
                .pipe(Version::parse)
                .ok()
                .and_then(|picked| {
                    order.highest(|index, version| {
                        same_release_line(version, &picked) && !versions.is_deprecated_at(index)
                    })
                });
            same_release.or_else(|| non_deprecated_max_satisfying(versions, opts.version_range))
        } else {
            non_deprecated_max_satisfying(versions, opts.version_range)
        };
    fallback.map(|index| versions.key(index).to_string())
}

fn non_deprecated_max_satisfying(versions: &PackageVersions, range: &str) -> Option<VersionIndex> {
    let range = cached_range(range)?;
    versions
        .semver_order()
        .highest(|index, version| version.satisfies(&range) && !versions.is_deprecated_at(index))
}

/// Pick the **lowest** version in `meta.versions` satisfying
/// `version_range`. Honors the `preferred_version_selectors` bias
/// when supplied.
#[must_use]
pub fn pick_lowest_version_by_version_range(
    opts: &PickVersionByVersionRangeOptions<'_>,
) -> Option<String> {
    let versions = &opts.meta.versions;
    if let Some(selectors) = opts.preferred_version_selectors
        && !selectors.is_empty()
        && let Some(table) = PreferenceTable::new(opts.meta, opts.version_range, selectors)
        && let Some(pick) = table
            .heaviest()
            .and_then(|heaviest| table.lowest(heaviest))
    {
        return Some(pick.version(versions).to_string());
    }

    let lowest = if opts.version_range == "*" {
        min_version(versions)
    } else {
        min_satisfying(versions, opts.version_range)
    };
    lowest.map(|index| versions.key(index).to_string())
}

/// Returns the cached version only when lockfile preferences prove
/// that no version missing from the packument could tie or outrank it.
#[must_use]
pub fn pick_stable_cached_range_version(
    meta: &Package,
    version_range: &str,
    preferred_version_selectors: Option<&VersionSelectors>,
) -> Option<String> {
    let dominant = dominant_lockfile_version(version_range, preferred_version_selectors)?;
    if !meta.versions.contains_key(&dominant) {
        return None;
    }
    let picked = pick_version_by_version_range(&PickVersionByVersionRangeOptions {
        meta,
        version_range,
        preferred_version_selectors,
        published_by: None,
    })?;
    (picked == dominant).then_some(dominant)
}

pub(crate) fn has_unpublished_versions(marker: &serde_json::Value) -> bool {
    marker
        .get("versions")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|versions| !versions.is_empty())
}

#[cfg(test)]
mod tests;
