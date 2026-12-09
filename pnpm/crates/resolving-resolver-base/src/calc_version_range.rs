//! Compute a manifest version range while preserving the declared range style.

use crate::infer_range_spec_style::{
    infer_range_spec_style,
    range_of_specifier,
};
use node_semver::Version;
use pnpm_registry::RangeSpecStyle;
use pnpm_semver_include_prerelease::parse_strict_semver_range;

/// The manifest range that pins `version` for a dependency whose existing
/// manifest entry, if it already had one, read `prev_specifier`, and that
/// the request, if it named one, asked for as `requested`.
///
/// An existing range in a shape no style describes (`<= 3.0.0`, `>=1 <2`,
/// `1 || 2`) is kept as written when it still admits `version` and the
/// request names no specifier of its own, so an update moves the version
/// without trading the range's bounds for `default_style` (pnpm/pnpm#6714).
/// A request that names one (`pnpm add foo@1.2.3`) is the range it wants
/// instead.
///
/// Mirrors the TypeScript `calcVersionRange`.
#[must_use]
pub fn calc_version_range(
    version: &Version,
    prev_specifier: Option<&str>,
    requested: Option<&str>,
    default_style: RangeSpecStyle,
) -> String {
    let prev_style = prev_specifier.and_then(infer_range_spec_style);
    if prev_style.is_none()
        && requested.is_none_or(|requested| Some(requested) == prev_specifier)
        && let Some(prev_range) = prev_specifier
            .and_then(range_of_specifier)
            .filter(|prev_range| !prev_range.trim().is_empty())
        && parse_strict_semver_range(prev_range).is_some_and(|range| range.satisfies(version))
    {
        return prev_range.to_string();
    }
    let requested_style = requested.and_then(infer_range_spec_style);
    if matches!(requested_style, Some(RangeSpecStyle::Patch | RangeSpecStyle::Exact)) {
        let style = requested_style.unwrap();
        return format!("{}{version}", style.range_prefix());
    }
    if !version.pre_release.is_empty() {
        return match prev_style {
            Some(style) => format!("{}{version}", style.range_prefix()),
            None => version.to_string(),
        };
    }
    let style = requested_style.or(prev_style).unwrap_or(default_style);
    format!("{}{version}", style.range_prefix())
}
