//! Properties stated for every input, each as a verified caller.

use crate::ParsedVersion;
use creusot_std::macros::ensures;
use node_semver::Version;
use pnpm_creusot_models::node_semver_model::precedence;

/// The next patch release comes before the next minor release, which comes
/// before the next major release.
#[ensures(precedence(result.0) < precedence(result.1)
    && precedence(result.1) < precedence(result.2))]
pub fn patch_before_minor_before_major(version: &ParsedVersion) -> (Version, Version, Version) {
    (version.next_patch(), version.next_minor(), version.next_major())
}
